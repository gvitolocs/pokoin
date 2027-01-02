//! 3.4's retention, as the delivery worker runs it: which events a `prune` may take, and which a
//! delivery row holds open.
//!
//! The rule is the database's, so these are database cases: `seller_api::prune` is called as the
//! worker loop calls it, with the window and the bound it passes, and what is read back afterwards
//! is the log and the queue.
//!
//! Needs a throwaway Postgres. **Not run in this workspace** (no PostgreSQL was reachable from the
//! run that wrote it); the lead runs it on PostgreSQL 19.
//!
//! ```text
//! docker run -d --rm --name pokoin-event-prune-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55497:5432 --tmpfs /var/lib/postgresql/data postgres:19-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55497/postgres \
//!   cargo test -p pokoin-commerce --test seller_event_prune
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` every case is skipped. Each runs in a database of
//! its own (`flow_event_prune_<case>`), dropped first when an earlier run left one. The
//! databases are left behind to be read after a red run.
//!
//! The schema is `tests/sql/flow_listings.sql`, migrations 096, 115, 171, 178, 179 and 182 — the
//! files as the operator runs them, so a row a listing write queues is queued by the trigger, with
//! the rank the function gives it.

use std::sync::Arc;

use async_trait::async_trait;
use pokoin_commerce::auth::{AuthError, Claims, TokenVerifier};
use pokoin_commerce::config::CommerceConfig;
use pokoin_commerce::seller_api;
use pokoin_commerce::state::DomainState;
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
/// 199, the newest file that names the grants table: what it adds is read of every grant, a
/// hand-made one included, so a schema without it answers no token at all.
const TOOL_SQL: &str = include_str!("../../../../scripts/sql/199_tool_sign_ins.sql");

/// A schema the retention job of the delivery worker runs against.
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

const SELLER: &str = "seller-1";
const HOOK: &str = "https://hooks.example.com/receiving";
const SECRET: &str = "shared-secret-of-the-test";
/// The timestamp the one push of the last case is signed at: a fixed one, because the clock is not
/// what that case is about.
const AT: i64 = 1_700_000_000;
/// How far past the window a case ages a row: twice the retention, so the age of a row is never the
/// thing a red case is about.
fn older_than_window() -> i32 {
    seller_api::EVENT_RETENTION_DAYS * 2
}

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
    /// The live grant every case starts with: `SELLER`'s, with a webhook URL.
    grant: Uuid,
}

/// A throwaway database with the worker's schema in it and one live grant of `SELLER`.
async fn database(case: &str) -> Option<Db> {
    let url = std::env::var("POKOIN_TEST_DATABASE_URL").ok()?;
    std::env::set_var("CARDTRADER_TOKEN_ENCRYPTION_KEY", "11".repeat(32));
    let name = format!("flow_event_prune_{case}");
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
    for sql in SCHEMA {
        apply(&pool, sql).await;
    }
    let grant = grant(&pool, true).await;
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

/// A grant of `SELLER` with a webhook URL, batching as asked.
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

/// A listing of `SELLER`, and the event its birth wrote: the trigger queues a row for every live
/// grant with a URL, so this is one event with one delivery.
async fn listing(pool: &PgPool) -> (Uuid, i64) {
    let (id, revision) = sqlx::query_as::<_, (Uuid, i64)>(
        "insert into public.marketplace_user_listings \
           (card_id, seller_uid, seller_name, price_pkn, quantity_available, card_name, set_name, \
            collector_number) \
         values ('220962', $1, 'alice', 400, 1, 'Espurr', 'Twilight Mask', '017/100') \
         returning id, revision",
    )
    .bind(SELLER)
    .fetch_one(pool)
    .await
    .expect("a listing");
    (id, event_of(pool, id, revision).await)
}

/// The event of a listing's change number, by the key the trigger of 179 gives it.
async fn event_of(pool: &PgPool, listing: Uuid, revision: i64) -> i64 {
    let key = format!("listing:{listing}:{revision}");
    sqlx::query_scalar::<_, i64>(
        "select id from public.seller_api_events where seller_uid = $1 and event_id = $2",
    )
    .bind(SELLER)
    .bind(&key)
    .fetch_one(pool)
    .await
    .unwrap_or_else(|error| panic!("the event of {key}: {error}"))
}

/// The event is still in the log.
async fn kept(pool: &PgPool, event: i64) -> bool {
    sqlx::query_scalar::<_, i64>("select count(*) from public.seller_api_events where id = $1")
        .bind(event)
        .fetch_one(pool)
        .await
        .expect("the log")
        == 1
}

/// Every delivery row of an event, open ones first: `(open, total)`.
async fn rows_of(pool: &PgPool, event: i64) -> (i64, i64) {
    sqlx::query_as::<_, (i64, i64)>(
        "select count(*) filter (where delivered_at is null), count(*) \
         from public.seller_webhook_deliveries where event_pk = $1",
    )
    .bind(event)
    .fetch_one(pool)
    .await
    .expect("the queue")
}

/// Age the event itself past the window.
async fn old_event(pool: &PgPool, event: i64) {
    sqlx::query(
        "update public.seller_api_events set created_at = now() - make_interval(days => $2) \
         where id = $1",
    )
    .bind(event)
    .bind(older_than_window())
    .execute(pool)
    .await
    .expect("aging an event");
}

/// Age every delivery row of the event past the window.
async fn old_rows(pool: &PgPool, event: i64) {
    sqlx::query(
        "update public.seller_webhook_deliveries \
         set created_at = now() - make_interval(days => $2) where event_pk = $1",
    )
    .bind(event)
    .bind(older_than_window())
    .execute(pool)
    .await
    .expect("aging a row");
}

/// Age both: what a month of quiet looks like to a prune.
async fn aged(pool: &PgPool, event: i64) {
    old_event(pool, event).await;
    old_rows(pool, event).await;
}

/// A row that has run out of attempts, and is not due for a while.
async fn exhausted(pool: &PgPool, event: i64) {
    sqlx::query(
        "update public.seller_webhook_deliveries set attempts = $2, \
                available_at = now() + interval '1 day' \
         where event_pk = $1",
    )
    .bind(event)
    .bind(seller_api::MAX_ATTEMPTS)
    .execute(pool)
    .await
    .expect("exhausting a row");
}

/// What the worker's own pass took.
async fn pruned(db: &Db) -> u64 {
    seller_api::prune(&db.pool).await.expect("the prune runs")
}

// --- the cases ---------------------------------------------------------------

/// An event a live grant still owes is never deleted, however old it is: 3.4's retention retires a
/// delivery, it does not retire a promise.
#[tokio::test]
async fn an_event_a_live_grant_still_owes_is_not_pruned() {
    let Some(db) = database("owed").await else {
        return;
    };
    let (_, event) = listing(&db.pool).await;
    aged(&db.pool, event).await;
    assert_eq!(rows_of(&db.pool, event).await, (1, 1), "one open row");

    assert_eq!(pruned(&db).await, 0, "the pass takes nothing");
    assert!(kept(&db.pool, event).await, "and the owed event stands");
    assert_eq!(
        rows_of(&db.pool, event).await,
        (1, 1),
        "with its row, so the grant can still be paid it"
    );
}

/// A closed delivery is terminal, so the event it was for goes on the next pass — and the row goes
/// with it, by 115's `on delete cascade`: the queue cannot outlive the log it points into.
#[tokio::test]
async fn an_event_every_grant_has_received_is_pruned() {
    let Some(db) = database("delivered").await else {
        return;
    };
    let (_, event) = listing(&db.pool).await;
    sqlx::query(
        "update public.seller_webhook_deliveries set delivered_at = now(), delivered_via = 'push' \
         where event_pk = $1",
    )
    .bind(event)
    .execute(&db.pool)
    .await
    .unwrap();
    aged(&db.pool, event).await;
    assert_eq!(rows_of(&db.pool, event).await, (0, 1), "one closed row");

    assert_eq!(pruned(&db).await, 1, "the pass takes the event");
    assert!(!kept(&db.pool, event).await, "gone from the log");
    assert_eq!(
        rows_of(&db.pool, event).await,
        (0, 0),
        "and its row went with it, not left pointing at nothing"
    );
}

/// A row that has run out of attempts is terminal once it is past the window too: nothing will ever
/// push it, and an event nobody can deliver is not a promise to anyone.
#[tokio::test]
async fn an_event_no_push_can_reach_anymore_is_pruned() {
    let Some(db) = database("exhausted").await else {
        return;
    };
    let (_, event) = listing(&db.pool).await;
    exhausted(&db.pool, event).await;
    aged(&db.pool, event).await;
    assert_eq!(
        rows_of(&db.pool, event).await,
        (1, 1),
        "open, and out of attempts"
    );

    assert_eq!(pruned(&db).await, 1, "the pass takes it");
    assert!(!kept(&db.pool, event).await);
    assert_eq!(
        rows_of(&db.pool, event).await,
        (0, 0),
        "and the dead row with it"
    );
}

/// The window is measured on the row as well as on the event: a row that ran out of attempts this
/// morning has not been given up on by the retention yet, and the event stays so that it can be.
#[tokio::test]
async fn a_dead_row_younger_than_the_window_holds_its_event() {
    let Some(db) = database("dead_young").await else {
        return;
    };
    let (_, event) = listing(&db.pool).await;
    exhausted(&db.pool, event).await;
    old_event(&db.pool, event).await;
    assert_eq!(rows_of(&db.pool, event).await, (1, 1));

    assert_eq!(pruned(&db).await, 0, "the row is inside the window");
    assert!(kept(&db.pool, event).await, "so the event waits with it");
}

/// Every grant has to be done with the event, because the log is shared: one grant that received it
/// and one that still owes it is an event that is still owed.
#[tokio::test]
async fn one_grant_that_still_owes_holds_the_event_for_all_of_them() {
    let Some(db) = database("two_grants").await else {
        return;
    };
    let other = grant(&db.pool, false).await;
    let (_, event) = listing(&db.pool).await;
    assert_eq!(rows_of(&db.pool, event).await, (2, 2), "one row each");
    sqlx::query(
        "update public.seller_webhook_deliveries set delivered_at = now(), delivered_via = 'push' \
         where grant_id = $1 and event_pk = $2",
    )
    .bind(db.grant)
    .bind(event)
    .execute(&db.pool)
    .await
    .unwrap();
    aged(&db.pool, event).await;

    assert_eq!(pruned(&db).await, 0, "the second grant has not been paid");
    assert!(kept(&db.pool, event).await);
    assert_eq!(
        rows_of(&db.pool, event).await,
        (1, 2),
        "and the closed row stands beside the open one, not dropped early"
    );

    // The second grant is answered, and the next pass takes both rows with the event.
    sqlx::query(
        "update public.seller_webhook_deliveries set delivered_at = now(), delivered_via = 'read' \
         where grant_id = $1 and event_pk = $2",
    )
    .bind(other)
    .bind(event)
    .execute(&db.pool)
    .await
    .unwrap();
    assert_eq!(pruned(&db).await, 1, "now every grant is done with it");
    assert!(!kept(&db.pool, event).await);
    assert_eq!(rows_of(&db.pool, event).await, (0, 0));
}

/// A revoked grant is never pushed to again, so its open rows are terminal once they are past the
/// window: without that a revoked key's rows would hold its events in the log for ever,
/// and the log is what the prune exists to bound.
#[tokio::test]
async fn the_rows_of_a_revoked_grant_retire_their_events() {
    let Some(db) = database("revoked").await else {
        return;
    };
    let (_, event) = listing(&db.pool).await;
    sqlx::query("update public.seller_api_grants set revoked_at = now() where id = $1")
        .bind(db.grant)
        .execute(&db.pool)
        .await
        .unwrap();
    aged(&db.pool, event).await;
    assert_eq!(
        rows_of(&db.pool, event).await,
        (1, 1),
        "open, and owed to nobody"
    );

    assert_eq!(pruned(&db).await, 1, "the pass retires it");
    assert!(!kept(&db.pool, event).await);
    assert_eq!(rows_of(&db.pool, event).await, (0, 0));
}

/// The same for a grant whose webhook URL was taken away: the pick skips it, so its rows
/// stand where a push will never come.
#[tokio::test]
async fn the_rows_of_a_grant_without_a_url_retire_their_events() {
    let Some(db) = database("no_url").await else {
        return;
    };
    let (_, event) = listing(&db.pool).await;
    sqlx::query("update public.seller_api_grants set webhook_url = '' where id = $1")
        .bind(db.grant)
        .execute(&db.pool)
        .await
        .unwrap();
    aged(&db.pool, event).await;

    assert_eq!(pruned(&db).await, 1, "nothing will ask for it");
    assert!(!kept(&db.pool, event).await);
    assert_eq!(rows_of(&db.pool, event).await, (0, 0));
}

/// And the other half: a URL set back before the pass is a grant that will be pushed to again, so
/// its rows are not terminal and the event they hold is not retired — and the next claim takes the
/// row, old as it is.
#[tokio::test]
async fn a_webhook_url_set_back_before_the_pass_keeps_the_rows_and_pushes_them() {
    let Some(db) = database("url_back").await else {
        return;
    };
    let (card, event) = listing(&db.pool).await;
    sqlx::query("update public.seller_api_grants set webhook_url = '' where id = $1")
        .bind(db.grant)
        .execute(&db.pool)
        .await
        .unwrap();
    old_event(&db.pool, event).await;
    old_rows(&db.pool, event).await;
    sqlx::query("update public.seller_api_grants set webhook_url = $2 where id = $1")
        .bind(db.grant)
        .bind(HOOK)
        .execute(&db.pool)
        .await
        .unwrap();

    assert_eq!(pruned(&db).await, 0, "the grant can be paid again");
    assert!(kept(&db.pool, event).await, "so the event waits for it");

    let busy = seller_api::Busy::default();
    let push = seller_api::claim(&db.state, &busy)
        .await
        .expect("the claim runs")
        .expect("the row of a grant with its url back is due, its age aside");
    assert_eq!(push.events(), 1);
    assert_eq!(push.grant(), db.grant);
    let out = push.outbound(SECRET, AT);
    assert!(
        out.body.contains(&card.to_string()),
        "and it carries the event the queue held, not a new one"
    );
}

/// A pass is bounded (3.4): the hour's work must not outlast a claim's wait, so a log that has
/// grown past one batch is retired over more than one pass, and nothing is left half-taken — an
/// event and its rows go together, or neither does.
#[tokio::test]
async fn one_pass_is_bounded_and_the_next_finishes_the_job() {
    let Some(db) = database("bounded").await else {
        return;
    };
    let stale = seller_api::EVENT_RETENTION_DAYS * 2;
    let queued = seller_api::PRUNE_BATCH + 1_000;
    let sql = format!(
        "with e as (insert into public.seller_api_events \
             (seller_uid, event_id, cause, body, created_at) \
             select $1, 'old:' || i, 'listing.update', '{{\"id\":\"old\"}}', \
                    now() - make_interval(days => {stale}) \
             from generate_series(1, {queued}) as i returning id) \
         insert into public.seller_webhook_deliveries (grant_id, event_pk, delivered_at) \
         select $1, e.id, now() from e"
    );
    let written = sqlx::query(&sql)
        .bind(db.grant)
        .execute(&db.pool)
        .await
        .expect("a log past one pass of the prune");
    let queued = u64::try_from(queued).expect("the test queue fits a u64");
    assert_eq!(written.rows_affected(), queued);

    let bound = seller_api::PRUNE_BATCH;
    let took = |done: u64| i64::try_from(done).unwrap_or(i64::MAX);
    assert_eq!(
        took(pruned(&db).await),
        bound,
        "the first pass stops at the bound"
    );
    assert_eq!(
        remaining(&db.pool).await,
        (queued as i64 - bound, queued as i64 - bound),
        "and what it left is whole: an event and its row, or neither"
    );
    assert_eq!(
        took(pruned(&db).await),
        queued as i64 - bound,
        "the next pass finishes the job"
    );
    assert_eq!(
        remaining(&db.pool).await,
        (0, 0),
        "and the queue went with the log"
    );
}

/// `(events, rows)` left in the database.
async fn remaining(pool: &PgPool) -> (i64, i64) {
    let events = sqlx::query_scalar::<_, i64>("select count(*) from public.seller_api_events")
        .fetch_one(pool)
        .await
        .expect("the log");
    let rows =
        sqlx::query_scalar::<_, i64>("select count(*) from public.seller_webhook_deliveries")
            .fetch_one(pool)
            .await
            .expect("the queue");
    (events, rows)
}

/// 3.4's other bound. A pass is limited in rows (`one_pass_is_bounded_and_the_next_finishes_the_job`)
/// and it has to be limited in *work*: the prune asks one question of the log — which events are older
/// than the window — and it asks it of the table whose purpose is to grow. Twenty thousand events
/// inside the window and ten past it, and the plan of the worker's own statement over them.
///
/// The bodies carry padding, so the case would notice a plan that read the log: nineteen thousand
/// events of a fifth of a kilobyte are some fifteen hundred pages, and a count of what a run touched
/// separates that from what the index walk touches by an order of magnitude.
///
/// The plan is taken inside a transaction that is rolled back, as
/// `crates/commerce/tests/seller_event_delivery.rs` does for a claim: `analyze` runs the statement, and
/// this one deletes. What the case reads afterwards is therefore the log as it made it.
#[tokio::test]
async fn the_hourly_prune_reads_the_old_events_by_their_age() {
    let Some(db) = database("age_index").await else {
        return;
    };
    const TOTAL: i32 = 20_000;
    const OLD: i32 = 10;
    // No delivery row for any of them, which is what a retired event looks like to the prune: the
    // question is where it finds the candidates, not what it decides about them. Rows made here and
    // deleted again would leave their index entries behind, and this is a case about reading.
    log(&db.pool, TOTAL - OLD, "kept", 0).await;
    log(&db.pool, OLD, "gone", older_than_window()).await;
    for table in [
        "public.seller_api_events",
        "public.seller_webhook_deliveries",
    ] {
        sqlx::raw_sql(&format!("analyze {table}"))
            .execute(&db.pool)
            .await
            .expect("the statistics of the log");
    }

    let plan = explained(
        &db,
        "prune_age",
        seller_api::PRUNE_SQL,
        &format!(
            "{}, {}",
            seller_api::EVENT_RETENTION_DAYS,
            seller_api::PRUNE_BATCH
        ),
    )
    .await;
    let report = plan.join("\n");
    assert!(
        report.contains("seller_api_events_created_idx"),
        "the pass finds what it may take by 182's age index:\n{report}"
    );
    assert!(
        !report.contains("Seq Scan on public.seller_api_events e"),
        "and not by reading the whole log the retention exists to bound:\n{report}"
    );
    let read = buffers(&plan);
    eprintln!(
        "the prune of {} events with {} past the window read {read} buffers",
        TOTAL, OLD
    );
    assert!(
        read < 700,
        "the aged part of the log, the rows it takes and the index pages between them, and nothing \
         else: {read} buffers\n{report}"
    );

    // And it takes the aged ones, on the statement whose plan was just looked at.
    assert_eq!(
        pruned(&db).await,
        u64::try_from(OLD).expect("a test count fits a u64"),
        "the events past the window, and nothing else"
    );
    assert_eq!(
        remaining(&db.pool).await,
        (i64::from(TOTAL - OLD), 0),
        "the rest of the log stands, with no delivery of its own"
    );
}

/// `count` events of `SELLER`, keyed by `tag`, aged by `days` and with no delivery row: a log the
/// prune can take whole, of any size. The padding is what makes a read of that size cost something a
/// plan can be caught for.
async fn log(pool: &PgPool, count: i32, tag: &str, days: i32) {
    let sql = format!(
        "insert into public.seller_api_events (seller_uid, event_id, cause, body, created_at) \
         select $1, '{tag}:' || i, 'listing.update', \
                '{{\"id\":\"{tag}:' || i || '\",\"pad\":\"' || repeat('x', 480) || '\"}}', \
                now() - make_interval(days => {days}) \
         from generate_series(1, {count}) as i"
    );
    let written = sqlx::query(&sql)
        .bind(SELLER)
        .execute(pool)
        .await
        .unwrap_or_else(|error| panic!("writing {count} events: {error}"));
    assert_eq!(
        written.rows_affected(),
        u64::try_from(count).expect("a test count fits a u64")
    );
}

/// Prepare `statement` under `name` on one connection, explain it as it runs with its buffers, and
/// roll the whole thing back: the plan of the application's own `PRUNE_SQL`, quoted from `seller_api`
/// and not copied here, over a queue the case has not spent.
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
/// `Planning:` — what planning cost is a different fact from what running cost — and the same rule as
/// `seller_event_delivery.rs`'s helper of the same name, on a statement that writes as it runs.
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
                if let Some(value) = word.strip_prefix(name) {
                    here += value.trim_end_matches(',').parse().unwrap_or(0);
                }
            }
        }
        worst = worst.max(here);
    }
    worst
}
