//! Member presence on a real Postgres: the one write per minute, the read that
//! covers a whole conversation list in one statement, the account switch, and the
//! two ways an answer becomes nothing (`presence: null`, not a failed request).
//!
//! ```text
//! docker run -d --rm --name pokoin-presence-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55492:5432 --tmpfs /var/lib/postgresql/data postgres:17-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55492/postgres \
//!   cargo test -p pokoin-accounts --test member_presence_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the tests are skipped. They drop and
//! recreate their table, one test at a time, in a throwaway database. Members are
//! named after the test that uses them: the read cache is per process, so sharing
//! a name across tests would answer one test from another's read.

use std::sync::OnceLock;

use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;

use pokoin_accounts::domain::presence::{self, Seen};
use pokoin_accounts::presence_store;
use pokoin_accounts::sql::MarketplaceDb;

/// Midnight at the start of 2026, on the minute: every instant below is an
/// offset from it, so the answers are exact whatever the wall clock says.
const BASE: i64 = 1_767_225_600_000;
const MINUTE: i64 = 60_000;
const MIGRATION: &str = include_str!("../../../../scripts/sql/177_member_presence.sql");

/// One test at a time: each one recreates the table.
fn serial() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

struct Env {
    pool: PgPool,
    db: MarketplaceDb,
}

/// A database with (`true`) or without (`false`) the presence table, or none at
/// all when no test database is configured.
async fn setup(migrated: bool) -> Option<Env> {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return None;
    };
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .expect("test database");
    sqlx::raw_sql("drop table if exists public.member_presence cascade;")
        .execute(&pool)
        .await
        .expect("drop");
    if migrated {
        sqlx::raw_sql(MIGRATION)
            .execute(&pool)
            .await
            .expect("migration");
    }
    Some(Env {
        db: MarketplaceDb::from_pool(pool.clone()),
        pool,
    })
}

impl Env {
    /// Records `uid` as seen, and answers whether the row moved.
    async fn write(&self, uid: &str, now_ms: i64) -> bool {
        presence_store::write_seen(&self.db, uid, now_ms)
            .await
            .expect("presence write")
    }

    /// The instant the table holds for `uid`, in milliseconds.
    async fn stored(&self, uid: &str) -> i64 {
        sqlx::query_scalar(
            "select floor(extract(epoch from last_seen_at) * 1000)::bigint \
             from public.member_presence where uid = $1",
        )
        .bind(uid)
        .fetch_one(&self.pool)
        .await
        .expect("stored instant")
    }

    /// What one list call would be told: `viewer` read along with `uids`, exactly
    /// as [`presence_store::for_members`] asks for it.
    async fn seen(
        &self,
        viewer: &str,
        uids: &[&str],
        now_ms: i64,
    ) -> std::collections::HashMap<String, Option<Seen>> {
        let mut owned: Vec<String> = uids.iter().map(|uid| uid.to_string()).collect();
        owned.push(viewer.to_string());
        presence_store::rows(&self.db, viewer, &owned, now_ms).await
    }
}

/// The first "seen now" writes, the next one inside the minute does not, a later
/// one does, and an older instant never moves a newer one back.
#[tokio::test]
async fn one_write_per_member_per_minute() {
    let _serial = serial().lock().await;
    let Some(env) = setup(true).await else { return };
    assert!(env.write("flow-writer", BASE).await, "a first write lands");
    assert!(
        !env.write("flow-writer", BASE + MINUTE / 2).await,
        "a second one inside the minute is skipped"
    );
    assert_eq!(env.stored("flow-writer").await, BASE);
    assert!(
        env.write("flow-writer", BASE + MINUTE + 1_000).await,
        "a minute on, it lands"
    );
    assert_eq!(env.stored("flow-writer").await, BASE + MINUTE + 1_000);
    assert!(
        !env.write("flow-writer", BASE).await,
        "an older instant never wins"
    );
    assert_eq!(env.stored("flow-writer").await, BASE + MINUTE + 1_000);
    // Applying the migration again is harmless, and keeps what it holds.
    sqlx::raw_sql(MIGRATION)
        .execute(&env.pool)
        .await
        .expect("the migration runs twice");
    assert_eq!(env.stored("flow-writer").await, BASE + MINUTE + 1_000);
}

/// One read covers a list of members: each row comes back, a member nobody has
/// seen is simply not there, and the answer is the server's own.
#[tokio::test]
async fn one_read_answers_a_whole_list() {
    let _serial = serial().lock().await;
    let Some(env) = setup(true).await else { return };
    for (index, uid) in ["flow-list-a", "flow-list-b", "flow-list-c"]
        .iter()
        .enumerate()
    {
        env.write(uid, BASE + index as i64 * 10_000).await;
    }
    // A member seen long enough ago to count as away, not online.
    env.write("flow-list-away", BASE - 40 * MINUTE).await;
    let now = BASE + 40_000;
    let answers = env
        .seen(
            "flow-list-a",
            &[
                "flow-list-a",
                "flow-list-b",
                "flow-list-c",
                "flow-list-away",
                "flow-list-none",
            ],
            now,
        )
        .await;
    assert_eq!(answers.len(), 5, "every member asked for is answered");
    assert_eq!(
        answers["flow-list-none"], None,
        "never seen, and said so by absence"
    );
    assert_eq!(
        answers["flow-list-a"].map(|seen| seen.last_seen_ms),
        Some(BASE)
    );
    let online = presence::answer(
        Some(&Seen::new(now, true)),
        answers["flow-list-a"].as_ref(),
        now,
    )
    .expect("a peer seen 40 seconds ago");
    assert_eq!(online, json!({"online": true, "lastSeenAt": BASE}));
    let away = presence::answer(
        Some(&Seen::new(now, true)),
        answers["flow-list-away"].as_ref(),
        now,
    )
    .expect("a peer with a row");
    assert_eq!(
        away,
        json!({"online": false, "lastSeenAt": BASE - 40 * MINUTE})
    );
}

/// The switch is stored with the presence it governs, hides both ways, and a
/// member who never touched it shares.
#[tokio::test]
async fn the_switch_hides_both_ways() {
    let _serial = serial().lock().await;
    let Some(env) = setup(true).await else { return };
    env.write("flow-hidden", BASE).await;
    env.write("flow-sharing", BASE).await;
    presence_store::set_visibility(&env.db, "flow-hidden", false, BASE + 1_000)
        .await
        .expect("save the switch");
    assert_eq!(
        env.stored("flow-hidden").await,
        BASE,
        "only the choice changed"
    );
    let now = BASE + 2_000;
    let answers = env
        .seen(
            "flow-sharing",
            &["flow-hidden", "flow-sharing", "flow-newcomer"],
            now,
        )
        .await;
    assert_eq!(answers["flow-hidden"].map(|seen| seen.visible), Some(false));
    assert_eq!(answers["flow-newcomer"], None);
    assert!(
        presence::answer(None, answers["flow-hidden"].as_ref(), now).is_none(),
        "nothing is said about a member who hides"
    );
    let viewer = Seen::new(now, false);
    assert!(
        presence::answer(Some(&viewer), answers["flow-sharing"].as_ref(), now).is_none(),
        "a member who hides sees nothing about anyone"
    );
    assert!(presence::answer(None, answers["flow-sharing"].as_ref(), now).is_some());
    assert!(!presence_store::visibility(&env.db, "flow-hidden")
        .await
        .expect("read back"));
    assert!(presence_store::visibility(&env.db, "flow-sharing")
        .await
        .expect("read back"));
    assert!(
        presence_store::visibility(&env.db, "flow-newcomer")
            .await
            .expect("no row"),
        "the switch is on until it is turned off"
    );
}

/// A database without the table changes nothing about a chat answer: the read is
/// empty, the write reports the missing table, and no error reaches the caller.
#[tokio::test]
async fn a_missing_table_answers_nothing() {
    let _serial = serial().lock().await;
    let Some(env) = setup(false).await else {
        return;
    };
    let missing = presence_store::write_seen(&env.db, "flow-absent", BASE).await;
    assert!(missing.expect_err("no table").undefined_table());
    let answers = env.seen("flow-absent", &["flow-absent"], BASE).await;
    assert!(answers.is_empty(), "an empty read, not a failed one");
    assert_eq!(
        presence::answer(
            None,
            answers.get("flow-absent").copied().flatten().as_ref(),
            BASE
        ),
        None
    );
    assert!(presence_store::visibility(&env.db, "flow-absent")
        .await
        .is_err());
}
