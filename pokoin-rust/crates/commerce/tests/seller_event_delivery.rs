//! The batched push of the event sync (step P4): what `claim` takes from the queue, what it puts
//! on the wire, and what recording an answer does to the rows and to the grant.
//!
//! No socket is listened on. A test claims, reads the request the claim built
//! (`seller_api::Push::outbound`), decides what the network answered and hands that to
//! `seller_api::record` — which is the same call the worker makes after its post. So the signature,
//! the body and every queue effect are proved here while the address rule of the shipped library
//! stays exactly as it was: nothing in `seller_api` loosens it for a test.
//!
//! Needs a throwaway Postgres, because the rules are the database's. **Not run in this workspace**
//! (no PostgreSQL was reachable from the run that wrote it); the lead runs it on PostgreSQL 19.
//!
//! ```text
//! docker run -d --rm --name pokoin-event-delivery-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55496:5432 --tmpfs /var/lib/postgresql/data postgres:19-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55496/postgres \
//!   cargo test -p pokoin-commerce --test seller_event_delivery
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` every case is skipped. Each case runs in a database of its
//! own (`flow_event_delivery_<case>`), dropped first when an earlier run left one, so no case sees
//! another's rows and the ones that write twenty thousand of them stay beside themselves. The
//! databases are left behind to be read after a red run.
//!
//! The schema is `tests/sql/flow_listings.sql`, migrations 096, 115, 171, 178, 179 and 182 — the
//! files as the operator runs them. Listing writes go through 179's trigger, so the rank a delivery
//! carries is the one the database's own function chose for that mutation, and the statements the
//! claims run are `seller_api`'s own text, quoted rather than copied where a plan is explained.
//!
//! Four cases are about the migration files rather than the worker: 182 run twice, its revert, the
//! guards that refuse it, and the claim the application made before it. They build their own schema,
//! with or without 182, because what they read is the database the files leave behind.

use std::sync::Arc;

use async_trait::async_trait;
use pokoin_commerce::auth::{AuthError, Claims, TokenVerifier};
use pokoin_commerce::config::CommerceConfig;
use pokoin_commerce::seller_api;
use pokoin_commerce::state::DomainState;
use serde_json::Value;
use sqlx::pool::PoolConnection;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use uuid::Uuid;

const LISTINGS_SQL: &str = include_str!("sql/flow_listings.sql");
const OUTBOX_SQL: &str = include_str!("../../../../scripts/sql/096_marketplace_outbox.sql");
const GRANTS_SQL: &str = include_str!("../../../../scripts/sql/115_seller_api_grants.sql");
const REVISION_SQL: &str = include_str!("../../../../scripts/sql/171_listing_revision.sql");
const POSITION_SQL: &str = include_str!("../../../../scripts/sql/178_seller_event_position.sql");
const TRIGGER_SQL: &str = include_str!("../../../../scripts/sql/179_seller_event_trigger.sql");
const BATCH_SQL: &str = include_str!("../../../../scripts/sql/182_seller_batch_delivery.sql");
const REVERT_SQL: &str =
    include_str!("../../../../scripts/sql-reverts/182_seller_batch_delivery.revert.sql");
/// 199, the newest file that names the grants table: what it adds is read of every grant, a
/// hand-made one included, so a schema without it answers no token at all.
const TOOL_SQL: &str = include_str!("../../../../scripts/sql/199_tool_sign_ins.sql");

/// A schema the batched delivery runs against: the tables, the change numbers, the position, the
/// trigger that writes an event for a listing, the batching state, and the grant columns of 199.
const SCHEMA: [&str; 8] = [
    LISTINGS_SQL,
    OUTBOX_SQL,
    GRANTS_SQL,
    REVISION_SQL,
    POSITION_SQL,
    TRIGGER_SQL,
    BATCH_SQL,
    TOOL_SQL,
];

/// The same schema without 182: the world the batch migration is written onto, and the one its revert
/// puts back.
const BEFORE_182: [&str; 6] = [
    LISTINGS_SQL,
    OUTBOX_SQL,
    GRANTS_SQL,
    REVISION_SQL,
    POSITION_SQL,
    TRIGGER_SQL,
];

/// The claim the application on `main` runs today, copied out of `git show
/// HEAD:pokoin-rust/crates/commerce/src/seller_api.rs` word for word — the one thing that has to
/// survive 182 untouched, so it is copied here rather than quoted from the module.
const OLD_CLAIM_SQL: &str =
    "update public.seller_webhook_deliveries as d set attempts = d.attempts + 1, \
     available_at = now() + interval '30 seconds' * power(4, least(d.attempts, 6)) \
     where d.id = (select id from public.seller_webhook_deliveries where delivered_at is null \
     and available_at <= now() and attempts < 8 order by id for update skip locked limit 1) \
     returning d.id, d.grant_id, d.event_pk, d.attempts";

const SELLER: &str = "seller-1";
const HOOK: &str = "https://hooks.example.com/receiving";
const SECRET: &str = "shared-secret-of-the-test";
/// The timestamp the request is signed at: a fixed one, because the signature is what the case
/// compares and the clock is not what it is about.
const AT: i64 = 1_700_000_000;

struct UidToken;

#[async_trait]
impl TokenVerifier for UidToken {
    async fn verify(&self, token: &str) -> Result<Claims, AuthError> {
        Ok(Claims {
            uid: token.to_string(),
            ..Default::default()
        })
    }
}

struct Db {
    pool: PgPool,
    state: DomainState,
    /// The grant every case below starts with. A case that needs a second one makes it with
    /// `grant`.
    grant: Uuid,
}

/// A throwaway database of this case's name, with `files` applied in order and nothing else in it:
/// the schema of a case that reads the migration files themselves, with no grant and no worker.
async fn flow(case: &str, files: &[&str]) -> Option<PgPool> {
    let url = std::env::var("POKOIN_TEST_DATABASE_URL").ok()?;
    std::env::set_var("CARDTRADER_TOKEN_ENCRYPTION_KEY", "11".repeat(32));
    let name = format!("flow_event_delivery_{case}");
    let server = url
        .rsplit_once('/')
        .expect("the database url names a database")
        .0;
    let admin = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("test server");
    for sql in [
        format!("drop database if exists {name} with (force)"),
        format!("create database {name}"),
    ] {
        sqlx::raw_sql(&sql)
            .execute(&admin)
            .await
            .unwrap_or_else(|error| panic!("{sql}: {error}"));
    }
    drop(admin);

    let pool = PgPoolOptions::new()
        .max_connections(6)
        .connect(&format!("{server}/{name}"))
        .await
        .unwrap_or_else(|error| panic!("connecting to {name}: {error}"));
    for sql in files {
        apply(&pool, sql).await;
    }
    Some(pool)
}

/// A throwaway database with the delivery worker's schema in it, and one live grant of `SELLER`
/// with a webhook URL, batching as asked.
async fn database(case: &str, batch: bool) -> Option<Db> {
    let pool = flow(case, &SCHEMA).await?;
    let grant = grant(&pool, batch).await;
    let state = DomainState::with_pools(
        CommerceConfig::default(),
        pool.clone(),
        pool.clone(),
        None,
        Arc::new(UidToken),
        None,
    );
    Some(Db { pool, state, grant })
}

/// One file of SQL, statements and all, as the operator runs it.
async fn apply(pool: &PgPool, sql: &str) {
    sqlx::raw_sql(sql)
        .execute(pool)
        .await
        .unwrap_or_else(|error| panic!("the sql file runs: {error}"));
}

/// A grant of `SELLER` with a webhook URL, and its batching choice (2.3). The secret is the sealed
/// one, so the row is shaped the way 115's is; the tests sign with `SECRET` themselves.
async fn grant(pool: &PgPool, batch: bool) -> Uuid {
    let sealed = seller_api::seal_secret(SECRET).expect("the test key seals a secret");
    sqlx::query_scalar::<_, Uuid>(
        "insert into public.seller_api_grants \
           (seller_uid, client, scope, token_hash, token_prefix, shared_secret, webhook_url, \
            batch_delivery) \
         values ($1, 'card-rails', 'cardrails:stock', $2, 'pkn_test', $3, $4, $5) returning id",
    )
    .bind(SELLER)
    .bind(Uuid::new_v4().to_string())
    .bind(sealed)
    .bind(HOOK)
    .bind(batch)
    .fetch_one(pool)
    .await
    .unwrap_or_else(|error| panic!("a grant with a webhook: {error}"))
}

/// A grant of `SELLER` with a webhook URL, named only by the columns 115 has: the grant of a schema
/// that has not seen 182, and of one its revert made again. `grant` above cannot be used on either,
/// because it names `batch_delivery`.
async fn plain_grant(pool: &PgPool) -> Uuid {
    let sealed = seller_api::seal_secret(SECRET).expect("the test key seals a secret");
    sqlx::query_scalar::<_, Uuid>(
        "insert into public.seller_api_grants \
           (seller_uid, client, scope, token_hash, token_prefix, shared_secret, webhook_url) \
         values ($1, 'card-rails', 'cardrails:stock', $2, 'pkn_test', $3, $4) returning id",
    )
    .bind(SELLER)
    .bind(Uuid::new_v4().to_string())
    .bind(sealed)
    .bind(HOOK)
    .fetch_one(pool)
    .await
    .unwrap_or_else(|error| panic!("a grant before 182: {error}"))
}

/// A listing of `SELLER`: its id, and the change number it was born with. The trigger of 179
/// writes its event and 182's function ranks it.
async fn listing(pool: &PgPool) -> (Uuid, i64) {
    sqlx::query_as::<_, (Uuid, i64)>(
        "insert into public.marketplace_user_listings \
           (card_id, seller_uid, seller_name, price_pkn, quantity_available, card_name, set_name, \
            collector_number) \
         values ('220962', $1, 'alice', 400, 1, 'Espurr', 'Twilight Mask', '017/100') \
         returning id, revision",
    )
    .bind(SELLER)
    .fetch_one(pool)
    .await
    .unwrap_or_else(|error| panic!("a listing and its number: {error}"))
}

/// One write of a listing, and the change number it left behind.
async fn change(pool: &PgPool, id: Uuid, assignment: &str) -> i64 {
    let sql = format!(
        "update public.marketplace_user_listings set {assignment} where id = $1 returning revision"
    );
    sqlx::query_scalar(&sql)
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap_or_else(|error| panic!("writing {assignment}: {error}"))
}

/// One row of the delivery queue, as the worker sees it.
struct Row {
    id: i64,
    event: i64,
    rank: i16,
    attempts: i32,
    due: bool,
    delivered: bool,
    via: String,
    status: Option<i32>,
    error: Option<String>,
}

/// The queue of one grant, oldest row first: what the row is for, how urgent it is, how many
/// attempts it has, whether it is due, and what the last answer left on it.
type QueueRow = (
    i64,
    i64,
    i16,
    i32,
    bool,
    bool,
    String,
    Option<i32>,
    Option<String>,
);

async fn queue(pool: &PgPool, grant: Uuid) -> Vec<Row> {
    let rows = sqlx::query_as::<_, QueueRow>(
        "select d.id, d.event_pk, d.rank, d.attempts, d.available_at <= now(), \
                d.delivered_at is not null, d.delivered_via, d.last_status, d.last_error \
         from public.seller_webhook_deliveries d where d.grant_id = $1 order by d.id",
    )
    .bind(grant)
    .fetch_all(pool)
    .await
    .expect("the queue of the grant");
    rows.into_iter()
        .map(
            |(id, event, rank, attempts, due, delivered, via, status, error)| Row {
                id,
                event,
                rank,
                attempts,
                due,
                delivered,
                via,
                status,
                error,
            },
        )
        .collect()
}

/// The rows the worker may still take.
fn waiting(rows: &[Row]) -> Vec<&Row> {
    rows.iter().filter(|row| !row.delivered).collect()
}

/// One row of the event log, as it is read back: the id, the key, the cause, the position and the
/// body as stored.
struct Event {
    id: i64,
    key: String,
    cause: String,
    transaction: String,
    body: String,
}

/// The whole log, oldest position first.
///
/// The `order by` names the column and not the output of the select list, as `EVENT_PAGE_SQL` does.
/// `transaction::text` there is an output column *called* `transaction`, a bare name in `order by`
/// resolves to the output column first, and a position read as text orders 9 before 99 before 100 — so
/// unqualified this helper hands back the log in an order that is nobody's, and every case that reads
/// "the last event" out of it is wrong about which one that is.
async fn events(pool: &PgPool) -> Vec<Event> {
    let rows = sqlx::query_as::<_, (i64, String, String, String, String)>(
        "select e.id, e.event_id, e.cause, e.transaction::text, e.body \
         from public.seller_api_events e order by e.transaction, e.id",
    )
    .fetch_all(pool)
    .await
    .expect("the event log");
    rows.into_iter()
        .map(|(id, key, cause, transaction, body)| Event {
            id,
            key,
            cause,
            transaction,
            body,
        })
        .collect()
}

/// The position of an event, as `settledThrough` states it.
fn at(event: &Event) -> (String, i64) {
    (event.transaction.clone(), event.id)
}

/// The same pair as a batch body carries it (2.4).
fn promised(event: &Event) -> Value {
    serde_json::json!([event.transaction, event.id.to_string()])
}

/// The grant's turn and its own failure count.
struct Gate {
    failures: i16,
    /// The wait the last answer left: true when the grant stands down and the pick must skip it.
    standing_down: bool,
}

async fn gate(pool: &PgPool, grant: Uuid) -> Gate {
    let (failures, standing_down) = sqlx::query_as::<_, (i16, bool)>(
        "select webhook_failures, coalesce(webhook_retry_at > now(), false) \
         from public.seller_api_grants where id = $1",
    )
    .bind(grant)
    .fetch_one(pool)
    .await
    .expect("the grant");
    Gate {
        failures,
        standing_down,
    }
}

/// A listing of `SELLER` whose birth event is queued: the shape every case but the big ones starts
/// from.
async fn connected(case: &str, batch: bool) -> Option<(Db, Uuid)> {
    let db = database(case, batch).await?;
    let (id, _) = listing(&db.pool).await;
    Some((db, id))
}

/// Take what is due, as the worker does: one grant, its rows, the request it would post.
async fn claim(db: &Db) -> Option<seller_api::Push> {
    let busy = seller_api::Busy::default();
    seller_api::claim(&db.state, &busy)
        .await
        .expect("the claim runs")
}

/// A claim that has to find something.
async fn pushed(db: &Db) -> seller_api::Push {
    claim(db).await.expect("a push was due")
}

/// The answer of a receiver that said this, and had it written down.
async fn answered(db: &Db, push: &seller_api::Push, status: u16) {
    let answer = seller_api::Answer {
        outcome: Ok(status),
        ms: 42,
    };
    seller_api::record(&db.state, push, &answer)
        .await
        .expect("the answer is recorded");
}

/// The answer of an endpoint that never picked up.
async fn unreachable(db: &Db, push: &seller_api::Push) {
    let answer = seller_api::Answer {
        outcome: Err("send: connection refused".to_string()),
        ms: 5,
    };
    seller_api::record(&db.state, push, &answer)
        .await
        .expect("the failure is recorded");
}

/// What the push posts, signed at `AT`.
fn request(push: &seller_api::Push) -> seller_api::Outbound {
    push.outbound(SECRET, AT)
}

fn header(out: &seller_api::Outbound, name: &str) -> String {
    out.headers
        .iter()
        .find(|(one, _)| *one == name)
        .map(|(_, value)| value.clone())
        .unwrap_or_default()
}

/// The body of a push, read back as JSON: the one event of a plain push, or the batch.
fn said(out: &seller_api::Outbound) -> Value {
    serde_json::from_str(&out.body).expect("what a push posts is json")
}

/// The event `key` of a listing's change number.
fn key(id: Uuid, revision: i64) -> String {
    format!("listing:{id}:{revision}")
}

/// Bring everything of this grant due again, as waiting does: the rows' own backoff and the grant's
/// wait are the only thing between one push and the next. The grant's failure count is left alone —
/// it is what the next wait is measured from, and a case that counts pushes counts it.
async fn rewind(pool: &PgPool, grant: Uuid) {
    sqlx::query(
        "update public.seller_webhook_deliveries set available_at = now() - interval '1 second' \
         where grant_id = $1 and delivered_at is null",
    )
    .bind(grant)
    .execute(pool)
    .await
    .expect("the rows are due again");
    sqlx::query("update public.seller_api_grants set webhook_retry_at = null where id = $1")
        .bind(grant)
        .execute(pool)
        .await
        .expect("the grant is asked again");
}

/// The grant's own wait is what a worker sleeps through between two pushes: take it away, and leave
/// every row the backoff the claim gave it. `rewind` above cannot serve a case that counts on a row
/// being not-due, because it moves the rows too.
async fn waited_out(pool: &PgPool, grant: Uuid) {
    sqlx::query(
        "update public.seller_api_grants set webhook_retry_at = null, webhook_failures = 0 \
         where id = $1",
    )
    .bind(grant)
    .execute(pool)
    .await
    .expect("the grant is asked again");
}

/// The position a grant has settled through, with no batch of its own in flight (2.4): the same
/// number the worker puts in a push, asked of its own statement.
async fn settled(pool: &PgPool, grant: Uuid) -> (String, i64) {
    sqlx::query_as::<_, (String, i64)>(seller_api::SETTLED_SQL)
        .bind(grant)
        .bind(Vec::<i64>::new())
        .bind(SELLER)
        .fetch_one(pool)
        .await
        .expect("the position the grant has settled through")
}

/// Wait until the server's horizon has passed a transaction of this case's own, so that a position
/// read after it is a position and not the `("0", 0)` of a held-back log.
///
/// `pg_snapshot_xmin` is a value of the whole server, not of one database. Every case here runs in
/// its own database, and a case beside this one with a transaction open holds the horizon under that
/// transaction's id for as long as it runs — then `SETTLED_SQL`'s horizon test, and `EVENT_PAGE_SQL`'s,
/// refuse rows that are committed and there, and a case that expects a position is told there is none.
/// So the server is asked to come up past an id taken here, 20 ms at a time. Twenty seconds of that is
/// not a slow test but a transaction nobody releases, and it says so instead of failing empty.
///
/// A case that keeps a transaction open on purpose — the horizon case — must not ask while that
/// transaction is running: its own row is what the horizon holds back. It asks before opening one,
/// which is enough for the rest of it, since the horizon only moves forward and the positions it
/// then expects stand below the id it opened on.
async fn horizon_past(pool: &PgPool) {
    let ours: String = sqlx::query_scalar("select pg_current_xact_id()::text")
        .fetch_one(pool)
        .await
        .unwrap_or_else(|error| panic!("a transaction id of this case: {error}"));
    for _ in 0..1_000 {
        let past: bool =
            sqlx::query_scalar("select $1::xid8 < pg_snapshot_xmin(pg_current_snapshot())")
                .bind(&ours)
                .fetch_one(pool)
                .await
                .unwrap_or_else(|error| panic!("the horizon against {ours}: {error}"));
        if past {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!(
        "the server's horizon stayed at or under {ours} for 20 s: a transaction of this server is \
         still open, so the rows behind it are held back and no position can be read yet"
    );
}

// --- the cases ---------------------------------------------------------------

/// A grant that did not ask for batching is pushed one event at a time, and the request is the
/// stored bytes with the four headers of 1.4 over them — the body never re-serialised, because a
/// receiver verifies its signature over exactly what arrived.
#[tokio::test]
async fn a_plain_push_carries_the_stored_bytes_and_their_signatures() {
    let Some((db, _)) = connected("plain", false).await else {
        return;
    };
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(rows.len(), 1, "one listing, one delivery row");
    assert_eq!((rows[0].rank, rows[0].attempts, rows[0].due), (0, 0, true));

    let push = pushed(&db).await;
    assert_eq!(push.grant(), db.grant);
    assert_eq!(push.events(), 1, "a plain grant carries one event");
    let stored = events(&db.pool).await.remove(0);
    let out = request(&push);
    assert_eq!(
        out.body, stored.body,
        "the event's own bytes, as they stand"
    );
    assert_eq!(header(&out, "content-type"), "application/json");
    assert_eq!(header(&out, "user-agent"), "Pokoin-Webhooks/1");
    assert_eq!(
        header(&out, "signature"),
        seller_api::sign(stored.body.as_bytes(), SECRET),
        "Signature is the hmac of the body"
    );
    assert_eq!(header(&out, "x-pokoin-timestamp"), AT.to_string());
    assert_eq!(
        header(&out, "x-pokoin-signature"),
        seller_api::sign_at(stored.body.as_bytes(), SECRET, AT),
        "X-Pokoin-Signature is the hmac of \"<timestamp>.<body>\""
    );
    assert_eq!(header(&out, "x-pokoin-event"), stored.cause);
    assert_eq!(header(&out, "x-pokoin-delivery"), rows[0].id.to_string());
    assert_eq!(
        header(&out, "signature"),
        seller_api::sign(out.body.as_bytes(), SECRET),
        "the signature and the body of one request agree"
    );
}

/// What an answer does. A `2xx` closes the row as delivered by push and clears the grant; anything
/// else leaves the row open with the attempt count and the backoff the claim gave it, and stands
/// the grant down until its next try (2.3, 2.5).
#[tokio::test]
async fn a_failure_leaves_the_row_open_and_the_grant_stood_down() {
    let Some((db, _)) = connected("answer", false).await else {
        return;
    };
    let push = pushed(&db).await;
    unreachable(&db, &push).await;
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(
        (rows[0].delivered, rows[0].attempts, rows[0].due),
        (false, 1, false),
        "a refused push is an attempt, not a delivery"
    );
    assert_eq!(
        (rows[0].status, rows[0].error.as_deref()),
        (None, Some("send: connection refused")),
        "the reason is written where the reader of the queue looks for it"
    );
    let door = gate(&db.pool, db.grant).await;
    assert_eq!(
        (door.failures, door.standing_down),
        (1, true),
        "the grant waits"
    );
    assert!(
        claim(&db).await.is_none(),
        "a grant stood down is not asked again while it waits"
    );

    // The next attempt, once the waits have passed. A 500 is not an acceptance either; 204 is.
    rewind(&db.pool, db.grant).await;
    let again = pushed(&db).await;
    answered(&db, &again, 500).await;
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(
        (rows[0].delivered, rows[0].attempts, rows[0].status),
        (false, 2, Some(500))
    );
    assert_eq!(gate(&db.pool, db.grant).await.failures, 2);

    rewind(&db.pool, db.grant).await;
    let third = pushed(&db).await;
    answered(&db, &third, 204).await;
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(
        (rows[0].delivered, rows[0].via.as_str(), rows[0].status),
        (true, "push", Some(204)),
        "a 2xx of any number is an acceptance, and it was a push that got it"
    );
    let door = gate(&db.pool, db.grant).await;
    assert_eq!(
        (door.failures, door.standing_down),
        (0, false),
        "an accepted push ends the grant's wait"
    );
    assert!(claim(&db).await.is_none(), "nothing of it is open any more");
}

/// A grant that asked for batching is pushed as 2.3's body: every stored envelope as it stands, in
/// position order, and the position the batch settles through. `x-pokoin-event` and
/// `x-pokoin-delivery` name the first of them, which is all a receiver can route on.
#[tokio::test]
async fn a_batch_carries_every_stored_body_in_position_order() {
    let Some((db, card)) = connected("batch", true).await else {
        return;
    };
    for quantity in [2, 3] {
        change(&db.pool, card, &format!("quantity_available = {quantity}")).await;
    }
    let stored = events(&db.pool).await;
    assert_eq!(
        stored.len(),
        3,
        "the birth of the listing and two stock moves"
    );

    // The batch is asked to promise a position, so the horizon has to be past these events first.
    horizon_past(&db.pool).await;
    let push = pushed(&db).await;
    assert_eq!(
        push.events(),
        3,
        "the whole of the queue, under the batch limit"
    );
    let out = request(&push);
    let said = said(&out);
    assert_eq!(said["batch"], serde_json::json!(true));
    let carried = said["events"].as_array().expect("2.3's events array");
    assert_eq!(carried.len(), 3);
    for (index, event) in stored.iter().enumerate() {
        assert_eq!(
            carried[index],
            serde_json::from_str::<Value>(&event.body).expect("a stored envelope"),
            "the {index}th event of the batch is the {index}th row of the log, unchanged"
        );
        assert!(
            out.body.contains(&event.body),
            "and its bytes are the ones the log holds, not a copy re-written by serde"
        );
    }
    let newest = stored.last().expect("three events");
    assert_eq!(
        said["settledThrough"],
        serde_json::json!([newest.transaction, newest.id.to_string()]),
        "the batch carries every open row of the grant, so it settles through its own last event"
    );
    assert_eq!(
        header(&out, "signature"),
        seller_api::sign(out.body.as_bytes(), SECRET),
        "one signature over the whole batch"
    );
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(
        (
            header(&out, "x-pokoin-event"),
            header(&out, "x-pokoin-delivery")
        ),
        (stored[0].cause.clone(), rows[0].id.to_string()),
        "the first event names the push"
    );
    assert_eq!(
        (rows[0].attempts, rows[0].due),
        (1, false),
        "the claim took its attempt and its wait"
    );

    answered(&db, &push, 200).await;
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(rows.len(), 3);
    for row in &rows {
        assert_eq!(
            (row.delivered, row.via.as_str(), row.status),
            (true, "push", Some(200)),
            "one answer for the batch closes all of it"
        );
    }
    assert_eq!(gate(&db.pool, db.grant).await.failures, 0);
}

/// 2.3 is all-or-nothing: an answer that is not a 2xx settles none of the batch, and the rows keep
/// the attempt count and the backoff the claim gave them — none of them delivered, none of them
/// dropped.
#[tokio::test]
async fn a_refused_batch_leaves_every_row_of_it_open() {
    let Some((db, card)) = connected("batch_500", true).await else {
        return;
    };
    for quantity in [2, 3, 4] {
        change(&db.pool, card, &format!("quantity_available = {quantity}")).await;
    }
    let push = pushed(&db).await;
    assert_eq!(push.events(), 4);
    answered(&db, &push, 502).await;

    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(rows.len(), 4);
    for row in waiting(&rows) {
        assert_eq!(
            (row.delivered, row.attempts, row.status),
            (false, 1, Some(502)),
            "the batch was answered and settled nothing"
        );
    }
    assert_eq!(waiting(&rows).len(), 4, "not one row of it is closed");
    assert!(
        rows.iter().all(|row| !row.due),
        "each of them waits on its own, and none of them is due yet"
    );
    let door = gate(&db.pool, db.grant).await;
    assert_eq!((door.failures, door.standing_down), (1, true));

    // The same batch again, once the waits are past: it is the same four events, none of them lost.
    rewind(&db.pool, db.grant).await;
    let again = pushed(&db).await;
    assert_eq!(again.events(), 4, "a refused batch is retried whole");
    answered(&db, &again, 200).await;
    assert!(waiting(&queue(&db.pool, db.grant).await).is_empty());
}

/// `settledThrough` of 2.4 is the greatest position of the grant with nothing of it awaiting
/// acceptance at or below — so a row that is still owed, even one out of attempts and never to be
/// pushed again, keeps the promise below itself.
#[tokio::test]
async fn settled_through_stands_below_a_row_that_is_still_owed() {
    let Some((db, card)) = connected("settled", true).await else {
        return;
    };
    for quantity in 2..=5 {
        change(&db.pool, card, &format!("quantity_available = {quantity}")).await;
    }
    let stored = events(&db.pool).await;
    assert_eq!(stored.len(), 5);
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(rows.len(), 5);
    let by_event = |event: i64| {
        rows.iter()
            .find(|row| row.event == event)
            .expect("a row per event")
            .id
    };

    // The first two events are already in the reader's hands: a cursor read accepted them (3.3).
    sqlx::query(
        "update public.seller_webhook_deliveries set delivered_at = now(), delivered_via = 'read' \
         where id = any($1)",
    )
    .bind(vec![by_event(stored[0].id), by_event(stored[1].id)])
    .execute(&db.pool)
    .await
    .unwrap();
    // The third ran out of attempts and is owed for good: it is open, and nothing will push it.
    sqlx::query(
        "update public.seller_webhook_deliveries set attempts = 8, \
                available_at = now() + interval '1 day' \
         where id = $1",
    )
    .bind(by_event(stored[2].id))
    .execute(&db.pool)
    .await
    .unwrap();

    horizon_past(&db.pool).await;
    let push = pushed(&db).await;
    assert_eq!(push.events(), 2, "the fourth and the fifth are what is due");
    let settled = said(&request(&push));
    assert_eq!(
        settled["settledThrough"],
        serde_json::json!([stored[1].transaction, stored[1].id.to_string()]),
        "the batch settles through the last accepted row and no further"
    );

    // The row that was owed is what stood there: accept it too and the promise reaches the batch.
    sqlx::query(
        "update public.seller_webhook_deliveries set delivered_at = now(), delivered_via = 'read' \
         where id = $1",
    )
    .bind(by_event(stored[2].id))
    .execute(&db.pool)
    .await
    .unwrap();
    rewind(&db.pool, db.grant).await;
    let again = pushed(&db).await;
    let settled = said(&request(&again));
    let newest = events(&db.pool).await.pop().expect("five events");
    assert_eq!(
        settled["settledThrough"],
        serde_json::json!([newest.transaction, newest.id.to_string()]),
        "with nothing owed below it, the batch settles through its own last event"
    );
}

/// How long the grant still stands down, in seconds: `None` when it is asked again at once.
async fn retry_in(pool: &PgPool, grant: Uuid) -> Option<i64> {
    sqlx::query_scalar::<_, Option<i64>>(
        "select extract(epoch from (webhook_retry_at - now()))::bigint \
         from public.seller_api_grants where id = $1",
    )
    .bind(grant)
    .fetch_one(pool)
    .await
    .expect("the grant")
}

/// The grant's own failure count, as a long-running bad endpoint leaves it.
async fn counted(pool: &PgPool, grant: Uuid, failures: i16) {
    sqlx::query("update public.seller_api_grants set webhook_failures = $2 where id = $1")
        .bind(grant)
        .bind(failures)
        .execute(pool)
        .await
        .unwrap_or_else(|error| panic!("counting {failures} failures: {error}"));
}

/// 2.5's order inside a grant: `rank`, then the row's own wait, then the row. A stock move queued
/// behind a wall of repricing is in the next push — which is the whole reason the queue carries a
/// rank at all.
#[tokio::test]
async fn stock_moves_go_before_a_wall_of_repricing() {
    let Some((db, card)) = connected("rank", false).await else {
        return;
    };
    // The listing's own birth is the first thing owed, and it is ranked with the stock moves.
    let first = pushed(&db).await;
    assert_eq!(
        said(&request(&first))["data"]["mutation"],
        serde_json::json!("LISTING_CREATED")
    );
    answered(&db, &first, 200).await;

    for price in [410, 420, 430, 440] {
        change(&db.pool, card, &format!("price_pkn = {price}")).await;
    }
    let quantity = change(&db.pool, card, "quantity_available = 9").await;
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(
        waiting(&rows)
            .iter()
            .map(|row| row.rank)
            .collect::<Vec<i16>>(),
        vec![1, 1, 1, 1, 0],
        "the four repricings are ranked behind the one stock move, which came last"
    );

    let push = pushed(&db).await;
    assert_eq!(push.events(), 1, "a plain grant takes one row");
    let out = request(&push);
    let body = said(&out);
    assert_eq!(
        body["data"]["mutation"],
        serde_json::json!("LISTING_QUANTITY_CHANGED")
    );
    assert_eq!(
        body["data"]["revision"],
        serde_json::json!(quantity),
        "the newest row of all went first"
    );
    // Paid for. Left owed, `rewind` below would make it due again and it would be pushed a second
    // time, ahead of the wall this loop is about.
    answered(&db, &push, 200).await;

    // Behind it, the repricings in the order they waited.
    let mut causes = Vec::new();
    for _ in 0..4 {
        rewind(&db.pool, db.grant).await;
        let next = pushed(&db).await;
        let body = said(&request(&next));
        causes.push(
            body["data"]["mutation"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
        );
        answered(&db, &next, 200).await;
    }
    assert_eq!(
        causes,
        vec!["LISTING_PRICE_CHANGED"; 4],
        "and then the wall, in its own order"
    );
}

/// 2.3's limit and 2.5's rank together: a wall of repricing too big for one batch, with one stock
/// change written after all of it. The rank is what carries that change into the *first* batch — by
/// position alone it is the last of one hundred and fifty-one rows, and it would wait for a turn that
/// never comes while the wall is pushed.
#[tokio::test]
async fn a_full_batch_still_carries_the_stock_change_written_last() {
    let Some((db, card)) = connected("rank_and_limit", true).await else {
        return;
    };
    // The listing's birth is owed before any of this, and it is ranked with the stock moves. Paid for
    // first, so the batch below is chosen out of the wall and the birth alone.
    let birth = pushed(&db).await;
    assert_eq!(birth.events(), 1, "making a listing queues one row");
    answered(&db, &birth, 200).await;

    for price in 401..551 {
        change(&db.pool, card, &format!("price_pkn = {price}")).await;
    }
    let stock = change(&db.pool, card, "quantity_available = 40").await;
    let owed = key(card, stock);
    assert_eq!(
        waiting(&queue(&db.pool, db.grant).await).len(),
        151,
        "the wall, and the one change of stock that came after it"
    );

    let push = pushed(&db).await;
    assert_eq!(push.events(), 100, "as full a batch as 2.3's limit carries");
    let body = said(&request(&push));
    assert_eq!(body["batch"], serde_json::json!(true), "in the batch shape");
    let ids = body["events"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|event| event["id"].as_str().map(str::to_string))
        .collect::<Vec<String>>();
    assert_eq!(ids.len(), 100, "one id per event of the batch");
    assert!(
        ids.contains(&owed),
        "the stock change is in the first batch, ahead of the fifty price changes it has no room for"
    );
    assert_eq!(
        ids.last(),
        Some(&owed),
        "and it is the last event inside it: a batch is read back in log order (2.3), whatever chose \
         it, so this row is at once the first the claim wanted and the newest the batch sends"
    );
    answered(&db, &push, 200).await;
    assert_eq!(
        waiting(&queue(&db.pool, db.grant).await).len(),
        51,
        "the repricings the batch had no room for are still owed"
    );
}

/// 2.5's turn is the answer, not the clock: a finished push is the moment the next one starts, so a
/// queue of fifty single events is worked through without one wait between them. `claim` and
/// `record` never sleep — what is proved here is that nothing between two answers of one grant has
/// to be waited for.
#[tokio::test]
async fn fifty_events_of_one_grant_need_no_wait_between_them() {
    let Some((db, card)) = connected("fifty", false).await else {
        return;
    };
    let first = pushed(&db).await;
    answered(&db, &first, 200).await;
    for quantity in 2..=50 {
        change(&db.pool, card, &format!("quantity_available = {quantity}")).await;
    }
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(waiting(&rows).len(), 49, "forty-nine events owed");

    let started = std::time::Instant::now();
    for index in 0..49 {
        let push = claim(&db)
            .await
            .unwrap_or_else(|| panic!("push {index} of 49 was due"));
        assert_eq!(push.events(), 1);
        answered(&db, &push, 200).await;
    }
    let took = started.elapsed();
    // A quarter of a second of idle wait between two of them would put this past ten seconds; the
    // worker is asked again by the finished push itself (2.5).
    assert!(
        took < std::time::Duration::from_secs(10),
        "forty-nine claims and answers took {took:?}"
    );
    assert!(
        waiting(&queue(&db.pool, db.grant).await).is_empty(),
        "all forty-nine delivered"
    );
    assert_eq!(queue(&db.pool, db.grant).await.len(), 50);
}

/// Eight attempts and no more, and the eighth is the last one the queue ever hands out: the row
/// stays owed, so a cursor read can still settle it and the prune can still retire it (2.3, 3.4).
#[tokio::test]
async fn eight_attempts_and_no_more() {
    let Some((db, _)) = connected("attempts", false).await else {
        return;
    };
    for expect in 1..=i64::from(seller_api::MAX_ATTEMPTS) {
        rewind(&db.pool, db.grant).await;
        let push = pushed(&db).await;
        answered(&db, &push, 500).await;
        let rows = queue(&db.pool, db.grant).await;
        assert_eq!(
            (rows[0].attempts as i64, rows[0].delivered, rows[0].status),
            (expect, false, Some(500)),
            "attempt {expect} of {}",
            seller_api::MAX_ATTEMPTS
        );
    }
    // The grant's wait is taken away, so what follows is answered by the row alone: a stood-down
    // grant would give the same `None` for a reason this case is not about.
    waited_out(&db.pool, db.grant).await;
    assert!(
        claim(&db).await.is_none(),
        "a row of {} attempts is claimed by nothing: it is out of the pick's and the claim's index",
        seller_api::MAX_ATTEMPTS
    );
    let rows = queue(&db.pool, db.grant).await;
    assert!(
        !rows[0].delivered,
        "and the event is still owed, not delivered"
    );
}

/// The grant's wait is counted on the grant, and it is capped: a thousand pushes must not fail the
/// statement that records its thousand-and-first answer, because a failed record leaves the batch
/// claimed and owed forever (2.3, 2.5).
#[tokio::test]
async fn a_grant_counted_a_thousand_times_still_gets_a_wait() {
    let Some((db, card)) = connected("capped", false).await else {
        return;
    };
    for quantity in 2..=4 {
        change(&db.pool, card, &format!("quantity_available = {quantity}")).await;
    }
    // The first failure is thirty seconds, and the fifth is already at the ceiling.
    for expect in [30_i64, 120, 300, 300, 300] {
        let push = pushed(&db).await;
        unreachable(&db, &push).await;
        let waited = retry_in(&db.pool, db.grant).await.expect("the grant waits");
        assert!(
            (15..=expect + 15).contains(&waited),
            "the wait after that failure is {waited} s, not near {expect} s"
        );
        rewind(&db.pool, db.grant).await;
    }

    // A grant as bad as a long outage: one more failure, and the answer is still written down.
    counted(&db.pool, db.grant, 999).await;
    let push = pushed(&db).await;
    unreachable(&db, &push).await;
    assert_eq!(gate(&db.pool, db.grant).await.failures, 1_000, "one more");
    let waited = retry_in(&db.pool, db.grant).await.expect("the grant waits");
    assert!(
        (285..=305).contains(&waited),
        "a thousand failures waits at the ceiling, not out of range: {waited} s"
    );

    rewind(&db.pool, db.grant).await;
    counted(&db.pool, db.grant, 1_000).await;
    let push = pushed(&db).await;
    unreachable(&db, &push).await;
    assert_eq!(
        gate(&db.pool, db.grant).await.failures,
        1_000,
        "the count stops at what the wait is capped at anyway"
    );
    let waited = retry_in(&db.pool, db.grant).await.expect("the grant waits");
    assert!((285..=305).contains(&waited), "{waited} s");
    assert_eq!(
        waiting(&queue(&db.pool, db.grant).await).len(),
        4,
        "and all of it is still owed"
    );
}

/// A body the log holds that is not JSON (item 8): a batch must not refuse ninety-nine good events
/// because of one row the application could not have written. The row is stood down from the queue
/// with the reason the `events` read of the same row reports, and the batch carries the rest.
#[tokio::test]
async fn an_unreadable_body_is_left_out_of_the_batch_and_stood_down() {
    let Some((db, card)) = connected("unreadable", true).await else {
        return;
    };
    let second = change(&db.pool, card, "quantity_available = 5").await;
    change(&db.pool, card, "quantity_available = 6").await;
    let stored = events(&db.pool).await;
    assert_eq!(stored.len(), 3);
    sqlx::query("update public.seller_api_events set body = 'not json at all' where event_id = $1")
        .bind(key(card, second))
        .execute(&db.pool)
        .await
        .unwrap();

    horizon_past(&db.pool).await;
    let push = pushed(&db).await;
    assert_eq!(push.events(), 2, "the unreadable event is not carried");
    let out = request(&push);
    assert!(
        !out.body.contains("not json"),
        "and not one byte of it is posted"
    );
    let said = said(&out);
    assert_eq!(said["events"].as_array().expect("two events").len(), 2);
    let first = &stored[0];
    assert_eq!(
        said["settledThrough"],
        serde_json::json!([first.transaction, first.id.to_string()]),
        "the owed row stands below the batch, so the promise stops at the row under it"
    );

    let rows = queue(&db.pool, db.grant).await;
    let bad = waiting(&rows)
        .into_iter()
        .find(|row| row.error.as_deref() == Some("body unreadable"))
        .expect("the row that could not be read says so");
    assert_eq!(
        (bad.attempts, bad.delivered, bad.event),
        (seller_api::MAX_ATTEMPTS, false, stored[1].id),
        "out of attempts at once, never delivered, and still the event it was queued for"
    );
    assert!(
        rows.iter().filter(|row| row.delivered).count() == 0,
        "the two good rows are still owed: the push was never made"
    );

    // A row out of attempts is claimed by nothing, so the bad body is not retried forever; the two
    // good ones are, and they go without it.
    answered(&db, &push, 200).await;
    rewind(&db.pool, db.grant).await;
    assert!(
        claim(&db).await.is_none(),
        "only the unreadable row was left, and it is dead"
    );
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(rows.iter().filter(|row| row.delivered).count(), 2);
    assert_eq!(
        bad_count(&rows),
        1,
        "one row of the grant never goes away by push"
    );
}

/// How many rows of the queue are out of attempts and still owed.
fn bad_count(rows: &[Row]) -> usize {
    rows.iter()
        .filter(|row| !row.delivered && row.attempts >= seller_api::MAX_ATTEMPTS)
        .count()
}

/// The same row for a grant that is pushed one event at a time: the claim took it, found nothing to
/// post, and hands the grant back — the next event of the queue is pushed as if nothing had stood in
/// front of it (2.3, and `DEAD_SQL` standing the unreadable row down).
#[tokio::test]
async fn an_unreadable_body_stands_a_single_push_down_to_the_next_event() {
    let Some((db, card)) = connected("unreadable_plain", false).await else {
        return;
    };
    let first = change(&db.pool, card, "quantity_available = 5").await;
    let second = change(&db.pool, card, "quantity_available = 6").await;
    sqlx::query("update public.seller_api_events set body = '{' where event_id = $1")
        .bind(key(card, first))
        .execute(&db.pool)
        .await
        .unwrap();

    // The oldest row is the listing's birth and it is readable, so the first claim is a push.
    let birth = pushed(&db).await;
    assert_eq!(birth.events(), 1, "a plain grant takes one row");
    answered(&db, &birth, 200).await;

    // With it paid, the unreadable row is at the front: the claim takes it, finds nothing to post,
    // and hands the grant back with no push in it.
    assert!(
        claim(&db).await.is_none(),
        "a claim that took only an unreadable row has nothing to post"
    );
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(bad_count(&rows), 1, "the bad row is stood down");
    assert_eq!(
        waiting(&rows)
            .into_iter()
            .map(|row| row.attempts)
            .collect::<Vec<i32>>(),
        vec![seller_api::MAX_ATTEMPTS, 0],
        "and no other row spent an attempt on it: the one that went was paid for, not spent"
    );

    // The next event goes, unreadable or not: the dead row stays in the queue and in nobody's way.
    // Which event it was cannot be read off the text of a body — every stored body is json, so every
    // one of them is full of braces, the broken one included — so `said` parses it and the keys say who
    // this is.
    let push = pushed(&db).await;
    assert_eq!(push.events(), 1);
    let body = said(&request(&push));
    assert_eq!(
        body["id"],
        serde_json::json!(key(card, second)),
        "the event behind the unreadable one, and not the unreadable one repaired"
    );
    assert_eq!(
        body["data"]["revision"],
        serde_json::json!(second),
        "the third change of this listing"
    );
    assert_eq!(
        body["data"]["quantity"],
        serde_json::json!(6),
        "the after-image of that change"
    );
    answered(&db, &push, 200).await;
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(
        (rows[0].delivered, rows[1].delivered, rows[2].delivered),
        (true, false, true),
        "both readable rows closed, the unreadable one owed for good"
    );
}

/// A cursor read that accepts one event while its batch is on its way leaves that row closed as
/// `read`: the push's own answer must not rewrite it, and the rest of the batch is closed as a push
/// (3.3, 5.4).
#[tokio::test]
async fn a_row_a_read_closed_while_the_batch_was_on_its_way_stays_read() {
    let Some((db, card)) = connected("raced", true).await else {
        return;
    };
    for quantity in 2..=4 {
        change(&db.pool, card, &format!("quantity_available = {quantity}")).await;
    }
    let push = pushed(&db).await;
    let stored = events(&db.pool).await;
    let raced = stored[1].id;
    sqlx::query(
        "update public.seller_webhook_deliveries set delivered_at = now(), delivered_via = 'read' \
         where event_pk = $1 and grant_id = $2",
    )
    .bind(raced)
    .bind(db.grant)
    .execute(&db.pool)
    .await
    .unwrap();

    answered(&db, &push, 200).await;
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(rows.len(), 4);
    let raced_row = rows
        .iter()
        .find(|row| row.event == raced)
        .expect("four rows");
    assert_eq!(
        (
            raced_row.delivered,
            raced_row.via.as_str(),
            raced_row.status
        ),
        (true, "read", None),
        "the read's answer stands: it was a read that settled that one"
    );
    for row in rows.iter().filter(|row| row.event != raced) {
        assert_eq!(
            (row.delivered, row.via.as_str(), row.status),
            (true, "push", Some(200)),
            "the rest of the batch is closed as pushed"
        );
    }
}

/// 2.5's turns: an endpoint that will not answer holds only its own grant. The other grant's stock
/// moves go on being pushed while it waits.
#[tokio::test]
async fn a_dead_endpoint_holds_its_own_grant_and_no_other() {
    let Some(db) = database("turns", false).await else {
        return;
    };
    let other = grant(&db.pool, false).await;
    // Both grants of one seller: the fan-out queues the listing for each of them.
    let (card, _) = listing(&db.pool).await;
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        queue(&db.pool, other).await.len(),
        1,
        "one row per live grant"
    );

    // Neither grant has been claimed, so `PICK_SQL` breaks the tie on its second key, the uuid: which
    // of the two it comes to first is the database's doing and not this case's. Take the one it picked
    // as the dead endpoint and the other as the healthy one.
    let push = pushed(&db).await;
    let (dead, healthy) = if push.grant() == db.grant {
        (db.grant, other)
    } else {
        (other, db.grant)
    };
    unreachable(&db, &push).await;
    assert!(
        gate(&db.pool, dead).await.standing_down,
        "a grant whose endpoint cannot be reached waits"
    );

    let next = pushed(&db).await;
    assert_eq!(
        next.grant(),
        healthy,
        "the other grant is asked, the dead one waits"
    );
    answered(&db, &next, 200).await;
    assert!(queue(&db.pool, healthy).await[0].delivered);
    assert!(
        !queue(&db.pool, dead).await[0].delivered,
        "and the dead grant's row is owed to it, not lost"
    );
    change(&db.pool, card, "quantity_available = 4").await;
    let after = pushed(&db).await;
    assert_eq!(
        after.grant(),
        healthy,
        "the stood-down grant is skipped again, new row and all"
    );
    answered(&db, &after, 200).await;
}

/// A grant whose webhook URL is taken away, and one that is revoked, are both out of the pick: the
/// queue keeps the rows, because a URL set back means those rows are owed again (5.4, 3.4).
#[tokio::test]
async fn a_grant_without_a_url_is_not_asked_and_a_url_set_back_is() {
    let Some((db, card)) = connected("nohook", false).await else {
        return;
    };
    change(&db.pool, card, "quantity_available = 5").await;
    assert_eq!(waiting(&queue(&db.pool, db.grant).await).len(), 2);

    sqlx::query("update public.seller_api_grants set webhook_url = '' where id = $1")
        .bind(db.grant)
        .execute(&db.pool)
        .await
        .unwrap();
    assert!(
        claim(&db).await.is_none(),
        "a grant with no URL has nothing to be pushed to"
    );
    assert_eq!(
        waiting(&queue(&db.pool, db.grant).await).len(),
        2,
        "and its rows are neither delivered nor spent: they wait for the URL"
    );
    // And a change made while there is no URL to write to queues nothing at all: 182's fan-out joins
    // on `webhook_url <> ''`. This is the ground a grant given its webhook after a long history of its
    // seller's events stands on, and the settled-through case measures its walk against that ground.
    change(&db.pool, card, "quantity_available = 6").await;
    assert_eq!(
        queue(&db.pool, db.grant).await.len(),
        2,
        "the event of a grant with no URL never entered its queue"
    );

    // Set before the retention ever came round, and the same rows go (3.4's rule about them).
    sqlx::query("update public.seller_api_grants set webhook_url = $2 where id = $1")
        .bind(db.grant)
        .bind(HOOK)
        .execute(&db.pool)
        .await
        .unwrap();
    let push = pushed(&db).await;
    assert_eq!(push.events(), 1, "the oldest of them, first");
    answered(&db, &push, 200).await;
    rewind(&db.pool, db.grant).await;
    let next = pushed(&db).await;
    answered(&db, &next, 200).await;
    assert!(
        waiting(&queue(&db.pool, db.grant).await).is_empty(),
        "both of them went"
    );

    // A revoked grant is skipped the same way, and no answer of it can be recorded by accident.
    sqlx::query("update public.seller_api_grants set revoked_at = now() where id = $1")
        .bind(db.grant)
        .execute(&db.pool)
        .await
        .unwrap();
    change(&db.pool, card, "quantity_available = 9").await;
    assert!(
        claim(&db).await.is_none(),
        "a revoked grant is never claimed, and its new event queues no row for it"
    );
    assert_eq!(
        queue(&db.pool, db.grant).await.len(),
        2,
        "182's fan-out skips a revoked grant, so the second event has no row here at all"
    );
}

/// Prepare `statement` under `name` on one connection and explain it as it runs, with its buffers:
/// what a claim is proved to walk is the application's own statement, quoted from `seller_api` and
/// not copied here.
///
/// `analyze` runs the statement, and the statements explained here are updates: explained as it stands,
/// the claim spends an attempt and backs off the very row the case wants next, so a case would be
/// asserting against a queue its own plan check had already spent. The plan is therefore taken inside a
/// transaction that is rolled back — what is returned is the text of the plan, and the queue is left as
/// the case made it. A `prepare` made inside a transaction is dropped with it, which is also why no
/// statement name is left standing on a pooled connection.
async fn explained(db: &Db, name: &str, statement: &str, arguments: &str) -> Vec<String> {
    let mut conn = db.pool.acquire().await.expect("a connection to plan on");
    sqlx::raw_sql("begin")
        .execute(&mut *conn)
        .await
        .expect("a transaction to plan inside");
    let prepare = format!("prepare {name} as {statement}");
    sqlx::raw_sql(&prepare)
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|error| panic!("the statement prepares: {error}"));
    let plan = sqlx::query_scalar::<_, String>(&format!(
        "explain (analyze, buffers, costs off) execute {name}({arguments})"
    ))
    .fetch_all(&mut *conn)
    .await
    .expect("the plan of the statement");
    sqlx::raw_sql("rollback")
        .execute(&mut *conn)
        .await
        .expect("the plan writes nothing");
    plan
}

/// What a plan read from the disk and the buffer pool: the greatest `Buffers:` line of the execution,
/// which is the top one because every node's count includes its children's. The count stops at
/// `Planning:` — what the planning of a statement cost is a different fact from what running it cost,
/// and on a prepared statement planned on this connection the planning block alone can read more blocks
/// than the execution does.
fn buffers(plan: &[String]) -> i64 {
    let mut worst = 0_i64;
    for line in plan {
        let line = line.trim();
        if line.starts_with("Planning:") {
            break;
        }
        if !line.starts_with("Buffers:") {
            continue;
        }
        let mut here = 0_i64;
        for word in line.split_whitespace() {
            for name in ["hit=", "read=", "dirtied=", "written="] {
                if let Some(count) = word.strip_prefix(name) {
                    here += count.parse().unwrap_or(0);
                }
            }
        }
        worst = worst.max(here);
    }
    worst
}

/// The queue of a number of events of one grant, none of them due. One statement each, because the
/// case is about the standing of a queue and not about how it was filled.
///
/// `tag` keys the events, so two calls of one case stand beside each other instead of on top of each
/// other, and the rows are made for the ids this call just wrote rather than for anything the table
/// already held. `dead` says what became of them: `Some(true)` out of attempts, `Some(false)` backed
/// off three days, `None` no row at all — the history of a seller whose grant was given its webhook
/// afterwards.
async fn wall(db: &Db, events: i64, tag: &str, dead: Option<bool>) {
    let sql = format!(
        "insert into public.seller_api_events (seller_uid, event_id, cause, body) \
         select $1, '{tag}:' || i, 'listing.update', '{{\"id\":\"wall\"}}' \
         from generate_series(1, {events}) as i returning id"
    );
    let written = sqlx::query_scalar::<_, i64>(&sql)
        .bind(SELLER)
        .fetch_all(&db.pool)
        .await
        .unwrap_or_else(|error| panic!("{events} events of {tag}: {error}"));
    assert_eq!(written.len(), events as usize, "one insert statement");
    let Some(dead) = dead else {
        return;
    };
    let sql = format!(
        "insert into public.seller_webhook_deliveries (grant_id, event_pk, attempts, available_at) \
         select $1, e.id, case when {dead} then 8 else 1 end, \
                case when {dead} then now() else now() + interval '3 days' end \
         from public.seller_api_events e where e.id = any($2)"
    );
    let queued = sqlx::query(&sql)
        .bind(db.grant)
        .bind(&written)
        .execute(&db.pool)
        .await
        .expect("a wall of rows");
    assert_eq!(queued.rows_affected(), events as u64);
}

/// 5.4's index is partial on `delivered_at is null and attempts < 8`, and the pick and the
/// claim say the same two things, so a queue of dead and backed-off rows is answered by a probe of
/// a few buffers rather than by a walk of it. Twenty thousand rows of one grant, and nothing due.
#[tokio::test]
async fn a_queue_of_dead_and_backed_off_rows_is_answered_by_a_probe() {
    let Some(db) = database("index_wall", true).await else {
        return;
    };
    wall(&db, 10_000, "dead", Some(true)).await;
    wall(&db, 10_000, "back", Some(false)).await;
    for table in [
        "public.seller_api_grants",
        "public.seller_webhook_deliveries",
    ] {
        sqlx::raw_sql(&format!("analyze {table}"))
            .execute(&db.pool)
            .await
            .expect("the statistics of the queue");
    }

    let pick = explained(&db, "flow_pick", seller_api::PICK_SQL, "'{}'::uuid[]").await;
    let report = pick.join("\n");
    assert!(
        report.contains("seller_webhook_deliveries_pending_grant_idx"),
        "the pick's exists() is answered by the claim's own index:\n{report}"
    );
    let read = buffers(&pick);
    eprintln!("the pick of 10,000 dead and 10,000 backed-off rows read {read} buffers");
    assert!(
        read < 40,
        "a probe of the queue, not a walk of it, whatever the pick does to the few grants it \
         orders: {read} buffers\n{report}"
    );
    assert!(
        claim(&db).await.is_none(),
        "the worker finds nothing due in twenty thousand rows"
    );

    // One due row among them, and the claim walks to it in order: `rank`, then the
    // wait, then the id.
    wall_one(&db, 1).await;
    let claim_plan = explained(
        &db,
        "flow_claim",
        seller_api::CLAIM_SQL,
        &format!("'{}', {}", db.grant, seller_api::BATCH_LIMIT),
    )
    .await;
    let plan = claim_plan.join("\n");
    assert!(
        plan.contains("seller_webhook_deliveries_pending_grant_idx") && !plan.contains("Sort"),
        "the claim reads the pending index in the order it holds:\n{plan}"
    );
    let read = buffers(&claim_plan);
    eprintln!("the claim of one due row among twenty thousand read {read} buffers");
    assert!(
        read < 100,
        "the walk stops at the due part of the index: {read} buffers"
    );

    let push = pushed(&db).await;
    assert_eq!(push.events(), 1, "the wall is not carried, the due row is");
    // The whole of what that one due row goes out as. The grant batches, so the event is inside 2.3's
    // envelope, and `settledThrough` is the empty position: the oldest row this grant has is one of the
    // wall's, it is open, and it is not in the batch — a grant whose earliest row is owed promises
    // nothing, however much of the log stands under it.
    let body = said(&request(&push));
    assert_eq!(
        body,
        serde_json::json!({
            "events": [{"id": "late"}],
            "settledThrough": ["0", "0"],
            "batch": true
        }),
        "one event, no settled position, and the batch shape"
    );
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(rows.len(), 20_001);
}

/// One event of its own, due now, queued at `rank`.
async fn wall_one(db: &Db, rank: i16) {
    let id: i64 = sqlx::query_scalar(
        "insert into public.seller_api_events (seller_uid, event_id, cause, body) \
         values ($1, 'late:1', 'listing.update', '{\"id\":\"late\"}') returning id",
    )
    .bind(SELLER)
    .fetch_one(&db.pool)
    .await
    .expect("a due event");
    sqlx::query(
        "insert into public.seller_webhook_deliveries (grant_id, event_pk, rank) \
         values ($1, $2, $3)",
    )
    .bind(db.grant)
    .bind(id)
    .bind(rank)
    .execute(&db.pool)
    .await
    .expect("a due row");
}

/// 2.4's floor: a grant given a webhook after a long history of its seller's events must not read
/// that history for every batch. `SETTLED_SQL` stops its backward walk at the position of the
/// grant's first delivery, and this is the case that shows both halves of that: the answer it gives
/// when the grant's first batch was lost, and the work it does to give it.
#[tokio::test]
async fn a_lost_first_batch_never_walks_the_history_of_the_seller() {
    let Some(db) = database("settled_history", true).await else {
        return;
    };
    // Twenty thousand events of the seller that this grant was never given a row for: they stand
    // below everything it has, and they are finished. Written with no delivery row at all, which is
    // what a grant given its webhook after a long history stands on — and what the walk is measured
    // against. Rows made here and deleted again would leave their index entries behind, and the
    // number this case reads is the work of walking them.
    wall(&db, 20_000, "hist", None).await;
    assert_eq!(
        queue(&db.pool, db.grant).await.len(),
        0,
        "nothing queued for the grant"
    );

    // Two events of the grant, and its first batch is lost: the row it claimed was never answered,
    // so it is still owed and it is the oldest thing the grant has.
    let (card, _) = listing(&db.pool).await;
    change(&db.pool, card, "quantity_available = 4").await;
    let owed = events(&db.pool).await;
    assert_eq!(
        owed.len(),
        20_002,
        "the history, and the two rows of this grant"
    );
    let mine = queue(&db.pool, db.grant).await;
    assert_eq!(mine.len(), 2, "and one row each for the grant");
    let batch = mine.iter().map(|row| row.id).collect::<Vec<i64>>();
    sqlx::query(
        "update public.seller_webhook_deliveries set attempts = 8, \
                available_at = now() + interval '1 day' \
         where id = $1",
    )
    .bind(batch[0])
    .execute(&db.pool)
    .await
    .unwrap();

    let plan = explained(
        &db,
        "flow_settled",
        seller_api::SETTLED_SQL,
        &format!("'{}', '{{{}}}', '{}'", db.grant, batch[1], SELLER),
    )
    .await;
    let report = plan.join("\n");
    let read = buffers(&plan);
    eprintln!("settledThrough over 20,000 older events read {read} buffers");
    assert!(
        read < 600,
        "the walk stops at the grant's first row, so it cannot read the history: {read}\n{report}"
    );

    // And the answer the worker puts in the batch: nothing is settled while the oldest row of the
    // grant is owed, whatever stands below it in the log.
    let push = pushed(&db).await;
    assert_eq!(
        push.events(),
        1,
        "the second event, the first being past its attempts"
    );
    let body = said(&request(&push));
    assert_eq!(
        body["settledThrough"],
        serde_json::json!(["0", "0"]),
        "a grant whose earliest row is owed promises no position at all"
    );
}

/// Two workers claiming at the same instant never get the same row. The rows a claim has taken stay
/// behind `skip locked` until its statement commits, so the second worker is handed the row the first
/// one did not ask for (2.5). The shipped claim commits before it pushes, so the only way to stand in
/// the middle of one is to run its statement by hand inside a transaction held open — which is exactly
/// what another host's claim looks like at the instant it is made.
#[tokio::test]
async fn two_claimers_at_the_same_instant_never_get_the_same_row() {
    let Some((db, card)) = connected("racers", true).await else {
        return;
    };
    for quantity in [2, 3] {
        change(&db.pool, card, &format!("quantity_available = {quantity}")).await;
    }
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(rows.len(), 3, "three events of one grant, all of them due");

    // The first worker takes two of them and has not committed.
    let mut other = another_connection(&db.pool).await;
    let taken = sqlx::query_as::<_, (i64, i32)>(seller_api::CLAIM_SQL)
        .bind(db.grant)
        .bind(2_i64)
        .fetch_all(&mut *other)
        .await
        .expect("the first claim runs");
    let held = taken.iter().map(|(id, _)| *id).collect::<Vec<i64>>();
    assert_eq!(
        held,
        vec![rows[0].id, rows[1].id],
        "the two rows it asked for"
    );

    // The second worker, over the same queue, at the same instant.
    let push = pushed(&db).await;
    assert_eq!(push.events(), 1, "what the first one did not take");
    let claimed: i64 = header(&request(&push), "x-pokoin-delivery")
        .parse()
        .expect("the delivery header is the row's number");
    assert!(
        !held.contains(&claimed),
        "and never the same row twice: {claimed} of {held:?}"
    );
    answered(&db, &push, 200).await;
    let rows = queue(&db.pool, db.grant).await;
    for row in &rows {
        let paid = row.id == claimed;
        assert_eq!(
            (row.delivered, row.attempts),
            (paid, if paid { 1 } else { 0 }),
            "the two rows still locked by the first claim are neither spent nor sent"
        );
    }

    sqlx::raw_sql("commit")
        .execute(&mut *other)
        .await
        .expect("the first claim commits");
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(
        rows.iter().map(|row| row.attempts).collect::<Vec<i32>>(),
        vec![1, 1, 1],
        "each of the three was claimed once, by one of the two"
    );
}

/// The grant half of 2.5, which the row half above cannot show: a worker that has picked a grant
/// holds the pick until its statement commits, so the worker asking at the same instant is given
/// nothing at all — not the same rows, not a smaller batch, not one event. The rows are due and the
/// grant is not offered.
#[tokio::test]
async fn a_grant_one_worker_has_picked_is_not_offered_to_another() {
    let Some((db, card)) = connected("picker", true).await else {
        return;
    };
    for quantity in [2, 3] {
        change(&db.pool, card, &format!("quantity_available = {quantity}")).await;
    }
    assert_eq!(
        waiting(&queue(&db.pool, db.grant).await).len(),
        3,
        "three rows, all of them due"
    );

    let mut other = another_connection(&db.pool).await;
    let picked = sqlx::query_scalar::<_, Uuid>(seller_api::PICK_SQL)
        .bind(Vec::<Uuid>::new())
        .fetch_optional(&mut *other)
        .await
        .expect("the pick runs");
    assert_eq!(picked, Some(db.grant), "the only grant with rows due");
    assert!(
        claim(&db).await.is_none(),
        "while that pick is open the grant is not offered again, though its rows are due"
    );

    sqlx::raw_sql("commit")
        .execute(&mut *other)
        .await
        .expect("the pick commits");
    let push = pushed(&db).await;
    assert_eq!(
        push.events(),
        3,
        "and as the pick is over, all three of them"
    );
    answered(&db, &push, 200).await;
    assert!(
        waiting(&queue(&db.pool, db.grant).await).is_empty(),
        "and one batch paid the queue out"
    );
}

/// The fan-out of 182 is per live grant and not per seller: two grants of one shop are each handed
/// the whole of its log, each is pushed its own copy, and each is settled through it on its own
/// (2.3, 3.3). A tool that added a second key must not find itself paid out of the first one's
/// queue.
#[tokio::test]
async fn two_grants_of_one_seller_are_each_paid_the_whole_log() {
    let Some(db) = database("fanout", true).await else {
        return;
    };
    let second = grant(&db.pool, true).await;
    let (card, _) = listing(&db.pool).await;
    for quantity in [2, 3] {
        change(&db.pool, card, &format!("quantity_available = {quantity}")).await;
    }
    let log = events(&db.pool).await;
    assert_eq!(log.len(), 3, "the birth of the listing and two moves");
    let mine = queue(&db.pool, db.grant).await;
    let theirs = queue(&db.pool, second).await;
    let owed = |rows: &[Row]| {
        let mut ids = rows.iter().map(|row| row.event).collect::<Vec<i64>>();
        ids.sort_unstable();
        ids
    };
    let whole = {
        let mut ids = log.iter().map(|event| event.id).collect::<Vec<i64>>();
        ids.sort_unstable();
        ids
    };
    assert_eq!(
        owed(&mine),
        whole,
        "one row per event of the seller, for the first grant"
    );
    assert_eq!(
        owed(&theirs),
        whole,
        "and the same for the second, its own rows"
    );

    // Both of them are worked to the end, each in its own turn.
    let mut paid = Vec::new();
    for _ in 0..6 {
        rewind(&db.pool, db.grant).await;
        rewind(&db.pool, second).await;
        let Some(push) = claim(&db).await else {
            break;
        };
        answered(&db, &push, 200).await;
        paid.push(push.grant());
    }
    assert!(
        paid.contains(&db.grant) && paid.contains(&second),
        "each was pushed to"
    );
    horizon_past(&db.pool).await;
    for grant in [db.grant, second] {
        let rows = queue(&db.pool, grant).await;
        assert!(waiting(&rows).is_empty(), "every row of {grant} is closed");
        assert!(
            rows.iter().all(|row| row.via == "push"),
            "and every one of them by a push of its own"
        );
        assert_eq!(
            settled(&db.pool, grant).await,
            at(log.last().expect("three events")),
            "each grant stands at the end of the log, not behind the other's queue"
        );
    }

    // A grant that has been paid is owed again the moment its seller moves.
    change(&db.pool, card, "quantity_available = 9").await;
    assert_eq!(
        waiting(&queue(&db.pool, second).await).len(),
        1,
        "a new row for the second"
    );
    assert_eq!(
        waiting(&queue(&db.pool, db.grant).await).len(),
        1,
        "and for the first"
    );
}

/// 2.4's other half: a batch never promises a position at or above a transaction that may still be
/// running. `SETTLED_SQL` walks only events below `pg_snapshot_xmin(pg_current_snapshot())`, and this
/// is the case where that is the only thing standing in its way — the delivery rows of an in-flight
/// transaction are invisible to the walk, so no owed row holds the promise back, and the answer
/// would be too high were the horizon not consulted. The same position is then promised the moment
/// the transaction is finished and its row paid: the horizon holds a promise back, it does not
/// withdraw one.
/// A connection of the pool, holding a transaction that has done nothing yet: the stand a statement of
/// another worker has on the database while it has not committed.
async fn another_connection(pool: &PgPool) -> PoolConnection<sqlx::Postgres> {
    let mut other = pool
        .acquire()
        .await
        .expect("a connection for the second worker");
    sqlx::raw_sql("begin")
        .execute(&mut *other)
        .await
        .expect("the transaction of the second worker");
    other
}

/// A connection holding a transaction that has written an event of `SELLER` and a delivery row owed
/// for it, and has not committed. The event is in the table and in no reader's log, and its xid is
/// below every xid that commits after it.
async fn an_open_transaction(pool: &PgPool, grant: Uuid) -> PoolConnection<sqlx::Postgres> {
    let mut open = another_connection(pool).await;
    sqlx::query(
        "insert into public.seller_api_events (seller_uid, event_id, cause, body) \
         values ($1, 'open:1', 'listing.update', '{\"id\":\"open\"}')",
    )
    .bind(SELLER)
    .execute(&mut *open)
    .await
    .expect("an event of the open transaction");
    let owed = sqlx::query_scalar::<_, i64>(
        "select id from public.seller_api_events where event_id = 'open:1'",
    )
    .fetch_one(&mut *open)
    .await
    .expect("the event of the open transaction");
    sqlx::query(
        "insert into public.seller_webhook_deliveries (grant_id, event_pk) values ($1, $2)",
    )
    .bind(grant)
    .bind(owed)
    .execute(&mut *open)
    .await
    .expect("and a delivery owed for it");
    open
}

#[tokio::test]
async fn settled_through_never_passes_a_transaction_still_running() {
    let Some((db, card)) = connected("horizon", true).await else {
        return;
    };
    change(&db.pool, card, "quantity_available = 2").await;
    let log = events(&db.pool).await;
    assert_eq!(log.len(), 2, "the birth of the listing and one move");
    // Asked once, before the transaction this case opens: the horizon moves forward only, and that
    // transaction's id stands above every position expected below, so asking again while it runs
    // would wait for it and prove nothing.
    horizon_past(&db.pool).await;
    let paid = seller_api::accept_read(&db.pool, db.grant, &log[1].transaction, log[1].id, false)
        .await
        .expect("a read is an acceptance of what it showed");
    assert_eq!(paid, 2, "both rows of the grant");
    assert_eq!(
        settled(&db.pool, db.grant).await,
        at(&log[1]),
        "nothing owed, so the end of the log"
    );

    // A transaction that is writing an event of this seller, and has not finished.
    let mut open = an_open_transaction(&db.pool, db.grant).await;

    // A change that commits behind it, and is paid by a read: nothing visible owes anything.
    change(&db.pool, card, "quantity_available = 3").await;
    let log = events(&db.pool).await;
    assert_eq!(
        log.len(),
        3,
        "the event of a transaction still running is not in a reader's log"
    );
    let paid = seller_api::accept_read(&db.pool, db.grant, &log[2].transaction, log[2].id, false)
        .await
        .expect("the read of the new event");
    assert_eq!(
        paid, 1,
        "and it is accepted, the rows below it already closed"
    );
    assert_eq!(
        settled(&db.pool, db.grant).await,
        at(&log[1]),
        "the accepted event of a running transaction is not promised: the promise stops one below it"
    );

    // The transaction finishes. Its event is now visible, and it sorts *below* the one already
    // promised: xid order, not insert order, is the order of the log.
    sqlx::raw_sql("commit")
        .execute(&mut *open)
        .await
        .expect("the transaction ends");
    let log = events(&db.pool).await;
    assert_eq!(log.len(), 4, "and the log has the row");
    assert_eq!(
        log[2].key, "open:1",
        "under the event that was accepted while it ran"
    );
    assert_eq!(
        settled(&db.pool, db.grant).await,
        at(&log[1]),
        "the answer did not move: what the horizon hid is now a row that is owed"
    );

    // Pay that row, as a read of the log does, and the promise reaches the end again. The open
    // transaction is over, so the horizon can be asked past the number it handed out.
    horizon_past(&db.pool).await;
    let paid = seller_api::accept_read(&db.pool, db.grant, &log[3].transaction, log[3].id, false)
        .await
        .expect("a read reaches a row that landed below the cursor it holds");
    assert_eq!(paid, 1, "the row of the finished transaction");
    assert_eq!(
        settled(&db.pool, db.grant).await,
        at(&log[3]),
        "and nothing stands in the way"
    );
}

/// The grant of `db` pushed the same event until the batch ran out of attempts: what 2.3's eight
/// failures leave behind is a row that is owed and asked for by nothing.
async fn eight_refusals(db: &Db) {
    for _ in 1..=seller_api::MAX_ATTEMPTS {
        rewind(&db.pool, db.grant).await;
        let push = pushed(db).await;
        answered(db, &push, 500).await;
    }
}

/// One more event of the seller, claimed and refused, and left owed behind a wait no push will cross:
/// a day, because the answer of a refusal leaves thirty seconds and a row is owed in this case because
/// it was refused, not because the host in front of it is slow. The batch it went out in comes back, to
/// be read on the wire.
async fn refused_and_left_owed(db: &Db, card: Uuid, quantity: i32) -> seller_api::Push {
    change(&db.pool, card, &format!("quantity_available = {quantity}")).await;
    rewind(&db.pool, db.grant).await;
    let push = pushed(db).await;
    assert_eq!(push.events(), 1, "the dead row is claimed by nothing");
    answered(db, &push, 500).await;
    sqlx::query(
        "update public.seller_webhook_deliveries set available_at = now() + interval '1 day' \
         where grant_id = $1 and delivered_at is null and attempts = 1",
    )
    .bind(db.grant)
    .execute(&db.pool)
    .await
    .expect("the refused row waits");
    push
}

/// 2.3's eight attempts end a row's *pushes*, not its debt: the row stays owed until a cursor read
/// pays it, and while it is owed no batch of the grant promises a position — not the batch the row
/// itself was pushed in, and not a later one whose own event was accepted.
#[tokio::test]
async fn eight_refusals_leave_a_row_owed_and_the_promise_at_nothing() {
    let Some((db, card)) = connected("refused", true).await else {
        return;
    };
    eight_refusals(&db).await;
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(
        (rows[0].attempts, rows[0].delivered),
        (seller_api::MAX_ATTEMPTS, false),
        "out of attempts, and owed"
    );
    assert_eq!(
        settled(&db.pool, db.grant).await,
        ("0".to_string(), 0),
        "a row owed at the front of the log promises no position at all"
    );

    let second = refused_and_left_owed(&db, card, 2).await;
    assert_eq!(
        said(&request(&second))["settledThrough"],
        serde_json::json!(["0", "0"]),
        "the batch of the second event promises nothing, the dead row standing below it"
    );

    // The third event is accepted by a 200, and the promise is still nothing.
    change(&db.pool, card, "quantity_available = 3").await;
    waited_out(&db.pool, db.grant).await;
    let third = pushed(&db).await;
    assert_eq!(
        third.events(),
        1,
        "the second event waits out its own backoff"
    );
    answered(&db, &third, 200).await;
    assert_eq!(
        settled(&db.pool, db.grant).await,
        ("0".to_string(), 0),
        "two rows accepted, and neither of them promised"
    );
}

/// The other half, and the whole reason a dead row is never written as delivered (3.3, 3.4): an
/// `events` read reaches a row that has run out of attempts and closes it as a read, and the promise
/// of the grant walks through the position it stood on.
#[tokio::test]
async fn a_read_after_eight_failures_lifts_the_promise_the_row_held() {
    let Some((db, card)) = connected("read_debt", true).await else {
        return;
    };
    eight_refusals(&db).await;
    refused_and_left_owed(&db, card, 2).await;

    // The third event goes, and promises nothing while the dead row stands.
    change(&db.pool, card, "quantity_available = 3").await;
    waited_out(&db.pool, db.grant).await;
    let third = pushed(&db).await;
    answered(&db, &third, 200).await;
    assert_eq!(
        settled(&db.pool, db.grant).await,
        ("0".to_string(), 0),
        "two rows accepted, and neither of them promised"
    );

    // The read reaches the dead row: a row out of attempts is a row a reader can still pay. Asked
    // once here, and both positions this case then expects stand below it.
    horizon_past(&db.pool).await;
    let log = events(&db.pool).await;
    let paid = seller_api::accept_read(&db.pool, db.grant, &log[0].transaction, log[0].id, false)
        .await
        .expect("the read is an acceptance");
    assert_eq!(paid, 1, "one row, the one that had run out of attempts");
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(
        (rows[0].delivered, rows[0].via.as_str(), rows[0].attempts),
        (true, "read", seller_api::MAX_ATTEMPTS),
        "closed as a read, with the attempts the failures spent still on it"
    );
    assert_eq!(
        settled(&db.pool, db.grant).await,
        at(&log[0]),
        "the promise stands on the row it could not pass"
    );

    // The next batch says the same on the wire, below its own last event.
    change(&db.pool, card, "quantity_available = 4").await;
    let next = pushed(&db).await;
    assert_eq!(
        next.events(),
        1,
        "the fourth event alone, the second still waiting"
    );
    assert_eq!(
        said(&request(&next))["settledThrough"],
        promised(&log[0]),
        "the batch of the fourth event promises the position of the row a read paid"
    );
    answered(&db, &next, 200).await;

    // The refused row goes last, and the promise reaches the end of the log.
    rewind(&db.pool, db.grant).await;
    let rest = pushed(&db).await;
    assert_eq!(
        rest.events(),
        1,
        "the second event, out of its wait at last"
    );
    answered(&db, &rest, 200).await;
    horizon_past(&db.pool).await;
    let log = events(&db.pool).await;
    assert_eq!(
        log.len(),
        4,
        "four events, and nothing owed below any of them"
    );
    assert_eq!(
        settled(&db.pool, db.grant).await,
        at(log.last().expect("four events")),
        "and with nothing owed the promise is at the end of the log"
    );
    assert!(waiting(&queue(&db.pool, db.grant).await).is_empty());
}

/// One order event, as the order path writes it: `log_event` is that path, and it is the writer of
/// every delivery whose rank no trigger had a hand in.
async fn order_event(pool: &PgPool, event: &str, cause: &str, order: &str) -> u64 {
    seller_api::log_event(
        pool,
        SELLER,
        event,
        cause,
        "Order",
        order,
        serde_json::json!({"id": order, "state": cause}),
        AT * 1000,
    )
    .await
    .expect("an order event is logged")
}

/// Every row of the queue agrees with what a read showed: the events it was handed are closed as
/// `read`, the ones it was not are open, and no row was written as anything else on the way.
async fn closed_for(db: &Db, shown: &[Event]) {
    let ids = shown.iter().map(|event| event.id).collect::<Vec<i64>>();
    for row in &queue(&db.pool, db.grant).await {
        let seen = ids.contains(&row.event);
        assert_eq!(
            (row.delivered, row.via.as_str()),
            (seen, if seen { "read" } else { "push" }),
            "row {} of the queue",
            row.id
        );
    }
}

/// The `sales` view of 3.2 and 3.3, which is one list of causes used in both directions: a read of it
/// shows the order events of a seller and accepts exactly the rows it showed, so a listing row it was
/// never handed stays owed and keeps holding `settledThrough` back. `order.create` twice for one order
/// is one event, which is 1.3's key doing its work on the path that has no trigger.
#[tokio::test]
async fn a_sales_read_shows_and_accepts_the_order_events_only() {
    let Some((db, card)) = connected("sales", true).await else {
        return;
    };
    change(&db.pool, card, "quantity_available = 4").await;
    assert_eq!(
        order_event(&db.pool, "order.create:o-1", "order.create", "o-1").await,
        1
    );
    assert_eq!(
        order_event(&db.pool, "order.destroy:o-1", "order.destroy", "o-1").await,
        1
    );
    let log = events(&db.pool).await;
    assert_eq!(log.len(), 4, "two listing events and two order ones");
    assert_eq!(
        log.iter()
            .skip(2)
            .map(|event| event.key.as_str())
            .collect::<Vec<&str>>(),
        vec!["order.create:o-1", "order.destroy:o-1"],
        "keyed as 1.3 says, so the same order twice is one event"
    );
    let retry = order_event(&db.pool, "order.create:o-1", "order.create", "o-1").await;
    assert_eq!(retry, 0, "and a retry of it queues nothing new");
    assert_eq!(
        queue(&db.pool, db.grant).await.len(),
        4,
        "one row per event, order events included"
    );

    // Both reads test the event against the horizon, so it is asked out of the way first: an empty
    // page here would be a held-back log and not a wrong view.
    horizon_past(&db.pool).await;
    let (page, more) = seller_api::event_page(&db.pool, SELLER, "0", 0, true, 10)
        .await
        .expect("the sales view of the log");
    assert!(!more, "one page of it");
    assert_eq!(
        page.iter()
            .map(|row| row.cause.as_str())
            .collect::<Vec<&str>>(),
        vec!["order.create", "order.destroy"],
        "the listing events are not in what the reader is shown"
    );
    let (whole, _) = seller_api::event_page(&db.pool, SELLER, "0", 0, false, 10)
        .await
        .expect("the listings view of the log");
    assert_eq!(whole.len(), 4, "and the other view is the whole of it");

    // The read's acceptance, at the end of the log: the rows it showed, and nothing else.
    let paid = seller_api::accept_read(&db.pool, db.grant, &log[3].transaction, log[3].id, true)
        .await
        .expect("a completed sales read accepts");
    assert_eq!(
        paid, 2,
        "the two order rows, the listing rows left standing"
    );
    closed_for(&db, &log[2..]).await;
    assert_eq!(
        settled(&db.pool, db.grant).await,
        ("0".to_string(), 0),
        "a grant that owes listing rows below everything else promises no position to anybody"
    );

    // The same cursor read taken as `listings`, and the promise moves to the end of the log.
    let paid = seller_api::accept_read(&db.pool, db.grant, &log[3].transaction, log[3].id, false)
        .await
        .expect("a listings read accepts the rest");
    assert_eq!(paid, 2, "the two rows the sales view never showed");
    assert_eq!(
        settled(&db.pool, db.grant).await,
        at(&log[3]),
        "and nothing is owed"
    );
}

/// The build that is running while 182 is applied claims with a statement that names none of its
/// columns and orders the queue over the whole table on 115's index. 182's header promises that build
/// keeps working, and this is that promise on the schema 182 leaves: the old statement still prepares,
/// takes a row of its own and spends an attempt on it, and the batched claim of the new build finds
/// the queue exactly where the old one left it, rank and all.
#[tokio::test]
async fn the_claim_of_the_running_application_still_works_on_182() {
    let Some((db, card)) = connected("old_claim", false).await else {
        return;
    };
    change(&db.pool, card, "price_pkn = 420").await;
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows.iter().map(|row| row.rank).collect::<Vec<i16>>(),
        vec![0, 1],
        "the trigger ranked the two, and the old claim never reads that column"
    );
    let kept = sqlx::query_scalar::<_, i64>(
        "select count(*) from pg_indexes where schemaname = 'public' \
         and indexname = 'seller_webhook_deliveries_pending_idx'",
    )
    .fetch_one(&db.pool)
    .await
    .expect("the index of 115");
    assert_eq!(
        kept, 1,
        "182 leaves the index the old claim walks untouched"
    );

    let taken = sqlx::query_as::<_, (i64, Uuid, i64, i32)>(OLD_CLAIM_SQL)
        .fetch_optional(&db.pool)
        .await
        .expect("the claim of the build on main runs on 182's schema");
    let (id, owner, event, attempts) = taken.expect("and finds the row that is due");
    assert_eq!(
        (id, owner, event, attempts),
        (rows[0].id, db.grant, rows[0].event, 1),
        "the oldest row by id, which is the row it has always taken, with its first attempt spent"
    );
    let owed = queue(&db.pool, db.grant).await;
    assert!(!owed[0].delivered, "claimed is not delivered");
    assert!(
        !owed[0].due,
        "and it waits out the backoff the old statement set"
    );

    // The new build, over the same queue: one row left, and it is the repricing.
    let push = pushed(&db).await;
    assert_eq!(push.events(), 1);
    assert_eq!(
        header(&request(&push), "x-pokoin-delivery"),
        rows[1].id.to_string()
    );
    assert_eq!(
        said(&request(&push))["data"]["mutation"],
        serde_json::json!("LISTING_PRICE_CHANGED"),
        "the row the old claim left, ranked behind the one it took"
    );
    answered(&db, &push, 200).await;
    let rows = queue(&db.pool, db.grant).await;
    assert_eq!(
        (rows[0].attempts, rows[0].delivered, rows[1].delivered),
        (1, false, true),
        "and neither claim spent anything on the other's row"
    );
}

/// The pieces of the schema 182 installs, counted: `(columns, indexes, checks)`. Any of them doubled,
/// lost, or left behind by a revert is visible in one row.
async fn standing(pool: &PgPool) -> (i64, i64, i64) {
    sqlx::query_as::<_, (i64, i64, i64)>(
        "select (select count(*) from pg_attribute a \
                   join pg_class c on c.oid = a.attrelid \
                  where c.relname in ('seller_api_grants', 'seller_webhook_deliveries') \
                    and a.attname in ('batch_delivery', 'webhook_claimed_at', 'webhook_retry_at', \
                                      'webhook_failures', 'rank', 'delivered_via') \
                    and not a.attisdropped), \
               (select count(*) from pg_indexes where schemaname = 'public' \
                  and indexname in ('seller_webhook_deliveries_pending_grant_idx', \
                                    'seller_webhook_deliveries_grant_open_idx')), \
               (select count(*) from pg_constraint \
                  where conname = 'seller_webhook_deliveries_delivered_via_check' \
                    and convalidated)",
    )
    .fetch_one(pool)
    .await
    .expect("the state 182 leaves")
}

/// How many deliveries a grant's queue holds. `queue` above reads the columns of 182, which its
/// revert takes away, so the cases that work on the files count rows instead.
async fn queued_for(pool: &PgPool, grant: Uuid) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "select count(*) from public.seller_webhook_deliveries where grant_id = $1",
    )
    .bind(grant)
    .fetch_one(pool)
    .await
    .expect("the queue")
}

/// The text the database holds of the listing trigger's function: what a file's `create or replace`
/// writes there, and what its revert has to write back.
async fn function_body(pool: &PgPool) -> String {
    sqlx::query_scalar::<_, String>(
        "select p.prosrc from pg_proc p join pg_namespace n on n.oid = p.pronamespace \
         where n.nspname = 'public' and p.proname = 'marketplace_listing_event_log'",
    )
    .fetch_one(pool)
    .await
    .expect("the function of 179")
}

/// Run a file where it has to refuse, and give back what the database said. On a connection of its
/// own, with the transaction its guard leaves aborted rolled back before that connection goes back:
/// a pool handed a connection stuck in error fails the next statement for the wrong reason.
async fn refused(pool: &PgPool, sql: &str) -> String {
    let mut holder = pool
        .acquire()
        .await
        .expect("a connection for an attempt that must fail");
    let said = match sqlx::raw_sql(sql).execute(&mut *holder).await {
        Ok(_) => panic!("the file ran where it should have refused"),
        Err(error) => error.to_string(),
    };
    let _ = sqlx::raw_sql("rollback").execute(&mut *holder).await;
    said
}

/// 182 is safe to run twice, as its header says: the second pass adds no column, builds no index,
/// re-validates no check, writes no row, and installs the function it installed the first time. A
/// run that is not a no-op is an operator held on a lock for nothing.
#[tokio::test]
async fn the_batch_migration_applied_twice_changes_nothing() {
    let Some(pool) = flow("twice", &BEFORE_182).await else {
        return;
    };
    apply(&pool, BATCH_SQL).await;
    let grant = grant(&pool, true).await;
    let (card, _) = listing(&pool).await;
    change(&pool, card, "price_pkn = 500").await;
    let once = queue(&pool, grant).await;
    assert_eq!(
        once.iter().map(|row| row.rank).collect::<Vec<i16>>(),
        vec![0, 1],
        "the ranks the function of 182 chose for the two writes"
    );
    let text = function_body(&pool).await;
    assert_eq!(
        standing(&pool).await,
        (6, 2, 1),
        "six columns, two indexes, one validated check"
    );

    apply(&pool, BATCH_SQL).await;

    assert_eq!(
        standing(&pool).await,
        (6, 2, 1),
        "and the same standing after the second pass"
    );
    assert_eq!(
        function_body(&pool).await,
        text,
        "the function text replaced by itself"
    );
    let twice = queue(&pool, grant).await;
    assert_eq!(
        twice.len(),
        once.len(),
        "and no row of the queue written again"
    );

    // A write after the second pass is ranked as one after the first was.
    change(&pool, card, "quantity_available = 7").await;
    let rows = queue(&pool, grant).await;
    assert_eq!(rows.len(), 3, "one event, one row");
    assert_eq!(
        rows.last().expect("three rows").rank,
        0,
        "a stock move goes before the wall"
    );
}

/// 182 replaces 179's function with a copy of that file's text plus one value, and the revert promises
/// the other half of the switch: afterwards the database holds 179's text again byte for byte, the
/// columns, indexes and check are gone with it, and a listing write is still an event and still a
/// delivery — the trigger runs whatever function the last file installed.
#[tokio::test]
async fn the_revert_of_the_batch_migration_puts_the_trigger_function_back() {
    let Some(pool) = flow("revert", &BEFORE_182).await else {
        return;
    };
    let grant = plain_grant(&pool).await;
    let (card, _) = listing(&pool).await;
    assert_eq!(
        queued_for(&pool, grant).await,
        1,
        "179's fan-out queues the birth of a listing"
    );
    let text = function_body(&pool).await;
    assert!(
        !text.contains("ev_rank"),
        "the function of 179 stores no rank"
    );

    apply(&pool, BATCH_SQL).await;
    let ranked = function_body(&pool).await;
    assert_ne!(ranked, text, "182 replaced the function");
    assert!(
        ranked.contains("ev_rank"),
        "with one value added to 179's own words"
    );
    change(&pool, card, "price_pkn = 500").await;
    assert_eq!(
        standing(&pool).await,
        (6, 2, 1),
        "the whole of the batching state"
    );
    assert_eq!(
        queue(&pool, grant).await.last().expect("two rows").rank,
        1,
        "and the rank the queue holds for a reprice"
    );

    apply(&pool, REVERT_SQL).await;
    assert_eq!(
        function_body(&pool).await,
        text,
        "179's text stands again, byte for byte"
    );
    assert_eq!(
        standing(&pool).await,
        (0, 0, 0),
        "columns, indexes and check gone with it"
    );

    // The restored function is the one the trigger runs: a write is still an event, keyed as 1.3
    // says, and still a delivery of the grant that asked for one.
    let second = change(&pool, card, "quantity_available = 6").await;
    assert_eq!(
        queued_for(&pool, grant).await,
        3,
        "one row per event, rank or none"
    );
    let held = sqlx::query_scalar::<_, i64>(
        "select count(*) from public.seller_api_events where event_id = $1",
    )
    .bind(key(card, second))
    .fetch_one(&pool)
    .await
    .expect("the log");
    assert_eq!(held, 1, "and the key of 1.3, written by 179's own text");
}

/// 182 refuses a schema it was not written for, and says which file to run (5.4's order of the
/// switch). Each refusal is read back rather than taken on trust, because an operator who runs the
/// files out of order has to be told what is missing instead of being left with a column that does
/// not exist and a push that fails on it.
#[tokio::test]
async fn the_batch_migration_names_the_file_it_needs() {
    // No grants, no log, no queue.
    let Some(pool) = flow("guards", &[LISTINGS_SQL, OUTBOX_SQL]).await else {
        return;
    };
    let said = refused(&pool, BATCH_SQL).await;
    assert!(
        said.contains("115_seller_api_grants.sql"),
        "the tables first: {said}"
    );
    assert_eq!(
        standing(&pool).await,
        (0, 0, 0),
        "and the refusal wrote nothing"
    );

    // The tables are here; an event has no position to be measured by yet.
    apply(&pool, GRANTS_SQL).await;
    apply(&pool, REVISION_SQL).await;
    let said = refused(&pool, BATCH_SQL).await;
    assert!(
        said.contains("178_seller_event_position.sql"),
        "the position next: {said}"
    );

    // The position is here; 179's function is not, and there is no text to copy.
    apply(&pool, POSITION_SQL).await;
    let said = refused(&pool, BATCH_SQL).await;
    assert!(
        said.contains("179_seller_event_trigger.sql"),
        "the function it extends: {said}"
    );

    // Named and present, the file runs. Its guard against a replica is the one thing here that no
    // database in reach can stand in for, so it is read off the file that states it.
    apply(&pool, TRIGGER_SQL).await;
    apply(&pool, BATCH_SQL).await;
    assert_eq!(
        standing(&pool).await,
        (6, 2, 1),
        "the whole of it, in the order it wants"
    );
    assert!(
        BATCH_SQL.contains("pg_is_in_recovery()"),
        "writer only, and the file checks it"
    );
}
