//! Scan desk multi-batch tabs against a real Postgres: one phone, one live
//! session repointed between tabs without losing the pairing, and no tab's
//! discard reaching another tab's session.
//!
//! Like the other scan test files it drops and recreates `public.scan_*`, so it
//! wants a database of its own:
//!
//! ```text
//! docker run -d --rm --name pokoin-scantabs-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55486:5432 --tmpfs /var/lib/postgresql/data postgres:17-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55486/postgres \
//!   cargo test -p pokoin-external --test scan_multi_tab_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the tests are skipped. One lock keeps the
//! tests of this file from rebuilding the tables under each other.

use pokoin_external::db::DbPools;
use pokoin_external::scan_store;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use time::OffsetDateTime;
use tokio::sync::Mutex;

const SCAN_SCHEMA: &str = include_str!("fixtures/scan_schema.sql");
const SELLER: &str = "seller-1";
const OTHER: &str = "seller-2";
static SCHEMA_LOCK: Mutex<()> = Mutex::const_new(());

/// The scan tables plus the two the session lifecycle also writes — pairings and
/// the start-session rate limit. Neither is in the live dump the other test
/// files rebuild with, and `switch_session_batch` reads the first of them.
const SCAN_EXTRA: &str = "
create table if not exists public.scan_pairings (
  id uuid primary key default gen_random_uuid(),
  pin text not null unique,
  session_id uuid not null references public.scan_sessions(id) on delete cascade,
  qr_secret text not null default '',
  expires_at timestamptz not null,
  created_at timestamptz not null default now()
);
create table if not exists public.scan_rate_limits (
  bucket text not null,
  window_start timestamptz not null,
  hits integer not null default 0,
  primary key (bucket, window_start)
);";

async fn fresh_pool(url: &str) -> sqlx::PgPool {
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(url)
        .await
        .expect("connect");
    sqlx::raw_sql(
        "drop table if exists public.scan_pairings, public.scan_rate_limits,
                public.scan_items, public.scan_sessions, public.scan_batches cascade",
    )
    .execute(&pool)
    .await
    .expect("drop");
    sqlx::raw_sql(SCAN_SCHEMA)
        .execute(&pool)
        .await
        .expect("scan schema");
    sqlx::raw_sql(SCAN_EXTRA)
        .execute(&pool)
        .await
        .expect("scan extras");
    pool
}

/// A session on one tab. `minutes_ago` places `created_at` in the past so the
/// ordering of the live-session pick can be tested; `last_activity_at` stays now,
/// so no session here is ever an idle one.
async fn session_on(
    pool: &sqlx::PgPool,
    batch: &str,
    seller: &str,
    status: &str,
    minutes_ago: i32,
) -> String {
    let id: String = sqlx::query_scalar(
        "insert into public.scan_sessions (seller_uid, batch_id, status, phone_token_hash, last_activity_at, created_at)
         values ($1, $2::uuid, $3, 'hash-' || gen_random_uuid()::text, now(), now() - make_interval(mins => $4::int))
         returning id::text",
    )
    .bind(seller)
    .bind(batch)
    .bind(status)
    .bind(minutes_ago)
    .fetch_one(pool)
    .await
    .expect("session");
    id
}

/// A live pairing, so a switch that keeps the phone can be seen to keep it.
async fn pair(pool: &sqlx::PgPool, session: &str, pin: &str) {
    sqlx::query(
        "insert into public.scan_pairings (pin, session_id, qr_secret, expires_at)
         values ($1, $2::uuid, 'secret', now() + interval '1 hour')",
    )
    .bind(pin)
    .bind(session)
    .execute(pool)
    .await
    .expect("pairing");
}

/// `(status, end_reason, batch_id)` of one session, by id.
async fn session_row(pool: &sqlx::PgPool, session: &str) -> (String, Option<String>, String) {
    sqlx::query_as::<_, (String, Option<String>, String)>(
        "select status, end_reason, batch_id::text from public.scan_sessions where id = $1::uuid",
    )
    .bind(session)
    .fetch_one(pool)
    .await
    .unwrap_or_else(|_| panic!("session {session} is gone"))
}

/// Every session of a seller, ordered by id so a test never depends on the order
/// two inserts happened to land in.
async fn sessions_of(
    pool: &sqlx::PgPool,
    seller: &str,
) -> Vec<(String, String, Option<String>, String)> {
    sqlx::query_as::<_, (String, String, Option<String>, String)>(
        "select id::text, status, end_reason, batch_id::text from public.scan_sessions
         where seller_uid = $1 order by id::text",
    )
    .bind(seller)
    .fetch_all(pool)
    .await
    .expect("sessions")
}

/// The ids of the sessions a seller still has a phone on.
async fn live_ids(pool: &sqlx::PgPool, seller: &str) -> Vec<String> {
    sqlx::query_scalar(
        "select id::text from public.scan_sessions
         where seller_uid = $1 and status <> 'ended' order by id::text",
    )
    .bind(seller)
    .fetch_all(pool)
    .await
    .expect("live")
}

async fn open_tab(db: &DbPools, title: &str) -> String {
    let out = scan_store::create_batch(db, SELLER, title, &json!({}))
        .await
        .expect("create tab");
    out["batch"]["id"].as_str().expect("batch id").to_string()
}

fn skip_without_db() -> Option<String> {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return None;
    };
    Some(url)
}

#[tokio::test]
async fn switching_a_tab_repoints_the_session_and_keeps_the_pairing() {
    let Some(url) = skip_without_db() else { return };
    let _lock = SCHEMA_LOCK.lock().await;
    let pool = fresh_pool(&url).await;
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let first = open_tab(&db, "Tab 1").await;
    let second = open_tab(&db, "Tab 2").await;
    let session = session_on(&pool, &first, SELLER, "connected", 0).await;
    pair(&pool, &session, "4821").await;

    let out = scan_store::switch_session_batch(&db, SELLER, &session, &second)
        .await
        .expect("switch");

    assert_eq!(out["ok"], json!(true));
    assert_eq!(
        out["session"]["batchId"].as_str(),
        Some(second.as_str()),
        "the session view the desk reads carries the tab it switched to"
    );
    assert_eq!(
        out["session"]["status"],
        json!("connected"),
        "the phone stays paired across a tab switch"
    );
    assert_eq!(out["batch"]["id"].as_str(), Some(second.as_str()));
    assert_eq!(
        out["pairing"]["pin"],
        json!("4821"),
        "the pairing is not re-issued"
    );

    // One seller, one live session: the switch moved it, it did not add to it.
    assert_eq!(live_ids(&pool, SELLER).await, vec![session.clone()]);
    let (status, reason, batch) = session_row(&pool, &session).await;
    assert_eq!(status, "connected");
    assert_eq!(reason, None::<String>);
    assert_eq!(batch, second);

    // The new tab's snapshot already answers the live session, and the tab left
    // behind no longer does.
    let snapshot = scan_store::read_batch_snapshot(&db, SELLER, &second)
        .await
        .expect("snapshot");
    assert_eq!(snapshot["session"]["id"].as_str(), Some(session.as_str()));
    let left = scan_store::read_batch_snapshot(&db, SELLER, &first)
        .await
        .expect("snapshot");
    assert!(
        left["session"].is_null(),
        "the tab left behind has no session of its own"
    );
}

#[tokio::test]
async fn starting_another_tab_retargets_the_live_session_instead_of_duplicating_it() {
    let Some(url) = skip_without_db() else { return };
    let _lock = SCHEMA_LOCK.lock().await;
    let pool = fresh_pool(&url).await;
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let first = open_tab(&db, "Tab 1").await;
    let second = open_tab(&db, "Tab 2").await;
    let session = session_on(&pool, &first, SELLER, "waiting", 0).await;
    pair(&pool, &session, "1043").await;

    let out = scan_store::start_session(&db, SELLER, &second)
        .await
        .expect("start");

    assert_eq!(
        out["session"]["id"].as_str(),
        Some(session.as_str()),
        "the same session is resumed"
    );
    assert_eq!(out["session"]["batchId"].as_str(), Some(second.as_str()));
    assert_eq!(
        out["pairing"]["pin"],
        json!("1043"),
        "the seller never pairs again"
    );
    assert_eq!(live_ids(&pool, SELLER).await, vec![session.clone()]);
    assert_eq!(session_row(&pool, &session).await.2, second);
}

#[tokio::test]
async fn a_connected_session_outranks_a_newer_waiting_one() {
    let Some(url) = skip_without_db() else { return };
    let _lock = SCHEMA_LOCK.lock().await;
    let pool = fresh_pool(&url).await;
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let first = open_tab(&db, "Tab 1").await;
    let second = open_tab(&db, "Tab 2").await;
    // The connected session is the older one: picking by `created_at` alone
    // would keep the waiting one and drop the phone's credential.
    let paired = session_on(&pool, &first, SELLER, "connected", 5).await;
    let waiting = session_on(&pool, &second, SELLER, "waiting", 0).await;

    let mut tx = pool.begin().await.expect("begin");
    let now = OffsetDateTime::now_utc();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_millis() as i64;
    let kept = scan_store::live_session_for_seller(&mut tx, SELLER, now_ms, now)
        .await
        .expect("live session");
    tx.commit().await.expect("commit");

    let kept_id = kept.expect("a session survives")["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(
        kept_id, paired,
        "the session holding the phone's credential wins"
    );
    assert_eq!(live_ids(&pool, SELLER).await, vec![paired]);
    let (status, reason, _) = session_row(&pool, &waiting).await;
    assert_eq!(status, "ended");
    assert_eq!(
        reason.as_deref(),
        Some("replaced"),
        "the retired session says why"
    );
}

#[tokio::test]
async fn discarding_one_tab_leaves_the_other_tabs_session_alone() {
    let Some(url) = skip_without_db() else { return };
    let _lock = SCHEMA_LOCK.lock().await;
    let pool = fresh_pool(&url).await;
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let first = open_tab(&db, "Tab 1").await;
    let second = open_tab(&db, "Tab 2").await;
    let on_first = session_on(&pool, &first, SELLER, "waiting", 0).await;
    let on_second = session_on(&pool, &second, SELLER, "connected", 0).await;

    scan_store::discard_batch(&db, SELLER, &first)
        .await
        .expect("discard");

    let (status, reason, _) = session_row(&pool, &on_first).await;
    assert_eq!(status, "ended");
    assert_eq!(reason.as_deref(), Some("discarded"));
    let (status, reason, batch) = session_row(&pool, &on_second).await;
    assert_eq!(status, "connected", "the other tab keeps its phone");
    assert_eq!(reason, None::<String>);
    assert_eq!(batch, second);
    assert_eq!(live_ids(&pool, SELLER).await, vec![on_second.clone()]);

    let tabs = scan_store::list_open_batches(&db, SELLER)
        .await
        .expect("tabs");
    let ids: Vec<&str> = tabs
        .as_array()
        .expect("array")
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect();
    assert_eq!(
        ids,
        vec![second.as_str()],
        "a discarded tab stops being offered"
    );
}

#[tokio::test]
async fn a_tab_switch_refuses_what_it_must_not_touch() {
    let Some(url) = skip_without_db() else { return };
    let _lock = SCHEMA_LOCK.lock().await;
    let pool = fresh_pool(&url).await;
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let first = open_tab(&db, "Tab 1").await;
    let second = open_tab(&db, "Tab 2").await;
    let session = session_on(&pool, &first, SELLER, "connected", 0).await;
    let foreign = session_on(&pool, &second, OTHER, "connected", 0).await;

    // A closed tab is not a destination.
    sqlx::query("update public.scan_batches set status = 'discarded' where id = $1::uuid")
        .bind(&second)
        .execute(&pool)
        .await
        .expect("close");
    let closed = scan_store::switch_session_batch(&db, SELLER, &session, &second)
        .await
        .unwrap_err();
    assert_eq!(
        (closed.status, closed.code.as_deref()),
        (409, Some("batch_closed"))
    );

    // An id that is not this seller's is a 404, and the other seller's session
    // stays where it was.
    let third = open_tab(&db, "Tab 3").await;
    let stranger = scan_store::switch_session_batch(&db, SELLER, &foreign, &third)
        .await
        .unwrap_err();
    assert_eq!(stranger.status, 404);
    assert_eq!(sessions_of(&pool, OTHER).await.len(), 1);
    assert_eq!(session_row(&pool, &foreign).await.2, second);

    // A session that already ended, and an id that is not a uuid.
    sqlx::query("update public.scan_sessions set status = 'ended', end_reason = 'completed' where id = $1::uuid")
        .bind(&session)
        .execute(&pool)
        .await
        .expect("end");
    let ended = scan_store::switch_session_batch(&db, SELLER, &session, &third)
        .await
        .unwrap_err();
    assert_eq!(
        (ended.status, ended.code.as_deref()),
        (409, Some("session_ended"))
    );

    let malformed = scan_store::switch_session_batch(&db, SELLER, &session, "not-a-uuid")
        .await
        .unwrap_err();
    assert_eq!(malformed.status, 400);

    // None of it moved the seller's own session anywhere.
    assert_eq!(session_row(&pool, &session).await.2, first);
    assert_eq!(live_ids(&pool, SELLER).await, Vec::<String>::new());
}

#[tokio::test]
async fn the_tab_strip_counts_the_cards_each_tab_holds() {
    let Some(url) = skip_without_db() else { return };
    let _lock = SCHEMA_LOCK.lock().await;
    let pool = fresh_pool(&url).await;
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let first = open_tab(&db, "Tab 1").await;
    let second = open_tab(&db, "Tab 2").await;
    for seq in 1..=3 {
        sqlx::query(
            "insert into public.scan_items (batch_id, seller_uid, recognition_state, seq, position, quantity)
             values ($1::uuid, $2, 'matched', $3, $3, 2)",
        )
        .bind(&second)
        .bind(SELLER)
        .bind(seq)
        .execute(&pool)
        .await
        .expect("item");
    }

    let tabs = scan_store::list_open_batches(&db, SELLER)
        .await
        .expect("tabs");
    let rows = tabs.as_array().expect("array");
    assert_eq!(rows.len(), 2);
    let by_id = |id: &str| {
        rows.iter()
            .find(|row| row["id"].as_str() == Some(id))
            .expect("tab")
    };
    assert_eq!(
        by_id(&first)["cardCount"],
        json!(0),
        "an empty tab is offered with no badge"
    );
    assert_eq!(by_id(&second)["activeCount"], json!(3));
    assert_eq!(
        by_id(&second)["cardCount"],
        json!(6),
        "the badge counts cards: a row of a stack is more than one"
    );

    let renamed = scan_store::rename_batch(&db, SELLER, &second, "Booster box")
        .await
        .expect("rename");
    assert_eq!(renamed["batch"]["title"], json!("Booster box"));
    let tabs = scan_store::list_open_batches(&db, SELLER)
        .await
        .expect("tabs");
    assert!(
        tabs.as_array()
            .expect("array")
            .iter()
            .any(|row| row["title"].as_str() == Some("Booster box")),
        "a renamed tab keeps its new name in the strip"
    );
}
