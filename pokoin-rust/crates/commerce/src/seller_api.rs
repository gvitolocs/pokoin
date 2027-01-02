//! Seller API grants, the seller event log and signed outbound webhooks.
//!
//! A grant is a revocable token a seller hands to an inventory tool (Card
//! Rails, or any other platform) in place of their sign-in. It works like a
//! CardTrader API application: the tool reads its shared secret and sets its
//! webhook URL through the API, and Pokoin posts every stock and order event
//! there with `Signature: base64(HMAC-SHA256(raw body, shared secret))` and
//! `X-Pokoin-Signature: base64(HMAC-SHA256("<timestamp>.<raw body>", same key))`.
//!
//! Events are logged per seller before they are delivered, so a tool that
//! missed a webhook reads the same events back with a cursor. A grant that
//! opted into batching (`batch_delivery`, migration 182) is pushed up to 100
//! due events at once with the `settledThrough` position of that batch; any
//! other grant is pushed one event at a time, in the body it has always had.
//! A cursor read accepts the deliveries it read past, so an event no push
//! reached is not waiting for ever.
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::http::HeaderMap;
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use sqlx::{PgPool, Row};
use tokio::sync::Notify;

use crate::{error::ApiError, state::DomainState};

pub const TOKEN_PREFIX: &str = "pkn_";
pub const SCOPE_CARDRAILS: &str = "cardrails:stock";
pub const SCOPE_STOCK: &str = "seller:stock";
/// The TCGplayer sync box. Not a stock connector: it cannot call seller-api/v1.
pub const SCOPE_CHANNEL_TCGPLAYER: &str = "channel:tcgplayer";
/// What a command line tool got when its code was answered. Both stop working on their own day,
/// neither has a webhook secret, and only the generic path accepts them (`connector_scope_ok`).
pub const SCOPE_TOOL_READ: &str = "tool:read";
pub const SCOPE_TOOL_SELL: &str = "tool:sell";
pub const CLIENT_TOOL: &str = "pokoin-cli";
/// Writes one `tool:sell` token may make in one UTC day. Reads are not counted.
pub const TOOL_WRITES_PER_DAY: i64 = 500;
/// How long a caller is asked to wait when the day's count could not be taken. Short because the
/// store is the thing being waited for, not the day.
pub const WRITE_COUNT_RETRY: i64 = 30;
pub const CLIENT_CARDRAILS: &str = "cardrails";
pub const CLIENT_TCGPLAYER_BOX: &str = "tcgplayer-sync-box";
/// Live grants one seller can hold. A token whose day has passed is not one of them.
pub const MAX_GRANTS: i64 = 10;
/// CLAIM_SQL's `attempts < 8`.
pub const MAX_ATTEMPTS: i32 = 8;
/// Rows one batch push carries, and the page of a cursor read (2.3).
pub const BATCH_LIMIT: i64 = 100;
const DELIVERY_TIMEOUT: Duration = Duration::from_secs(10);
/// 3.4's retention window: the age at which an event whose every delivery is terminal goes, and
/// the age a terminal-but-open row is measured against too. Public for the prune case of
/// `crates/commerce/tests/seller_event_prune.rs`, which ages its rows from this number and not
/// from a copy of it.
#[doc(hidden)]
pub const EVENT_RETENTION_DAYS: i32 = 90;
/// Pushes one process has on its way at once (2.5).
const PUSH_SLOTS: usize = 4;
/// The idle wait of the worker loop, and the first of them: what a turn waits when every push slot is
/// spent, or when the queue came back empty for the first time (2.5). Every empty turn after that one
/// doubles the wait, up to `IDLE_WAIT_MAX`; a claim that took a batch, or a push that came back, sets
/// it back to this. The listing outbox worker's value, taken over.
const IDLE_WAIT: Duration = Duration::from_millis(250);
/// The ceiling of that doubling (2.5). An empty queue is no reason to ask it eight times a second from
/// each of two hosts, and a queue that has been empty for an hour is no reason to make the next sale
/// wait on a slow poll either: the doubling settles the first and this ceiling settles the second. Two
/// seconds is the most a change waits between arriving and being picked while nothing is owed, and the
/// target of 2.5 is five at a p99.
const IDLE_WAIT_MAX: Duration = Duration::from_secs(2);
/// 3.4's hourly gate. It is checked on every turn of the loop, so a busy queue does
/// not postpone the prune.
const PRUNE_EVERY: Duration = Duration::from_secs(3600);
/// Events one prune pass takes, so an hour's work cannot outlast a claim's wait. Public beside
/// `EVENT_RETENTION_DAYS` for the same case: the bound of one pass is what that case counts.
#[doc(hidden)]
pub const PRUNE_BATCH: i64 = 2000;

/// The grant whose turn it is, and nothing else (2.5): the live grant with a URL that has
/// waited longest — `webhook_claimed_at nulls first`, so a grant never picked goes before
/// one just picked — is not in the retry wait of a failed push, is not a push this process
/// already has on its way, and has a delivery due. The `exists` tests that last part with the
/// same words as the claim and as the index of 182 — `delivered_at is null`, `attempts < 8` — so
/// a grant whose queue is entirely dead rows, or entirely backed off, is answered by an index
/// probe rather than by a walk. `for update of c skip locked` keeps a second host off the grant
/// this one took. Stamping `webhook_claimed_at` is the whole point of the statement, and it
/// commits before anything is claimed: no lock of a grant is held across a push.
#[doc(hidden)]
pub const PICK_SQL: &str = "update public.seller_api_grants as g set webhook_claimed_at = now() \
    where g.id = (select c.id from public.seller_api_grants c \
        where c.revoked_at is null and c.webhook_url <> '' \
        and (c.webhook_retry_at is null or c.webhook_retry_at <= now()) \
        and not (c.id = any($1::uuid[])) \
        and exists (select 1 from public.seller_webhook_deliveries d \
            where d.grant_id = c.id and d.delivered_at is null \
            and d.available_at <= now() and d.attempts < 8) \
        order by c.webhook_claimed_at nulls first, c.id limit 1 \
        for update of c skip locked) \
    returning g.id, g.seller_uid, g.webhook_url, g.shared_secret, g.batch_delivery";

/// The rows of that grant that are due, at most one batch (2.3): one statement, so a row is
/// claimed once between the two hosts, and one that names no column 182 did not add.
///
/// The order is `rank`, then `available_at`, then the row's own id — which is the order the
/// index of 182 holds, so a claim is a walk and not a sort. `rank` first, so a stock, status or
/// deletion change is sent before a wall of repricings; then the row that has waited longest,
/// which for rows that were never retried is their position, and for a retried row is the wait
/// the claim gave it. The events *inside* the batch are then read back in position order
/// (`BODIES_SQL`), which is what 2.3 sends and what 2.4 measures `settledThrough` against.
///
/// A grant that did not opt into batching asks for one row. Each row keeps its own attempt count
/// and its own backoff, which is what stops the same row from being claimed again while its push
/// is on its way: the claim moves `available_at` at least 30 seconds ahead and the push times out
/// at 10. The `attempts < 8` beside `delivered_at is null` is the index's own predicate, word for
/// word, so a queue of dead rows is never walked again; `PICK_SQL` tests the same two words.
///
/// Public, beside `PICK_SQL`, for the plan test of
/// `crates/commerce/tests/seller_event_delivery.rs`: what the queue is proved to walk has to be
/// the statement it runs, not a copy of it.
#[doc(hidden)]
pub const CLAIM_SQL: &str =
    "update public.seller_webhook_deliveries as d set attempts = d.attempts + 1, \
     available_at = now() + interval '30 seconds' * power(4, least(d.attempts, 6)) \
     where d.id = any(array(select p.id from public.seller_webhook_deliveries p \
         where p.grant_id = $1 and p.delivered_at is null \
         and p.available_at <= now() and p.attempts < 8 \
         order by p.rank, p.available_at, p.id limit $2 \
         for update of p skip locked)) \
     returning d.id, d.attempts";

/// What the claim took, in position order (2.3): the stored body verbatim, so a single push
/// is the bytes the event was logged with and a batch is those same bytes inside 2.3's
/// shape. `age_seconds` is how long the oldest event of the push has stood in the queue.
const BODIES_SQL: &str = "select d.id, e.cause, e.body, e.id as event_pk, \
    floor(extract(epoch from (now() - e.created_at)))::bigint as age_seconds \
    from public.seller_webhook_deliveries d \
    join public.seller_api_events e on e.id = d.event_pk \
    where d.id = any($1::bigint[]) order by e.transaction, e.id";

/// `settledThrough` of 2.4, asked after the claim and before the push, with this batch's own
/// rows counted as accepted and excluded from what still awaits.
///
/// `block` is the earliest position of the grant that is still awaiting acceptance — pending,
/// backed off or out of attempts, and a row a cursor read has closed is not in it; the batch
/// being pushed is not in it either. `bound` is that position, or the widest position a
/// transaction id can hold when nothing awaits. `held` is then the greatest position of an
/// event this grant has an accepted row for, below the bound and below the visible horizon:
/// a row whose transaction may still be running is never promised, because a delivery of an
/// unfinished transaction is invisible to `block` and could stand below it. The bound makes
/// `held` one backward walk of 178's position index rather than a scan of the grant's
/// history, and `block` reads the open rows, which a grant holds only while it has work.
///
/// The walk stops at the grant's first delivery: an event older than it has no row of this grant
/// at all — the fan-out queues every grant live when the event is written, so a row below the
/// oldest one this grant ever queued was written before the grant had a webhook and was never
/// queued for it. Without that floor a grant created after a year of traffic would walk the whole
/// year for every batch. The floor is two conditions because the walk runs down 178's position
/// index: the number bounds what may be answered, and only a bound on the leading part of that
/// index — the transaction — is what makes it stop early. The transaction half is the position of
/// the grant's lowest row, and a row of an older transaction could in principle be one the grant
/// holds: the sequence is drawn at the insert, the id at the first write of the transaction, so a
/// long one can queue an event above it and behind it in position. Such a case promises less than
/// it might, never more, and a promise the reader under-uses only costs it a re-read.
///
/// Public, beside `PICK_SQL` and `CLAIM_SQL`, for the test that proves that floor: a walk over the
/// grant's history is proved bounded on the statement that runs it.
#[doc(hidden)]
pub const SETTLED_SQL: &str = "with block as ( \
    select e.transaction, e.id from public.seller_webhook_deliveries d \
    join public.seller_api_events e on e.id = d.event_pk \
    where d.grant_id = $1 and d.delivered_at is null and not (d.id = any($2::bigint[])) \
    order by e.transaction, e.id limit 1), \
    bound as (select coalesce(b.transaction, '18446744073709551615'::xid8) as transaction, \
    coalesce(b.id, 9223372036854775807::bigint) as id, \
    coalesce((select min(d.event_pk) from public.seller_webhook_deliveries d \
        where d.grant_id = $1), 0::bigint) as oldest, \
    coalesce((select f.transaction from public.seller_api_events f \
        where f.id = (select min(d.event_pk) from public.seller_webhook_deliveries d \
            where d.grant_id = $1)), '0'::xid8) as oldest_tx \
    from (select 1) one left join block b on true) \
    select coalesce(t.transaction::text, '0') as transaction, coalesce(t.id, 0) as id \
    from bound b \
    left join lateral (select e.transaction, e.id from public.seller_api_events e \
        where e.seller_uid = $3 \
        and e.transaction >= b.oldest_tx and e.id >= b.oldest \
        and e.transaction < pg_snapshot_xmin(pg_current_snapshot()) \
        and (e.transaction, e.id) < (b.transaction, b.id) \
        and exists (select 1 from public.seller_webhook_deliveries d \
            where d.grant_id = $1 and d.event_pk = e.id \
            and (d.delivered_at is not null or d.id = any($2::bigint[]))) \
        order by e.transaction desc, e.id desc limit 1) t on true";

/// A `2xx` closes every row of the push as delivered by push (2.3, 5.4). `delivered_at is
/// null` is what leaves a row a cursor read closed during the push closed as `read` (3.3).
const CLOSE_SQL: &str = "update public.seller_webhook_deliveries set delivered_at = now(), \
    delivered_via = 'push', last_status = $2, last_error = $3 \
    where id = any($1::bigint[]) and delivered_at is null";

/// Anything else leaves every row open, with its own attempt count and backoff where the
/// claim put them, and only reports the answer (2.3).
const KEEP_SQL: &str = "update public.seller_webhook_deliveries set last_status = $2, \
    last_error = $3 where id = any($1::bigint[]) and delivered_at is null";

/// The grant's wait after a push (2.3, 2.5), counted on the grant and not on the rows: one
/// delivery that has been retried eight times must not hold every other event of the shop
/// behind a 32-hour wait. A failed push raises `webhook_failures` and sets the wait to
/// `least(30 s · 4^(failures-1), 5 min)`; a `2xx` clears the count and the wait. Both sides of
/// the `case` read the row as it stood before this answer, so the exponent is the count it
/// carried — which is `failures - 1` of the new one, and is why the first failure waits thirty
/// seconds and not a hundred and twenty.
///
/// The count and the exponent are both capped, and they have to be: the wait is five minutes from
/// the third failure up, so an endpoint that never answers is counted once per push for as long as
/// it is retried, and `power(4, n)` leaves the range of `double precision` around n = 512 — a
/// failed statement would leave the grant's answer unwritten and its rows claimed forever. The
/// exponent stops at four, which is past the cap the `least` already applies, and the count stops
/// at a thousand, which is a `smallint`'s comfortable part and far past the wait's own ceiling.
///
/// Each row keeps its own attempt count and its own backoff in `CLAIM_SQL`, which is what stops a
/// row from being sent twice while its push is on its way. One statement either way.
const GRANT_GATE_SQL: &str = "update public.seller_api_grants set \
    webhook_failures = case when $2 then 0 else least(webhook_failures + 1, 1000) end, \
    webhook_retry_at = case when $2 then null else now() + least(interval '5 minutes', \
    interval '30 seconds' * power(4, least(webhook_failures, 4))) end where id = $1";

/// The `sales` view: which events an order read shows and which ones a completed order read
/// accepts (3.2, 3.3). One list, in the same words, because a row a reader is shown but not
/// accepted is a row it is told to hold, and a row accepted but never shown is a row its log
/// skipped. `$4` is `orders_only` in every statement that uses it.
macro_rules! order_view {
    () => {
        "($4 = false or e.cause in ('order.create', 'order.destroy'))"
    };
}

/// A read is an acceptance (2.4, 3.3): one statement closes this grant's deliveries at or
/// below the cursor the read asked from — open ones, backed-off ones and the ones that ran
/// out of attempts alike — as delivered by read. A cursor read of the beginning closes
/// nothing, because it promises no row. `orders_only` is the `sales` view, named by the same
/// words the view itself reads with, so a row a read is given is a row the read accepts. A
/// grant with no open row matches nothing here.
const ACCEPT_SQL: &str = concat!(
    "update public.seller_webhook_deliveries as d set delivered_at = now(), \
     delivered_via = 'read' from public.seller_api_events e \
     where d.grant_id = $1 and d.event_pk = e.id and d.delivered_at is null \
     and (e.transaction, e.id) <= ($2::xid8, $3::bigint) and ",
    order_view!(),
);

/// A body that is not JSON: its row is stood down from the queue of its own accord, with the
/// reason written where the `events` read of the same row would report it. Never delivered, never
/// retried. It holds `settledThrough` back until 3.4's retention retires it, which is the price of
/// a row whose bytes cannot be promised to a reader; nothing else of the grant waits with it,
/// because a row out of attempts is claimed by no one.
const DEAD_SQL: &str = "update public.seller_webhook_deliveries set attempts = 8, \
    available_at = now() + interval '30 seconds', last_error = $2 where id = $1";

/// 3.4's retention: an event goes when every delivery of it is terminal — closed, or out of
/// attempts and older than the window itself. A row of a grant that can no longer be pushed is
/// terminal on the same age rule: a revoked grant, or one whose webhook URL was taken away, is
/// never going to be pushed again, and if the URL is set back the row is due at once — so the
/// delivery, and the event it holds open, would otherwise stand in the log for ever. Its
/// delivery rows go with it, by 115's `on delete cascade`. Bounded, because the queue and the
/// log are the two biggest tables this worker touches. Public for the plan case of
/// `crates/commerce/tests/seller_event_prune.rs`, which takes a plan of this text and not of a copy.
#[doc(hidden)]
pub const PRUNE_SQL: &str = "delete from public.seller_api_events where id in ( \
    select e.id from public.seller_api_events e \
    where e.created_at < now() - make_interval(days => $1) \
    and not exists (select 1 from public.seller_webhook_deliveries d \
        join public.seller_api_grants g on g.id = d.grant_id \
        where d.event_pk = e.id and d.delivered_at is null \
        and (d.attempts < 8 or d.created_at >= now() - make_interval(days => $1)) \
        and (g.webhook_url <> '' and g.revoked_at is null \
            or d.created_at >= now() - make_interval(days => $1))) \
    limit $2)";

const LOG_SQL: &str =
    "with ev as (insert into public.seller_api_events (seller_uid, event_id, cause, body) \
     select $1, $2, $3, $4 where exists (select 1 from public.seller_api_grants \
     where seller_uid = $1 and revoked_at is null) \
     on conflict (seller_uid, event_id) do nothing returning id) \
     insert into public.seller_webhook_deliveries (grant_id, event_pk) \
     select g.id, ev.id from ev, public.seller_api_grants g \
     where g.seller_uid = $1 and g.revoked_at is null and g.webhook_url <> '' \
     on conflict (grant_id, event_pk) do nothing";

/// LOG_SQL for a listing change, and nothing else: the same insert with the test
/// of the trigger of `scripts/sql/179_seller_event_trigger.sql` inside it. One
/// statement decides whether this path writes the event, so a change cannot land
/// between the two paths by landing between two statements. `tgenabled = 'D'` is what
/// `alter table … disable trigger` leaves behind, and a trigger disabled that way writes
/// no event, so this path keeps writing one.
const LISTING_LOG_SQL: &str =
    "with ev as (insert into public.seller_api_events (seller_uid, event_id, cause, body) \
     select $1, $2, $3, $4 where exists (select 1 from public.seller_api_grants \
     where seller_uid = $1 and revoked_at is null) and not exists (select 1 from pg_trigger \
     where tgrelid = 'public.marketplace_user_listings'::regclass \
     and tgname = 'marketplace_user_listings_event_trg' and tgenabled <> 'D') \
     on conflict (seller_uid, event_id) do nothing returning id) \
     insert into public.seller_webhook_deliveries (grant_id, event_pk) \
     select g.id, ev.id from ev, public.seller_api_grants g \
     where g.seller_uid = $1 and g.revoked_at is null and g.webhook_url <> '' \
     on conflict (grant_id, event_pk) do nothing";

/// The read of the spec's 3.2: one seller's events after a position, in position
/// order, capped at the page. `pg_snapshot_xmin(pg_current_snapshot())` is the
/// lowest transaction id that may still be in progress, so every row below it is
/// finished — and a row the horizon holds back sorts *after* everything returned,
/// which is what lets the cursor pass what came back and strand nothing. The pair is
/// the order because `id` comes from one sequence for all sellers and is drawn before
/// its writer commits: ids are neither in commit order nor gapless, so a reader that
/// stops at one can sit above a change that is still coming. Inside one transaction
/// the id is the order of its statements, which is all it has to be. Every column is
/// qualified: a bare `order by` name finds the text alias, '100' before '99'.
///
/// Public for one test, which plans and explains this very statement rather than a
/// copy of it: what a page is proved to read in order has to be what a page runs.
#[doc(hidden)]
pub const EVENT_PAGE_SQL: &str = concat!(
    "select e.transaction::text as transaction, e.id, e.cause, e.body \
     from public.seller_api_events e \
     where e.seller_uid = $1 and (e.transaction, e.id) > ($2::xid8, $3::bigint) \
     and e.transaction < pg_snapshot_xmin(pg_current_snapshot()) \
     and ",
    order_view!(),
    " order by e.transaction, e.id limit $5",
);

/// The end of what a reader can still reach (3.3): the oldest position the log holds for one
/// seller, and whether the cursor asked with sits below rows it will never be given. `orders_only`
/// is the view, because a cursor is measured against the rows that view reads.
///
/// `oldest` counts only rows below `pg_snapshot_xmin(pg_current_snapshot())`, the same test the
/// page applies: a row the horizon holds back is coming, not lost, so it must not be reported as
/// the front of the log. And one row always comes back, so a log the seller has nothing in still
/// answers the second test — `truncated` is true when the cursor's own transaction is at or above
/// `pg_snapshot_xmax(pg_current_snapshot())`, the first id a new transaction can be given. No
/// transaction of this database has reached that number yet, so a cursor holding it came from
/// another cluster: a restored or cloned one, whose rows this log cannot show. That test is
/// `foreign_cursor` on its own because a reader of another cluster is not one whose history was
/// taken away: it stands at the front of a log it has never read, and can be sent there.
const EVENT_HORIZON_SQL: &str = concat!(
    "select o.transaction::text as transaction, o.id, \
     $1::xid8 >= pg_snapshot_xmax(pg_current_snapshot()) as foreign_cursor, \
     coalesce(($1::xid8, $2::bigint) < (o.transaction, o.id), false) \
     or $1::xid8 >= pg_snapshot_xmax(pg_current_snapshot()) as truncated \
     from (select 1) s \
     left join (select e.transaction, e.id from public.seller_api_events e \
                 where e.seller_uid = $3 \
                   and ",
    order_view!(),
    " \
                 and e.transaction < pg_snapshot_xmin(pg_current_snapshot()) \
                 order by e.transaction, e.id limit 1) o on true",
);

#[derive(Debug, Clone)]
pub struct Grant {
    pub id: uuid::Uuid,
    pub seller_uid: String,
    pub client: String,
    pub label: String,
    pub scope: String,
    pub webhook_url: String,
    /// The day a token connected this way stops working. `None` is what every grant made by hand has
    /// always had: no end, and its place among the ten.
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    shared_secret: Value,
}

impl Grant {
    /// The webhook signing secret, decrypted.
    pub fn shared_secret(&self) -> Result<String, ApiError> {
        open_secret(&self.shared_secret)
    }
}

/// What a tool scope is worth, and `None` for every other grant: the words the CLI and the approve
/// page use for the same pair the scope holds.
pub fn tool_access(scope: &str) -> Option<&'static str> {
    match scope {
        SCOPE_TOOL_READ => Some("read"),
        SCOPE_TOOL_SELL => Some("sell"),
        _ => None,
    }
}

/// A grant that still works, so the place an expired token holds is free at once:
/// `seller_api_grants` has no worker that sweeps them.
const LIVE_GRANTS: &str = "revoked_at is null and (expires_at is null or expires_at > now())";

pub fn is_missing_table(error: &sqlx::Error) -> bool {
    error.as_database_error().and_then(|e| e.code()).as_deref() == Some("42P01")
}

/// A schema the reader is not standing on: 115's tables not applied, or applied without the
/// columns a statement of this path names — which is what `42703` on a cursor read means, a
/// database older than the build asking it. Both are answered the way a missing table is,
/// because an operator who restores a snapshot and reads the log gets the same instruction
/// either way: apply the migrations, this endpoint is not off.
pub fn is_missing_schema(error: &sqlx::Error) -> bool {
    matches!(
        error.as_database_error().and_then(|e| e.code()).as_deref(),
        Some("42P01") | Some("42703")
    )
}

/// A database error on a grant route. The tables arrive with migration 115;
/// before it the routes answer 503 instead of a generic 500.
pub fn store_error(error: sqlx::Error) -> ApiError {
    if is_missing_table(&error) {
        return ApiError::unavailable("The seller API is not enabled yet.").with_code("seller_api_disabled");
    }
    error.into()
}

/// A database error on the cursor read: `store_error` for a missing table and for a column
/// this build names and this database has not got.
pub fn read_store_error(error: sqlx::Error) -> ApiError {
    if is_missing_schema(&error) {
        return ApiError::unavailable("The seller API is not enabled yet.")
            .with_code("seller_api_disabled");
    }
    error.into()
}

fn encryption_key() -> Option<String> {
    std::env::var("CARDTRADER_TOKEN_ENCRYPTION_KEY").ok().filter(|v| !v.trim().is_empty())
}

pub fn seal_secret(secret: &str) -> Result<Value, ApiError> {
    pokoin_external::crypto::encrypt_secret(secret, encryption_key().as_deref())
        .ok_or_else(|| ApiError::internal("Seller API secrets cannot be stored: no encryption key."))
}

pub fn open_secret(sealed: &Value) -> Result<String, ApiError> {
    pokoin_external::crypto::decrypt_secret(sealed, encryption_key().as_deref())
        .map_err(|_| ApiError::internal("Seller API secret could not be read."))
}

/// `pkn_` plus 32 random bytes, base64url.
pub fn new_token() -> String {
    format!("{TOKEN_PREFIX}{}", pokoin_external::crypto::random_secret(32, &mut rand::thread_rng()))
}

pub fn new_shared_secret() -> String {
    pokoin_external::crypto::random_secret(32, &mut rand::thread_rng())
}

pub fn token_hash(token: &str) -> String {
    pokoin_external::crypto::sha256_hex(token.as_bytes())
}

/// What the seller sees in their list of grants: enough to tell tokens apart.
pub fn token_prefix(token: &str) -> String {
    token.chars().take(TOKEN_PREFIX.len() + 6).collect()
}

/// `card rails` → `card-rails`; letters, digits and dashes only.
pub fn clean_client(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    let out = out.trim_end_matches('-').to_string();
    match out.as_str() {
        "card-rails" | "cardrail" | "card-rail" => CLIENT_CARDRAILS.into(),
        _ => out,
    }
}

pub fn scope_for(client: &str) -> &'static str {
    if client == CLIENT_CARDRAILS {
        SCOPE_CARDRAILS
    } else if client == CLIENT_TCGPLAYER_BOX {
        SCOPE_CHANNEL_TCGPLAYER
    } else {
        SCOPE_STOCK
    }
}

/// Stock connectors refuse a channel-sync box token. Card Rails still requires
/// its own scope; the generic connector still accepts every other grant.
pub fn connector_scope_ok(scope: &str, cardrails: bool) -> bool {
    if scope == SCOPE_CHANNEL_TCGPLAYER {
        return false;
    }
    !cardrails || scope == SCOPE_CARDRAILS
}

/// A grant just created. `token` and `shared_secret` are shown once; the row
/// keeps the hash and the sealed secret.
pub struct IssuedGrant {
    pub id: uuid::Uuid,
    pub client: String,
    pub label: String,
    pub scope: String,
    pub token_prefix: String,
    pub webhook_url: String,
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
    pub last_used_at: Option<chrono::DateTime<chrono::Utc>>,
    pub token: String,
    pub shared_secret: String,
    /// Whether this grant is pushed in batches (2.3). False is what every grant was
    /// before it existed, and what a tool gets unless it asks.
    pub batch_delivery: bool,
}

impl IssuedGrant {
    /// The JSON `POST /api/seller-api-grants` returns for `action: create`.
    pub fn public_json(&self) -> Value {
        let stamp = |at: Option<chrono::DateTime<chrono::Utc>>| {
            at.map(|t| json!(t.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)))
                .unwrap_or(Value::Null)
        };
        json!({
            "grant": {
                "id": self.id.to_string(),
                "client": self.client,
                "label": self.label,
                "scope": self.scope,
                "tokenPrefix": self.token_prefix,
                "webhookUrl": self.webhook_url,
                "createdAt": stamp(self.created_at),
                "lastUsedAt": stamp(self.last_used_at),
                "batchDelivery": self.batch_delivery,
            },
            "token": self.token,
            "sharedSecret": self.shared_secret,
        })
    }
}

/// Insert one live grant for `client`, or 409 when the seller is at the cap.
/// The caller has already cleaned `client`. `batch` opts the grant into the batched
/// push of 2.3; `false` is the shape every grant had before it.
#[allow(clippy::result_large_err)]
pub async fn issue_grant(
    state: &DomainState,
    uid: &str,
    client: &str,
    label: &str,
    batch: bool,
) -> Result<IssuedGrant, ApiError> {
    let token = new_token();
    let secret = new_shared_secret();
    let sealed = seal_secret(&secret)?;
    let row = sqlx::query(&format!(
        "insert into public.seller_api_grants (seller_uid, client, label, scope, token_hash, \
         token_prefix, shared_secret, batch_delivery) \
         select $1, $2, $3, $4, $5, $6, $7, $8 \
         where (select count(*) from public.seller_api_grants \
         where seller_uid = $1 and {LIVE_GRANTS}) < $9 \
         returning id, client, label, scope, token_prefix, webhook_url, created_at, last_used_at, \
         batch_delivery, expires_at",
    ))
    .bind(uid)
    .bind(client)
    .bind(label)
    .bind(scope_for(client))
    .bind(token_hash(&token))
    .bind(token_prefix(&token))
    .bind(sealed)
    .bind(batch)
    .bind(MAX_GRANTS)
    .fetch_optional(state.write_db())
    .await
    .map_err(store_error)?
    .ok_or_else(|| ApiError::conflict("Revoke a token before creating another.").with_code("grant_limit"))?;
    Ok(IssuedGrant {
        id: row.try_get("id").map_err(store_error)?,
        client: row.try_get("client").map_err(store_error)?,
        label: row.try_get("label").map_err(store_error)?,
        scope: row.try_get("scope").map_err(store_error)?,
        token_prefix: row.try_get("token_prefix").map_err(store_error)?,
        webhook_url: row.try_get("webhook_url").map_err(store_error)?,
        created_at: row.try_get("created_at").map_err(store_error)?,
        last_used_at: row.try_get("last_used_at").map_err(store_error)?,
        batch_delivery: row.try_get("batch_delivery").map_err(store_error)?,
        token,
        shared_secret: secret,
    })
}

/// The token a tool gets when its code is answered, in the caller's transaction: marking the code
/// used and writing the token are one move, so a tool that is refused halfway collects nothing and
/// can ask again.
///
/// `Ok(None)` is the account being at [`MAX_GRANTS`] live tokens: the caller leaves the code
/// approved, and the next poll gets the token as soon as one of them runs out or is revoked. A tool
/// grant has no webhook, so it has no shared secret — the column holds JSON null, and `connect`
/// answers without it.
#[allow(clippy::result_large_err)]
pub async fn issue_tool_grant(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    uid: &str,
    label: &str,
    access: &str,
    days: i64,
) -> Result<Option<(String, chrono::DateTime<chrono::Utc>)>, ApiError> {
    let token = new_token();
    let scope = if access == "sell" {
        SCOPE_TOOL_SELL
    } else {
        SCOPE_TOOL_READ
    };
    let row = sqlx::query(&format!(
        "insert into public.seller_api_grants (seller_uid, client, label, scope, token_hash, \
         token_prefix, shared_secret, expires_at, writes) \
         select $1, $2, $3, $4, $5, $6, 'null'::jsonb, \
           now() + make_interval(days => $7::integer), 0 \
         where (select count(*) from public.seller_api_grants \
         where seller_uid = $1 and {LIVE_GRANTS}) < $8 \
         returning expires_at",
    ))
    .bind(uid)
    .bind(CLIENT_TOOL)
    .bind(label)
    .bind(scope)
    .bind(token_hash(&token))
    .bind(token_prefix(&token))
    .bind(days as i32)
    .bind(MAX_GRANTS)
    .fetch_optional(&mut **tx)
    .await
    .map_err(store_error)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let expires_at = row
        .try_get::<chrono::DateTime<chrono::Utc>, _>("expires_at")
        .map_err(store_error)?;
    Ok(Some((token, expires_at)))
}

/// Why the day's count refused a write: its day of writes ran out, with the seconds until the count
/// begins again, or the count itself could not be taken.
pub enum Writes {
    OverTheDay(i64),
    Unchecked,
}

/// The day's count of a tool that may sell, moved by one conditional statement: `writes_on` says
/// which UTC day was counted, so the hundred-and-first write of a day is refused by the same
/// statement that would have taken the hundredth, and two writes that arrive together cannot both
/// pass the cap. Every other grant has `writes_on` null and is never asked.
pub async fn take_write(state: &DomainState, id: uuid::Uuid) -> Result<(), Writes> {
    let row = sqlx::query(
        "with day as ( \
           select (now() at time zone 'utc')::date as today, \
             86400 - (floor(extract(epoch from now()))::bigint % 86400) as wait_seconds), \
         took as ( \
           update public.seller_api_grants as g \
             set writes = case when g.writes_on = day.today then g.writes + 1 else 1 end, \
                 writes_on = day.today \
            from day \
            where g.id = $1 and g.revoked_at is null \
              and (g.writes_on is distinct from day.today or g.writes < $2) \
            returning 1) \
         select exists (select 1 from took) as took, (select wait_seconds from day) as wait_seconds",
    )
    .bind(id)
    .bind(TOOL_WRITES_PER_DAY)
    .fetch_one(state.write_db())
    .await;
    match row {
        Ok(row) if row.try_get::<bool, _>("took").unwrap_or(false) => Ok(()),
        Ok(row) => Err(Writes::OverTheDay(
            row.try_get::<i64, _>("wait_seconds").unwrap_or(0),
        )),
        // A limit is worth nothing if a store that cannot answer lets the write through: the write
        // is refused until the count can be taken again.
        Err(error) => {
            tracing::error!(%error, "seller_api: the daily write count failed");
            Err(Writes::Unchecked)
        }
    }
}

/// An address Pokoin may post to: not this host, not a private network.
pub fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_documentation()
                || v4.is_unspecified()
                || v4.is_multicast()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (18..20).contains(&o[1]))
                || o[0] >= 240)
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return public_ip(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            !(v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80)
        }
    }
}

/// A webhook URL a grant may register. Empty clears it. HTTPS on the default
/// port to a named public host: no IP literals, credentials or local names.
pub fn clean_webhook_url(raw: &str) -> Result<String, ApiError> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(String::new());
    }
    let refuse = |message: &str| ApiError::bad_request(message).with_code("webhook_url_invalid");
    if raw.len() > 500 {
        return Err(refuse("Webhook URL is too long."));
    }
    let url = reqwest::Url::parse(raw).map_err(|_| refuse("Webhook URL is not a valid URL."))?;
    if url.scheme() != "https" {
        return Err(refuse("Webhook URL must use https."));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(refuse("Webhook URL must not contain credentials."));
    }
    if url.port().is_some_and(|port| port != 443) {
        return Err(refuse("Webhook URL must use the default https port."));
    }
    let host = url.host_str().unwrap_or_default().trim_end_matches('.').to_lowercase();
    if host.starts_with('[') || host.parse::<IpAddr>().is_ok() {
        return Err(refuse("Webhook URL must name a host, not an IP address."));
    }
    if !host.contains('.')
        || ["localhost", "local", "internal", "lan", "home", "test", "invalid"]
            .iter()
            .any(|tld| host == *tld || host.ends_with(&format!(".{tld}")))
    {
        return Err(refuse("Webhook URL must be a public host."));
    }
    Ok(url.to_string())
}

fn grant_from_row(row: &sqlx::postgres::PgRow) -> Result<Grant, sqlx::Error> {
    Ok(Grant {
        id: row.try_get("id")?,
        seller_uid: row.try_get("seller_uid")?,
        client: row.try_get("client")?,
        label: row.try_get("label")?,
        scope: row.try_get("scope")?,
        webhook_url: row.try_get("webhook_url")?,
        expires_at: row.try_get("expires_at")?,
        shared_secret: row.try_get("shared_secret")?,
    })
}

/// The live grant behind a `Bearer pkn_…` header. Read on the writer so a
/// revoked token stops working at once. A token whose day has passed is answered
/// exactly as a revoked one is, so nobody can tell the two apart from outside.
pub async fn authenticate(state: &DomainState, headers: &HeaderMap) -> Result<Grant, ApiError> {
    let header = headers.get("authorization").and_then(|h| h.to_str().ok());
    let token = crate::auth::bearer(header).map_err(|_| {
        ApiError::unauthorized("Missing Pokoin API token.").with_code("seller_api/missing-token")
    })?;
    let refused = || ApiError::unauthorized("Invalid or revoked Pokoin API token.").with_code("seller_api/invalid-token");
    let token = token.trim();
    if !token.starts_with(TOKEN_PREFIX) || token.len() > 200 {
        return Err(refused());
    }
    let row = sqlx::query(&format!(
        "select id, seller_uid, client, label, scope, webhook_url, shared_secret, expires_at, \
         (last_used_at is null or last_used_at < now() - interval '5 minutes') as stale \
         from public.seller_api_grants where token_hash = $1 and {LIVE_GRANTS}"
    ))
    .bind(token_hash(token))
    .fetch_optional(state.write_db())
    .await
    .map_err(store_error)?
    .ok_or_else(refused)?;
    let grant = grant_from_row(&row).map_err(store_error)?;
    if row.try_get::<bool, _>("stale").unwrap_or(false) {
        let _ = sqlx::query("update public.seller_api_grants set last_used_at = now() where id = $1")
            .bind(grant.id)
            .execute(state.write_db())
            .await;
    }
    Ok(grant)
}

/// The JSON a webhook carries and the event log stores. Same envelope as a
/// CardTrader webhook: `id`, `time`, `cause`, `object_class`, `object_id`,
/// `mode`, `data`.
pub fn envelope(event_id: &str, cause: &str, object_class: &str, object_id: &str, data: Value, now_ms: i64) -> String {
    json!({
        "id": event_id,
        "time": now_ms / 1000,
        "cause": cause,
        "object_class": object_class,
        "object_id": object_id,
        "mode": "live",
        "data": data,
    })
    .to_string()
}

/// Log an event for a seller and queue it for every grant with a webhook.
/// Sellers without a live grant log nothing. Repeating an `event_id` is a
/// no-op, so callers that retry never deliver twice.
pub async fn log_event(
    db: &PgPool,
    seller_uid: &str,
    event_id: &str,
    cause: &str,
    object_class: &str,
    object_id: &str,
    data: Value,
    now_ms: i64,
) -> Result<u64, sqlx::Error> {
    if seller_uid.trim().is_empty() || event_id.is_empty() {
        return Ok(0);
    }
    let body = envelope(event_id, cause, object_class, object_id, data, now_ms);
    match sqlx::query(LOG_SQL).bind(seller_uid).bind(event_id).bind(cause).bind(body).execute(db).await {
        Ok(done) => Ok(done.rows_affected()),
        Err(error) if is_missing_table(&error) => Ok(0),
        Err(error) => Err(error),
    }
}

/// `listing.changed` outbox mutation → webhook cause.
pub fn listing_cause(mutation: &str) -> &'static str {
    match mutation {
        "LISTING_CREATED" => "listing.create",
        "LISTING_DELETED" => "listing.destroy",
        _ => "listing.update",
    }
}

/// The listing a `listing.*` event describes, from the outbox payload.
pub fn listing_data(payload: &Value) -> Value {
    let listing = &payload["merchantListing"];
    json!({
        "listing_id": payload["listingId"],
        "card_id": payload["cardId"],
        "game": payload["game"],
        "quantity": payload["quantityAvailable"],
        "status": payload["status"],
        "mutation": payload["mutation"],
        "price_pkn": listing["pricePkn"],
        "condition": listing["condition"],
        "language": listing["language"],
        "name": listing["cardName"],
        "set_name": listing["setName"],
        "collector_number": listing["collectorNumber"],
    })
}

/// Log the listing event of one outbox row.
pub async fn log_listing_event(
    state: &DomainState,
    outbox_id: i64,
    payload: &Value,
) -> Result<u64, sqlx::Error> {
    log_listing_change(state.write_db(), outbox_id, payload, state.now_ms()).await
}

/// The same on a pool. This is the path that existed before the listing trigger of
/// `scripts/sql/179_seller_event_trigger.sql`, and it keeps its key
/// (`listing:<outbox row>`) and its body unchanged: it is not the same event as the
/// trigger's, and the two are never both written, because the insert below tests for
/// the trigger and does nothing while it is on the table. The trigger covers every
/// write of a listing, this one only the changes that queue an outbox row, so the
/// path is dropped in a release after the trigger's.
pub async fn log_listing_change(
    db: &PgPool,
    outbox_id: i64,
    payload: &Value,
    now_ms: i64,
) -> Result<u64, sqlx::Error> {
    let seller = crate::listing_live::field(payload, "sellerUid", 160);
    if seller.trim().is_empty() {
        return Ok(0);
    }
    let listing = crate::listing_live::field(payload, "listingId", 80);
    let cause = listing_cause(payload["mutation"].as_str().unwrap_or_default());
    let event_id = format!("listing:{outbox_id}");
    let body = envelope(
        &event_id,
        cause,
        "Listing",
        &listing,
        listing_data(payload),
        now_ms,
    );
    match sqlx::query(LISTING_LOG_SQL)
        .bind(&seller)
        .bind(&event_id)
        .bind(cause)
        .bind(&body)
        .execute(db)
        .await
    {
        Ok(done) => Ok(done.rows_affected()),
        Err(error) if is_missing_table(&error) => Ok(0),
        Err(error) => Err(error),
    }
}

/// One row of the read: where it stands, what it is, and the body as stored.
pub struct EventRow {
    pub transaction: String,
    pub id: i64,
    pub cause: String,
    pub body: String,
}

/// The position an id cursor stands at. This endpoint answered with a whole number
/// before the pair existed, so a tool that stored one still has it; the row it names
/// says where that number was in the order that counts (3.3). Nothing comes back for
/// a row the retention has taken, which is the reader's cue to start over. The seller is
/// part of the lookup: the ids of one log are one sequence for every seller, so a number
/// a reader sends is resolved only among the rows that reader can read.
pub async fn event_position(
    db: &PgPool,
    seller_uid: &str,
    id: i64,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "select transaction::text from public.seller_api_events \
         where seller_uid = $1 and id = $2",
    )
    .bind(seller_uid)
    .bind(id)
    .fetch_optional(db)
    .await
}

/// A page of one seller's log, in position order, and whether the log holds more than
/// the page (3.2, 3.3). `limit + 1` rows are fetched and the last one is left off the
/// page: a full page is not the end of the log, and a single count answers "is there
/// more" without a second query. `orders_only` is the `sales` view.
pub async fn event_page(
    db: &PgPool,
    seller_uid: &str,
    cursor: &str,
    id: i64,
    orders_only: bool,
    limit: i64,
) -> Result<(Vec<EventRow>, bool), sqlx::Error> {
    let rows = sqlx::query(EVENT_PAGE_SQL)
        .bind(seller_uid)
        .bind(cursor)
        .bind(id)
        .bind(orders_only)
        .bind(limit + 1)
        .fetch_all(db)
        .await?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(EventRow {
            transaction: row.try_get("transaction")?,
            id: row.try_get::<i64, _>("id")?,
            cause: row.try_get("cause")?,
            body: row.try_get("body")?,
        });
    }
    let more = out.len() as i64 > limit;
    Ok((out, more))
}

/// What the end of the reachable log answers about a cursor (3.3).
pub struct Horizon {
    /// The oldest position a reader can still be handed, `None` when the log holds no row below the
    /// horizon of what is finished.
    pub oldest: Option<(String, i64)>,
    /// The cursor names a transaction at or above the first id this server can be given, so it was
    /// written in another cluster and this log never held its rows. It is `truncated` too, and the
    /// answer differs: a foreign cursor can be sent to the beginning of this log, a cursor below a
    /// row this one pruned cannot.
    pub foreign: bool,
    /// Rows the cursor has not passed are out of its reach for good: the reader takes `listings` in
    /// full and goes on from the cursor of this answer.
    pub truncated: bool,
}

/// The oldest position the log holds for a seller, and whether a cursor is below it: that is what
/// tells the end of the retention window apart from nothing having changed, and a cursor of another
/// database apart from a cursor of this one (3.3). One answer always comes back, because a seller
/// with no event has to be told about a cursor that never read here.
pub async fn event_horizon(
    db: &PgPool,
    seller_uid: &str,
    cursor: &str,
    id: i64,
    orders_only: bool,
) -> Result<Horizon, sqlx::Error> {
    let row = sqlx::query(EVENT_HORIZON_SQL)
        .bind(cursor)
        .bind(id)
        .bind(seller_uid)
        .bind(orders_only)
        .fetch_one(db)
        .await?;
    let transaction: Option<String> = row.try_get("transaction")?;
    let id: Option<i64> = row.try_get("id")?;
    Ok(Horizon {
        oldest: transaction.zip(id),
        foreign: row.try_get::<bool, _>("foreign_cursor")?,
        truncated: row.try_get::<bool, _>("truncated")?,
    })
}

/// One seller's part of a paid order, shaped like a CardTrader order: the
/// lines carry the Pokoin listing id a tool mapped its stock to.
pub fn order_data(order_id: &str, state_label: &str, at: &str, lines: &[&Value]) -> Value {
    let currency = lines.first().map(|line| line["currency"].clone()).unwrap_or(Value::Null);
    json!({
        "id": order_id,
        "code": order_id,
        "state": state_label,
        "paid_at": at,
        "placed_at": at,
        "currency": currency,
        "order_items": lines.iter().enumerate().map(|(index, line)| json!({
            "id": format!("{order_id}:{}:{index}", line["listingId"].as_str().unwrap_or_default()),
            "listing_id": line["listingId"],
            "card_id": line["cardId"],
            "name": line["cardName"],
            "quantity": line["quantity"],
            "unit_price_pkn": line["unitPricePkn"],
            "condition": line["condition"],
            "language": line["language"],
        })).collect::<Vec<_>>(),
    })
}

/// `order.create` for every seller on a paid order. `sales` are the
/// `marketplace_sales` documents just written for it. Best effort: the sale
/// is already recorded, and a failure here is logged, not returned.
pub async fn log_order_paid(state: &DomainState, order_id: &str, sales: &[Value]) {
    let mut sellers: Vec<&str> = sales.iter().filter_map(|sale| sale["sellerUid"].as_str()).collect();
    sellers.sort_unstable();
    sellers.dedup();
    let at = state.now_iso();
    for seller in sellers {
        let lines: Vec<&Value> = sales.iter().filter(|sale| sale["sellerUid"] == seller).collect();
        let logged = log_event(
            state.write_db(),
            seller,
            &format!("order.create:{order_id}"),
            "order.create",
            "Order",
            order_id,
            order_data(order_id, "paid", &at, &lines),
            state.now_ms(),
        )
        .await;
        if let Err(error) = logged {
            tracing::warn!(%error, order_id, "seller api: order.create not logged");
        }
    }
}

/// `order.destroy`: the seller refunded the order and its sales were voided.
pub async fn log_order_cancelled(state: &DomainState, order_id: &str, seller_uid: &str) {
    let at = state.now_iso();
    let data = json!({"id": order_id, "code": order_id, "state": "canceled", "cancelled_at": at});
    let logged = log_event(
        state.write_db(),
        seller_uid,
        &format!("order.destroy:{order_id}"),
        "order.destroy",
        "Order",
        order_id,
        data,
        state.now_ms(),
    )
    .await;
    if let Err(error) = logged {
        tracing::warn!(%error, order_id, "seller api: order.destroy not logged");
    }
}

/// The pushes this process has on its way, by grant (2.5: never two of one grant from one
/// process). Only the worker loop claims, so the list is added to by one task and taken
/// apart by the tasks that finish; a lock held across no `.await` is all that needs.
#[derive(Default)]
pub struct Busy(std::sync::Mutex<Vec<uuid::Uuid>>);

impl Busy {
    /// The grants a claim must leave alone.
    fn held(&self) -> Vec<uuid::Uuid> {
        self.0.lock().map(|held| held.clone()).unwrap_or_default()
    }

    fn count(&self) -> usize {
        self.0.lock().map(|held| held.len()).unwrap_or(0)
    }

    /// Stand `grant` aside for as long as the returned guard lives, and wake the loop when it
    /// goes back: a finished push is the moment another grant's turn comes round.
    fn take(self: &std::sync::Arc<Self>, grant: uuid::Uuid, wake: &std::sync::Arc<Notify>) -> Hold {
        if let Ok(mut held) = self.0.lock() {
            held.push(grant);
        }
        Hold {
            busy: std::sync::Arc::clone(self),
            wake: std::sync::Arc::clone(wake),
            grant,
        }
    }
}

/// One grant held for one push, by the task making it. Its drop is the whole of the release, so
/// a grant is never left standing aside by a push that ended early — returned, panicked, or
/// cancelled with the process shutting down.
struct Hold {
    busy: std::sync::Arc<Busy>,
    wake: std::sync::Arc<Notify>,
    grant: uuid::Uuid,
}

impl Drop for Hold {
    fn drop(&mut self) {
        if let Ok(mut held) = self.busy.0.lock() {
            held.retain(|one| *one != self.grant);
        }
        // Waking on the way out is what keeps a plain grant's next event from waiting for the
        // idle timeout: the worker asks again as soon as a push is off its hands.
        self.wake.notify_one();
    }
}

/// One claim, ready to post: the body it sends, the headers that name its first event, and
/// what recording the answer needs. The rows are the ids of `seller_webhook_deliveries`;
/// they are already claimed, with their attempt count raised and their next wait set.
pub struct Push {
    grant: uuid::Uuid,
    ids: Vec<i64>,
    events: usize,
    attempts: i32,
    oldest_seconds: i64,
    url: String,
    secret: Value,
    body: String,
    cause: String,
    delivery: String,
    batch: bool,
}

/// What a push puts on the wire: the exact bytes it posts, and the headers that sign and name
/// them (1.4).
pub struct Outbound {
    pub body: String,
    pub headers: Vec<(&'static str, String)>,
}

impl Push {
    /// The grant this push belongs to, which is what the worker holds a slot under and what a
    /// test of the turns reads.
    pub fn grant(&self) -> uuid::Uuid {
        self.grant
    }

    /// How many events the push carries: one for a plain grant, as many as the claim took for a
    /// batching grant. A claim that found nothing left to send returns no push at all.
    pub fn events(&self) -> usize {
        self.events
    }

    /// The request this push makes, signed with `secret` at `timestamp`. Pure: the body is the
    /// one built at the claim and never re-serialised, and both signatures are taken over those
    /// bytes. `timestamp` is a caller's argument rather than the clock because the same bytes are
    /// signed afresh on every retry — an event that has waited a week is not refused for its age
    /// (1.4).
    pub fn outbound(&self, secret: &str, timestamp: i64) -> Outbound {
        Outbound {
            body: self.body.clone(),
            headers: vec![
                ("content-type", "application/json".to_string()),
                ("user-agent", "Pokoin-Webhooks/1".to_string()),
                ("signature", sign(self.body.as_bytes(), secret)),
                ("x-pokoin-event", self.cause.clone()),
                ("x-pokoin-delivery", self.delivery.clone()),
                ("x-pokoin-timestamp", timestamp.to_string()),
                (
                    "x-pokoin-signature",
                    sign_at(self.body.as_bytes(), secret, timestamp),
                ),
            ],
        }
    }
}

/// 2.3's batch body. The stored envelopes go in as they stand, because a receiver verifies
/// `signature` over the whole body and a re-serialised copy of a body is not the bytes the
/// event was logged with: `serde_json` sorts the keys of an object and writes a price the
/// way it parsed it. The order is the position order the rows came back in.
fn batch_body(bodies: &[String], settled: (&str, i64)) -> String {
    let mut out = String::from("{\"events\":[");
    for (index, body) in bodies.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(body);
    }
    out.push_str("],\"settledThrough\":[\"");
    out.push_str(settled.0);
    out.push_str("\",\"");
    out.push_str(&settled.1.to_string());
    out.push_str("\"],\"batch\":true}");
    out
}

/// Take the grant whose turn it is, its due rows, and build what the push sends (2.3, 2.5).
/// `None` when no grant has anything due. Every statement here is one statement: the queue
/// is committed and unlocked before the push starts, so no lock of a row, a grant or a
/// transaction is held while the network is being waited for.
pub async fn claim(state: &DomainState, busy: &Busy) -> Result<Option<Push>, sqlx::Error> {
    let db = state.write_db();
    let Some(picked) = sqlx::query(PICK_SQL)
        .bind(busy.held())
        .fetch_optional(db)
        .await?
    else {
        return Ok(None);
    };
    let grant: uuid::Uuid = picked.try_get("id")?;
    let seller_uid: String = picked.try_get("seller_uid")?;
    let batch: bool = picked.try_get("batch_delivery")?;
    let claimed = sqlx::query(CLAIM_SQL)
        .bind(grant)
        .bind(if batch { BATCH_LIMIT } else { 1 })
        .fetch_all(db)
        .await?;
    let ids: Vec<i64> = claimed
        .iter()
        .filter_map(|row| row.try_get("id").ok())
        .collect();
    if ids.is_empty() {
        // Another host took them, or a cursor read closed them: nothing of this grant is due.
        return Ok(None);
    }
    let attempts = claimed
        .iter()
        .filter_map(|row| row.try_get::<i32, _>("attempts").ok())
        .max()
        .unwrap_or(1);
    let got = bodies_of(db, grant, &ids).await?;
    if got.items.is_empty() {
        // Every event of the claim went away with its row, or none of them could be read: there
        // is nothing left to send, and nothing to record either.
        return Ok(None);
    }
    let ids = got.ids;
    let events = got.items.len();
    let mut items = got.items;
    let body = if batch {
        // A `settledThrough` the store would not give is no reason to hold a batch back. The rows
        // have spent an attempt by now, and sending nothing is worse than sending a lower promise:
        // 2.4's value only ever moves a tool's cursor forward, so `("0", 0)` promises nothing and the
        // next batch says whatever is true by then.
        let settled = match settled_through(db, grant, &ids, &seller_uid).await {
            Ok(settled) => settled,
            Err(error) => {
                tracing::warn!(
                    msg = "seller_settled_read_failed",
                    %error,
                    grant = %grant,
                    "seller api: the batch goes out promising no position at all"
                );
                ("0".to_string(), 0)
            }
        };
        batch_body(&items, (&settled.0, settled.1))
    } else {
        items.remove(0)
    };
    Ok(Some(Push {
        grant,
        ids,
        events,
        attempts,
        oldest_seconds: got.oldest_seconds,
        url: picked.try_get("webhook_url")?,
        secret: picked.try_get("shared_secret")?,
        body,
        cause: got.cause,
        delivery: got.delivery,
        batch,
    }))
}

/// The bodies a claim carries: the rows that can be sent, their stored bodies in position order,
/// the first event's cause and delivery id, and how long the oldest of them has waited.
///
/// A body that is not JSON is left out and its row stood down (2.3), because one unreadable row
/// would otherwise make a receiver refuse a batch of ninety-nine good ones — and then have it
/// retried eight times over. The read of the log meets the same row with the same answer: it
/// passes it, and reports the page as not complete (3.2).
async fn bodies_of(db: &PgPool, grant: uuid::Uuid, ids: &[i64]) -> Result<Bodies, sqlx::Error> {
    let rows = sqlx::query(BODIES_SQL).bind(ids).fetch_all(db).await?;
    let mut got = Bodies::default();
    for row in rows {
        let body: String = row.try_get("body")?;
        if serde_json::from_str::<Value>(&body).is_err() {
            let id: i64 = row.try_get("id")?;
            tracing::error!(
                msg = "seller_event_unreadable",
                grant = %grant,
                delivery = id,
                event_pk = row.try_get::<i64, _>("event_pk").unwrap_or_default(),
                "seller api: an event body is not json, so it is not pushed"
            );
            sqlx::query(DEAD_SQL)
                .bind(id)
                .bind("body unreadable")
                .execute(db)
                .await?;
            continue;
        }
        if got.ids.is_empty() {
            got.cause = row.try_get("cause")?;
            got.delivery = row.try_get::<i64, _>("id")?.to_string();
        }
        let waited = row.try_get::<i64, _>("age_seconds").unwrap_or(0);
        got.oldest_seconds = got.oldest_seconds.max(waited);
        got.ids.push(row.try_get("id")?);
        got.items.push(body);
    }
    Ok(got)
}

/// What `bodies_of` read: see it for what the fields hold.
#[derive(Default)]
struct Bodies {
    ids: Vec<i64>,
    items: Vec<String>,
    cause: String,
    delivery: String,
    oldest_seconds: i64,
}

/// The `settledThrough` of 2.4 for this batch: the greatest position that will be settled
/// once it is accepted, `("0", "0")` when nothing is settled yet.
async fn settled_through(
    db: &PgPool,
    grant: uuid::Uuid,
    ids: &[i64],
    seller_uid: &str,
) -> Result<(String, i64), sqlx::Error> {
    let row = sqlx::query(SETTLED_SQL)
        .bind(grant)
        .bind(ids)
        .bind(seller_uid)
        .fetch_one(db)
        .await?;
    Ok((row.try_get("transaction")?, row.try_get::<i64, _>("id")?))
}

/// How a push came back: whatever the receiver answered in `Ok`, or the reason nothing did, and
/// how long the attempt took. `record` is what turns one of these into the queue's state, so a
/// test can hand it any answer a network can give without a socket of its own.
pub struct Answer {
    pub outcome: Result<u16, String>,
    pub ms: u64,
}

impl Answer {
    /// A `2xx` is an acceptance (2.3).
    pub fn accepted(&self) -> bool {
        matches!(&self.outcome, Ok(status) if (200..300).contains(status))
    }
}

/// Write a push's answer down (2.3, 2.5). A `2xx` closes every row of it as delivered by push and
/// clears the grant's wait; anything else leaves every row open, each with the attempt count and
/// the backoff the claim gave it, and stands the grant down until its next try — counted on the
/// grant, so one row that cannot be delivered holds no other event of the shop behind it. A row a
/// cursor read closed while the push was on its way stays closed, as delivered by read (3.3).
///
/// One log line, holding the grant, how many events, how long, what was answered and how old the
/// oldest event was. Never the body, never the host, never the secret.
pub async fn record(state: &DomainState, push: &Push, answer: &Answer) -> Result<(), sqlx::Error> {
    let db = state.write_db();
    let accepted = answer.accepted();
    let (status, reason) = match &answer.outcome {
        Ok(status) => (
            Some(i32::from(*status)),
            if accepted {
                None
            } else {
                Some(format!("http {status}"))
            },
        ),
        Err(reason) => (None, Some(reason.clone())),
    };
    tracing::info!(
        msg = "seller_webhook_push",
        grant = %push.grant,
        events = push.events as i64,
        ms = answer.ms,
        status = ?status,
        oldest_seconds = push.oldest_seconds,
        batch = push.batch,
        ok = accepted,
        "seller api: webhook pushed"
    );
    if !accepted && push.attempts >= MAX_ATTEMPTS {
        // The marker ops read for `push_dead` (section 8): these rows will not be claimed again,
        // until a cursor read accepts them or the prune retires the events under them.
        tracing::warn!(
            msg = "seller_webhook_dead_letter",
            grant = %push.grant,
            events = push.events as i64,
            attempts = push.attempts,
            "seller api: webhook out of attempts"
        );
    }
    let text = reason.map(|reason| reason.chars().take(300).collect::<String>());
    sqlx::query(if accepted { CLOSE_SQL } else { KEEP_SQL })
        .bind(&push.ids)
        .bind(status)
        .bind(&text)
        .execute(db)
        .await?;
    sqlx::query(GRANT_GATE_SQL)
        .bind(push.grant)
        .bind(accepted)
        .execute(db)
        .await?;
    Ok(())
}

/// One push: build what it sends, post it, write the answer down. The claim is already committed
/// and its locks are already gone, so nothing is held across the network.
async fn send(state: &DomainState, push: &Push) -> Result<(), sqlx::Error> {
    let answer = match open_secret(&push.secret) {
        Err(_) => Answer {
            outcome: Err("skipped: secret unreadable".to_string()),
            ms: 0,
        },
        Ok(secret) => {
            let at = chrono::Utc::now().timestamp();
            post(&push.url, &push.outbound(&secret, at)).await
        }
    };
    record(state, push, &answer).await
}

/// A cursor read is an acceptance for that grant (2.4, 3.3): one statement closes its open
/// and its exhausted deliveries at or below the cursor the read asked from, as delivered by
/// read. The beginning of the log accepts nothing — a reader that has asked for its first
/// page has promised no row — and a cursor of another cluster is not a promise about this
/// one, so the caller does not ask here at all.
pub async fn accept_read(
    db: &PgPool,
    grant: uuid::Uuid,
    transaction: &str,
    id: i64,
    orders_only: bool,
) -> Result<u64, sqlx::Error> {
    if id <= 0 && transaction.trim().trim_matches('0').is_empty() {
        return Ok(0);
    }
    let done = sqlx::query(ACCEPT_SQL)
        .bind(grant)
        .bind(transaction)
        .bind(id)
        .bind(orders_only)
        .execute(db)
        .await?;
    Ok(done.rows_affected())
}

/// Where a webhook is posted: the host and one address it resolves
/// to. The request is pinned to that address, so a name that later resolves
/// to a private network is never followed.
async fn resolve_target(url: &reqwest::Url) -> Result<(String, SocketAddr), String> {
    let host = url.host_str().ok_or("webhook url has no host")?.to_string();
    let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 443))
        .await
        .map_err(|error| format!("dns: {error}"))?
        .collect();
    if addresses.is_empty() {
        return Err("dns: no address".into());
    }
    if let Some(private) = addresses.iter().find(|address| !public_ip(address.ip())) {
        return Err(format!("refused: {host} resolves to non-public {}", private.ip()));
    }
    Ok((host, addresses[0]))
}

/// `Signature`: base64 HMAC-SHA256 of the exact bytes posted (1.4).
pub fn sign(body: &[u8], secret: &str) -> String {
    let mut mac = hmac_of(secret);
    mac.update(body);
    B64.encode(mac.finalize().into_bytes())
}

/// `X-Pokoin-Signature`: the same key over `"<timestamp>.<body>"` (1.4), taken at the moment
/// the bytes go out — a retry re-signs the stored body with a fresh timestamp, so an event
/// that has waited a week is not refused for its age.
pub fn sign_at(body: &[u8], secret: &str, timestamp: i64) -> String {
    let mut mac = hmac_of(secret);
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    B64.encode(mac.finalize().into_bytes())
}

fn hmac_of(secret: &str) -> Hmac<Sha256> {
    <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes()).expect("hmac takes any key length")
}

/// Post what `Push::outbound` built, and say how long the attempt took: the milliseconds are a
/// property of the post and not of the answer, so they are measured here and carried into it.
async fn post(url: &str, outbound: &Outbound) -> Answer {
    let started = std::time::Instant::now();
    let outcome = attempt(url, outbound).await;
    Answer {
        ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        outcome,
    }
}

/// The request itself: pinned to the address the host resolved to, and refused before a byte of
/// the body goes out if that address is not one Pokoin may post to (115's rule, unchanged).
///
/// The lookup is the one part of an attempt that `reqwest`'s own timeout does not cover, and it is
/// made by hand so the address can be pinned before the request is built: a resolver that has stopped
/// answering would otherwise hold one of the four push slots for as long as it takes to give up. So
/// it has the delivery timeout on it, and the answer of a lookup that did not finish in it is
/// `dns: timeout` — a failed push, which stands the grant down and leaves the rows to their next
/// attempt, instead of a worker that stops.
async fn attempt(url: &str, outbound: &Outbound) -> Result<u16, String> {
    let url = reqwest::Url::parse(url).map_err(|_| "webhook url invalid".to_string())?;
    let (host, address) = tokio::time::timeout(DELIVERY_TIMEOUT, resolve_target(&url))
        .await
        .map_err(|_| "dns: timeout".to_string())??;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(DELIVERY_TIMEOUT)
        .resolve(&host, address)
        .build()
        .map_err(|error| format!("client: {error}"))?;
    let mut request = client.post(url);
    for (name, value) in &outbound.headers {
        request = request.header(*name, value);
    }
    let response = request
        .body(outbound.body.clone())
        .send()
        .await
        .map_err(|error| {
            if error.is_timeout() {
                "timeout".to_string()
            } else {
                format!("send: {error}")
            }
        })?;
    Ok(response.status().as_u16())
}

/// One cycle of the worker, for a caller that wants the whole of it: claim, push, record.
/// `Ok(true)` when a batch was claimed, whatever the receiver answered; the claim already
/// pushed its next attempt back.
pub async fn deliver_once(state: &DomainState) -> Result<bool, sqlx::Error> {
    let busy = Busy::default();
    let Some(push) = claim(state, &busy).await? else {
        return Ok(false);
    };
    send(state, &push).await?;
    Ok(true)
}

/// 3.4's retention. An event goes only when every delivery of it is terminal — closed, or open and
/// past the window on a grant that will never be pushed again, or out of attempts past the window —
/// so an event a live grant still owes is never deleted, and its delivery rows go with it by 115's
/// cascade. A row past the window whose grant gets its webhook URL back is pushed again, because it
/// is due at once; the retire is only for the one that never comes back. Bounded, and best effort:
/// the next hour asks again, and a queue that cannot be pruned must not stop one being pushed.
/// Returns how many events it took.
pub async fn prune(db: &PgPool) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(PRUNE_SQL)
        .bind(EVENT_RETENTION_DAYS)
        .bind(PRUNE_BATCH)
        .execute(db)
        .await?;
    Ok(done.rows_affected())
}

static STARTED: AtomicBool = AtomicBool::new(false);

/// 2.5's idle wait, as a function of how many claims in a row found nothing: `IDLE_WAIT` after the
/// first, doubled after every one after that, and never past `IDLE_WAIT_MAX`. Pure, because the
/// counter it is raised from belongs to the loop and this is the only place the arithmetic is.
fn idle_after(misses: u32) -> Duration {
    let ceiling = IDLE_WAIT_MAX.as_millis();
    let mut waited = IDLE_WAIT.as_millis();
    for _ in 1..misses.max(1) {
        if waited >= ceiling {
            break;
        }
        waited = (waited * 2).min(ceiling);
    }
    Duration::from_millis(u64::try_from(waited).unwrap_or(u64::MAX))
}

/// Wait for the next thing worth doing: a push that came back, or 2.5's idle wait of `wait`. `true`
/// when a push came back, which is the turn the empty-queue doubling stops on. The wait is a ceiling
/// and not a pace — a grant without batching is followed at once by the next one.
async fn idle(wake: &Notify, wait: Duration) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(wait) => false,
        _ = wake.notified() => true,
    }
}

/// The delivery worker: at most `PUSH_SLOTS` pushes on their way at once, from different grants,
/// one batch each, off the request path. Two API instances share the queue through
/// `for update skip locked`, and an endpoint that will not answer holds only its own grant.
pub fn start(state: &DomainState) {
    if cfg!(test)
        || std::env::var("POKOIN_SELLER_WEBHOOK_WORKER").as_deref() == Ok("0")
        || std::env::var("NODE_TEST_CONTEXT").is_ok()
        || STARTED.swap(true, Ordering::AcqRel)
    {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        let busy = std::sync::Arc::new(Busy::default());
        let wake = std::sync::Arc::new(Notify::new());
        let mut last_prune = std::time::Instant::now();
        // How many claims in a row found nothing, which is what the wait of 2.5 is raised from.
        let mut misses = 0_u32;
        loop {
            // The prune is due on the clock, not when the queue happens to be empty (3.4).
            if last_prune.elapsed() >= PRUNE_EVERY {
                last_prune = std::time::Instant::now();
                // A queue that cannot be pruned must not stop one being pushed.
                if let Err(error) = prune(state.write_db()).await {
                    tracing::warn!(%error, "seller webhook prune failed");
                }
            }
            if busy.count() >= PUSH_SLOTS {
                if idle(&wake, idle_after(misses)).await {
                    misses = 0;
                }
                continue;
            }
            match claim(&state, &busy).await {
                // Nothing due anywhere: the idle wait, longer after each turn that found nothing, and
                // the loop asks again.
                Ok(None) => {
                    misses = misses.saturating_add(1);
                    if idle(&wake, idle_after(misses)).await {
                        misses = 0;
                    }
                }
                Ok(Some(push)) => {
                    // A batch is on its way, so the next turn is worth asking about at once.
                    misses = 0;
                    // The guard goes back when the push's task ends, however it ends, and the
                    // loop is woken at the same moment: a finished push is a free slot.
                    let held = busy.take(push.grant, &wake);
                    let state = state.clone();
                    tokio::spawn(async move {
                        let _held = held;
                        if let Err(error) = send(&state, &push).await {
                            tracing::warn!(
                                %error,
                                grant = %push.grant,
                                "seller webhook answer not recorded"
                            );
                        }
                    });
                }
                // Migration 115 or 182 not applied yet: the queue has no batching state.
                Err(error) if is_missing_schema(&error) => {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
                Err(error) => {
                    tracing::warn!(%error, "seller webhook delivery failed");
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
            }
        }
    });
}

#[cfg(test)]
mod idle_tests {
    use std::time::Duration;

    use super::{idle_after, IDLE_WAIT, IDLE_WAIT_MAX};

    /// The first claim that found nothing waits `IDLE_WAIT`, the ones after it double that, and the
    /// ceiling of 2.5 stops the doubling: 250 ms, 500, a second, two seconds, and two seconds for
    /// every turn after — however long the queue stays empty, and however large the counter the loop
    /// has been incrementing while it did.
    #[test]
    fn the_wait_doubles_up_to_the_ceiling() {
        assert_eq!(
            idle_after(0),
            IDLE_WAIT,
            "a turn that found something is the first wait"
        );
        assert_eq!(
            idle_after(1),
            IDLE_WAIT,
            "the first claim that found nothing"
        );
        assert_eq!(idle_after(2), Duration::from_millis(500), "the second");
        assert_eq!(idle_after(3), Duration::from_millis(1_000), "the third");
        assert_eq!(idle_after(4), IDLE_WAIT_MAX, "the fourth is at the ceiling");
        assert_eq!(idle_after(5), IDLE_WAIT_MAX, "and every turn after it");
        assert_eq!(
            idle_after(u32::MAX),
            IDLE_WAIT_MAX,
            "a counter that has run a month"
        );
    }
}
