//! The change number every listing carries (`scripts/sql/171_listing_revision.sql`):
//! a sequence-fed `revision` on `marketplace_user_listings`, and the trigger that
//! moves it when a write changes what the listing is.
//!
//! On a real Postgres, because the rule is the database's. The tests of
//! `price_ownership_flow.rs` drive the handlers; these drive the statements, since
//! the point is what any writer of the table gets, whoever it is.
//!
//! ```text
//! docker run -d --rm --name pokoin-listing-revision-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55494:5432 --tmpfs /var/lib/postgresql/data postgres:17-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55494/postgres \
//!   cargo test -p pokoin-commerce --test listing_revision_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the tests are skipped. Each test runs in a
//! database of its own beside the one the variable names — created with
//! `flow_listing_revision_<case>`, dropped first when an earlier run left one — so no
//! test waits for another and none can see another's rows or schema. A test that
//! changes the schema (`nulls`, `existing_rows`, `revert`) is where that matters. The
//! databases are left behind on purpose, to be read after a red run.
//!
//! The table comes from `tests/sql/flow_listings.sql` and the rule from the migration
//! and revert files themselves, loaded from `scripts/` rather than copied here.

use std::time::Duration;

use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgPool};
use uuid::Uuid;

const TEST_TABLE: &str = include_str!("sql/flow_listings.sql");
const MIGRATION: &str = include_str!("../../../../scripts/sql/171_listing_revision.sql");
const REVERT: &str =
    include_str!("../../../../scripts/sql-reverts/171_listing_revision.revert.sql");

/// The trigger's seventeen columns: the name, the value a new row of this file holds
/// for it, and a different one. All as SQL text.
const TRACKED: [(&str, &str, &str); 17] = [
    ("quantity_available", "1", "4"),
    ("status", "'active'", "'paused'"),
    ("price_pkn", "400", "410"),
    ("location", "''", "'BIN-30'"),
    ("card_id", "'220962'", "'10'"),
    ("marketplace_game", "'pokemon'", "'battle_spirits_saga'"),
    ("condition", "'NM'", "'LP'"),
    ("language", "'EN'", "'IT'"),
    ("reverse", "false", "true"),
    ("first_edition", "false", "true"),
    ("signed", "false", "true"),
    ("altered", "false", "true"),
    ("foil_state", "'standard'", "'holo'"),
    ("variant_state", "''", "'etched'"),
    ("sealed", "false", "true"),
    ("graded", "false", "true"),
    ("source_listing_id", "''", "'ct:99332211'"),
];

/// Writes of columns the trigger passes over, each alone.
const PASSED_OVER: [&str; 4] = [
    "updated_at = now() + interval '6 hours'",
    "card_name = 'Espurr (was: Espurr)'",
    "seller_comment = 'posted again from the app'",
    "photo_urls = array['_listing-1.webp']",
];

struct Db {
    pool: PgPool,
}

/// A throwaway database with the test table, and with the migration applied unless
/// the test wants to be the one that runs it.
async fn database(case: &str, migrated: bool) -> Option<Db> {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return None;
    };
    let name = format!("flow_listing_revision_{case}");
    let admin = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("test server");
    let server = url
        .rsplit_once('/')
        .expect("the database url names a database")
        .0;
    for sql in [
        format!("drop database if exists {name} with (force)"),
        format!("create database {name}"),
    ] {
        sqlx::raw_sql(&sql)
            .execute(&admin)
            .await
            .expect("throwaway database");
    }
    drop(admin);

    let url = format!("{server}/{name}");
    let pool = PgPoolOptions::new()
        .max_connections(6)
        .connect(&url)
        .await
        .expect("test database");
    sqlx::raw_sql(TEST_TABLE)
        .execute(&pool)
        .await
        .expect("test table");
    if migrated {
        apply(&pool, MIGRATION).await;
    }
    Some(Db { pool })
}

/// One file of SQL, statements and all, as the operator runs it.
async fn apply(pool: &PgPool, sql: &str) {
    sqlx::raw_sql(sql)
        .execute(pool)
        .await
        .expect("the sql file runs");
}

/// A new listing, and the number it was born with.
async fn listing(pool: &PgPool) -> (Uuid, i64) {
    sqlx::query_as::<_, (Uuid, i64)>(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_name, price_pkn, card_name) \
         values ('220962', 'seller-1', 'alice', 400, 'Espurr') returning id, revision",
    )
    .fetch_one(pool)
    .await
    .expect("a listing and its number")
}

/// The number one row holds.
async fn number_of(pool: &PgPool, id: Uuid) -> i64 {
    sqlx::query_scalar("select revision from public.marketplace_user_listings where id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("the number of a row")
}

/// One row written, and the number it holds afterwards.
async fn write(pool: &PgPool, id: Uuid, assignment: &str) -> i64 {
    let sql = format!(
        "update public.marketplace_user_listings set {assignment} where id = $1 returning revision"
    );
    sqlx::query_scalar(&sql)
        .bind(id)
        .fetch_one(pool)
        .await
        .expect("a write of one row")
}

/// What the row holds of these after a write.
async fn row(pool: &PgPool, id: Uuid) -> (i32, i64) {
    sqlx::query_as::<_, (i32, i64)>(
        "select quantity_available, revision from public.marketplace_user_listings where id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .expect("the row")
}

/// The migration's trigger and function, counted in the schema.
async fn objects(pool: &PgPool) -> (i64, i64) {
    sqlx::query_as::<_, (i64, i64)>(
        "select (select count(*) from pg_trigger t join pg_class c on c.oid = t.tgrelid \
                 where c.oid = 'public.marketplace_user_listings'::regclass and not t.tgisinternal \
                   and t.tgname = 'marketplace_user_listings_revision_trg'), \
                (select count(*) from pg_proc where proname = 'marketplace_listing_revision_bump')",
    )
    .fetch_one(pool)
    .await
    .expect("the objects of the migration")
}

async fn has_revision_column(pool: &PgPool) -> bool {
    sqlx::query_scalar(
        "select exists (select 1 from pg_attribute \
         where attrelid = 'public.marketplace_user_listings'::regclass and attname = 'revision' and not attisdropped)",
    )
    .fetch_one(pool)
    .await
    .expect("the column of the table")
}

async fn has_sequence(pool: &PgPool) -> bool {
    sqlx::query_scalar("select to_regclass('public.marketplace_listing_revision_seq') is not null")
        .fetch_one(pool)
        .await
        .expect("the sequence")
}

async fn backend_pid(conn: &mut sqlx::PgConnection) -> i32 {
    sqlx::query_scalar("select pg_backend_pid()")
        .fetch_one(conn)
        .await
        .expect("a backend")
}

/// Stops once the server says `waiting` is held by a lock `holder` holds. Panics when
/// it never is, because then nothing here was concurrent.
async fn waits_for(pool: &PgPool, waiting: i32, holder: i32) {
    for _ in 0..400 {
        let blocked: bool = sqlx::query_scalar(
            "select exists (select 1 from pg_stat_activity \
             where pid = $1 and wait_event_type = 'Lock' and $2 = any (pg_blocking_pids(pid)))",
        )
        .bind(waiting)
        .bind(holder)
        .fetch_one(pool)
        .await
        .expect("who waits on whom");
        if blocked {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("backend {waiting} never waited on backend {holder}'s row lock");
}

/// Two connections, one listing. The second is stopped on the first one's row, and
/// once it goes through it holds the higher number and has counted from the quantity
/// the first one left behind.
#[tokio::test]
async fn the_second_writer_waits_then_holds_the_higher_number() {
    let Some(db) = database("two_writers", true).await else {
        return;
    };
    let (id, born) = listing(&db.pool).await;
    let mut first = db.pool.acquire().await.expect("first session");
    let mut second = db.pool.acquire().await.expect("second session");
    let (first_pid, second_pid) = (
        backend_pid(&mut first).await,
        backend_pid(&mut second).await,
    );

    let mut held = first.begin().await.expect("the first writer opens");
    let wrote: i64 = sqlx::query_scalar(
        "update public.marketplace_user_listings set quantity_available = 5 where id = $1 returning revision",
    )
    .bind(id)
    .fetch_one(&mut *held)
    .await
    .expect("the first writer's update");

    let follow = tokio::spawn(async move {
        sqlx::query("update public.marketplace_user_listings set quantity_available = quantity_available + 1 where id = $1")
            .bind(id)
            .execute(&mut *second)
            .await
            .expect("the second writer's update")
            .rows_affected()
    });

    waits_for(&db.pool, second_pid, first_pid).await;
    held.commit().await.expect("the first writer commits");
    assert_eq!(follow.await.expect("the second writer finishes"), 1);

    let (quantity, later) = row(&db.pool, id).await;
    assert!(
        born < wrote,
        "the first writer moved it: {born} then {wrote}"
    );
    assert!(
        wrote < later,
        "the second writer moved it again: {wrote} then {later}"
    );
    assert_eq!(
        quantity, 6,
        "the second writer counted from the quantity the first one wrote"
    );
}

/// An insert is always a new change: a new number, a different one for the next
/// listing, and never the number a statement named for itself.
#[tokio::test]
async fn every_insert_takes_its_own_number_and_not_the_one_it_named() {
    let Some(db) = database("inserts", true).await else {
        return;
    };
    let (first, second) = (listing(&db.pool).await, listing(&db.pool).await);
    assert!(
        first.1 > 0,
        "an insert is born with a number, and got {}",
        first.1
    );
    assert_ne!(
        first.1, second.1,
        "two listings are two numbers: {} and {}",
        first.1, second.1
    );

    let named: i64 = sqlx::query_scalar(
        "insert into public.marketplace_user_listings (card_id, seller_uid, price_pkn, revision) \
         values ('220962', 'seller-1', 400, 42) returning revision",
    )
    .fetch_one(&db.pool)
    .await
    .expect("an insert that names its own number");
    assert_ne!(named, 42, "the number the statement gave is not kept");
    assert!(
        named > second.1,
        "what it takes instead is newer than the insert before it"
    );
}

/// Every one of the seventeen columns is a change when it moves and is not one when
/// the same value is written again.
#[tokio::test]
async fn each_tracked_column_moves_the_number_once() {
    let Some(db) = database("tracked", true).await else {
        return;
    };
    for (column, same, other) in TRACKED {
        let (id, born) = listing(&db.pool).await;
        assert_eq!(
            write(&db.pool, id, &format!("{column} = {same}")).await,
            born,
            "writing {column} = {same}"
        );
        let moved = write(&db.pool, id, &format!("{column} = {other}")).await;
        assert!(
            moved > born,
            "writing {column} = {other} left the number at {born}"
        );
        assert_eq!(
            write(&db.pool, id, &format!("{column} = {other}")).await,
            moved,
            "writing {column} = {other} again"
        );
    }
}

/// What the trigger passes over, it passes over: `updated_at` above all, since every
/// save of a listing moves it.
#[tokio::test]
async fn a_write_of_what_the_rule_does_not_watch_leaves_the_number() {
    let Some(db) = database("passed_over", true).await else {
        return;
    };
    for assignment in PASSED_OVER {
        let (id, born) = listing(&db.pool).await;
        assert_eq!(
            write(&db.pool, id, assignment).await,
            born,
            "writing {assignment}"
        );
    }
}

/// A null and a value are two different listings, so `is distinct from` is what the
/// rule compares on, not `=`.
#[tokio::test]
async fn between_a_null_and_a_value_the_number_moves_both_ways() {
    let Some(db) = database("nulls", true).await else {
        return;
    };
    // The test table keeps location not null, so the null half needs the column open.
    sqlx::raw_sql(
        "alter table public.marketplace_user_listings alter column location drop not null",
    )
    .execute(&db.pool)
    .await
    .expect("a location that can be null");
    let (id, empty) = listing(&db.pool).await;
    assert_eq!(
        write(&db.pool, id, "location = ''").await,
        empty,
        "'' is what the row holds"
    );
    let nulled = write(&db.pool, id, "location = null").await;
    assert!(nulled > empty, "a value to a null is a change");
    assert_eq!(
        write(&db.pool, id, "location = null").await,
        nulled,
        "a null to a null is not"
    );
    assert!(
        write(&db.pool, id, "location = 'BIN-30'").await > nulled,
        "a null back to a value is a change"
    );
}

/// The price is a `numeric`: 4.50 and 4.5 are the same price, so the same listing.
#[tokio::test]
async fn a_price_written_in_another_spelling_is_the_same_price() {
    let Some(db) = database("price_spelling", true).await else {
        return;
    };
    let (id, born): (Uuid, i64) = sqlx::query_as(
        "insert into public.marketplace_user_listings (card_id, seller_uid, price_pkn) \
         values ('220962', 'seller-1', 4.50) returning id, revision",
    )
    .fetch_one(&db.pool)
    .await
    .expect("a listing priced 4.50");
    assert_eq!(
        write(&db.pool, id, "price_pkn = 4.5").await,
        born,
        "4.5 is 4.50"
    );
    assert_eq!(
        write(&db.pool, id, "price_pkn = 4.500").await,
        born,
        "and so is 4.500"
    );
    assert!(
        write(&db.pool, id, "price_pkn = 4.51").await > born,
        "a different price is a change"
    );
}

/// A statement may take the number itself — that is how the next step of the event
/// sync stamps a listing — but it may not unwind it.
#[tokio::test]
async fn a_number_taken_by_hand_is_kept_and_a_lower_one_is_refused() {
    let Some(db) = database("by_hand", true).await else {
        return;
    };
    let (id, born) = listing(&db.pool).await;

    // The number it already names is not a raise, so a watched change in the same
    // statement still takes a fresh one.
    let held = write(
        &db.pool,
        id,
        &format!("revision = {born}, condition = 'LP'"),
    )
    .await;
    assert!(
        held > born,
        "naming the number it holds is no raise, so the trigger bumps: {born} then {held}"
    );

    let raised = write(&db.pool, id, "revision = 900000, quantity_available = 9").await;
    assert_eq!(raised, 900000, "a higher number the statement gave stands");
    assert_eq!(
        row(&db.pool, id).await.0,
        9,
        "and the rest of that statement landed"
    );
    assert_eq!(
        write(&db.pool, id, "revision = 900100").await,
        900100,
        "a raise of its own is kept too"
    );

    let message =
        sqlx::query("update public.marketplace_user_listings set revision = 1 where id = $1")
            .bind(id)
            .execute(&db.pool)
            .await
            .expect_err("a number below the row's own is refused")
            .to_string();
    assert!(message.contains("listing_revision_lowered"), "{message}");
    assert_eq!(
        number_of(&db.pool, id).await,
        900100,
        "and the statement wrote nothing at all"
    );
}

/// The rows already in the table take their number from the column default as the
/// table gains it, and no row trigger of that table runs for them.
#[tokio::test]
async fn the_rows_already_there_are_numbered_without_a_row_trigger_running() {
    let Some(db) = database("existing_rows", false).await else {
        return;
    };
    sqlx::raw_sql(
        "create table public.witness (op text, who text);
         create or replace function public.note_a_row() returns trigger language plpgsql as $$ begin
           insert into public.witness values (tg_op, tg_name); return new; end; $$;
         create trigger marketplace_user_listings_zz_witness
           before insert or update on public.marketplace_user_listings
           for each row execute function public.note_a_row();
         insert into public.marketplace_user_listings (card_id, seller_uid, price_pkn, quantity_available) values
           ('220962', 'seller-1', 400, 1), ('10', 'seller-1', 200, 4), ('741592', 'seller-2', 90, 2);",
    )
    .execute(&db.pool)
    .await
    .expect("a row trigger and three rows, before the migration");

    apply(&db.pool, MIGRATION).await;

    let (rows, numbered, newest): (i64, i64, Option<i64>) = sqlx::query_as(
        "select count(*), count(revision), max(revision) from public.marketplace_user_listings",
    )
    .fetch_one(&db.pool)
    .await
    .expect("the rows of the table");
    assert_eq!(
        (rows, numbered),
        (3, 3),
        "every row that was there is numbered"
    );
    let newest = newest.expect("a number on a row that was already there");
    assert!(newest > 0, "and it came from the sequence");
    let fired: i64 = sqlx::query_scalar("select count(*) from public.witness")
        .fetch_one(&db.pool)
        .await
        .expect("the witness");
    assert_eq!(
        fired, 3,
        "gaining the column ran no row trigger of the table"
    );

    // The same trigger does run for a write after the migration, so three above was
    // an empty table of records and not a deaf one.
    let (id, born) = listing(&db.pool).await;
    assert!(
        born > newest,
        "and a new listing takes a number after the ones already stored"
    );
    let fired: i64 = sqlx::query_scalar("select count(*) from public.witness")
        .fetch_one(&db.pool)
        .await
        .expect("the witness");
    assert_eq!(
        fired, 4,
        "a row written after the migration runs the triggers of the table"
    );
    assert!(write(&db.pool, id, "quantity_available = 8").await > born);
}

/// The file may be run again: on an applied schema it changes no number and leaves
/// exactly one trigger, one function, one column and one sequence.
#[tokio::test]
async fn the_migration_applied_twice_moves_no_number() {
    let Some(db) = database("twice", true).await else {
        return;
    };
    let (id, born) = listing(&db.pool).await;
    let (second, _) = listing(&db.pool).await;

    apply(&db.pool, MIGRATION).await;

    assert_eq!(
        number_of(&db.pool, id).await,
        born,
        "the second run moved no number"
    );
    assert_eq!(
        objects(&db.pool).await,
        (1, 1),
        "and left one trigger and one function"
    );
    assert!(
        has_revision_column(&db.pool).await && has_sequence(&db.pool).await,
        "and left the column and the sequence"
    );
    let kept: bool = sqlx::query_scalar(
        "select exists (select 1 from pg_attribute a join pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum \
         where a.attrelid = 'public.marketplace_user_listings'::regclass and a.attname = 'revision' \
           and pg_get_expr(d.adbin, d.adrelid) like 'nextval%')",
    )
    .fetch_one(&db.pool)
    .await
    .expect("the default of the column");
    assert!(kept, "and the column still defaults to the sequence");

    // The rule is still the rule afterwards.
    let before = number_of(&db.pool, second).await;
    assert_eq!(
        write(&db.pool, second, "condition = 'NM'").await,
        before,
        "the value the row holds is no change"
    );
    assert!(
        write(&db.pool, second, "quantity_available = 7").await > before,
        "a watched column still moves it"
    );
    assert_eq!(row(&db.pool, second).await.0, 7, "and the write landed");
}

/// The revert of the migration drops what it added, and the migration can be applied
/// again after it.
#[tokio::test]
async fn the_revert_takes_the_change_back_and_the_migration_runs_again_after_it() {
    let Some(db) = database("revert", true).await else {
        return;
    };
    let (id, _) = listing(&db.pool).await;

    apply(&db.pool, REVERT).await;

    assert_eq!(
        objects(&db.pool).await,
        (0, 0),
        "the trigger and the function are gone"
    );
    assert!(!has_revision_column(&db.pool).await, "the column is gone");
    assert!(!has_sequence(&db.pool).await, "the sequence is gone");

    let plain: Uuid = sqlx::query_scalar(
        "insert into public.marketplace_user_listings (card_id, seller_uid, price_pkn) \
         values ('220962', 'seller-1', 400) returning id",
    )
    .fetch_one(&db.pool)
    .await
    .expect("the table takes an insert with none of the migration in it");

    apply(&db.pool, MIGRATION).await;

    assert_eq!(
        objects(&db.pool).await,
        (1, 1),
        "and the migration runs again after its revert"
    );
    assert!(has_sequence(&db.pool).await, "with a sequence of its own");
    let back = number_of(&db.pool, id).await;
    assert!(
        back > 0,
        "the row that was there before all of it is numbered again"
    );
    assert!(
        write(&db.pool, plain, "quantity_available = 4").await > back,
        "and a write moves a number again"
    );
}
