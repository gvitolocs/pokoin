//! Every listing change writes one seller event: the position column of
//! `scripts/sql/178_seller_event_position.sql` and the trigger of
//! `scripts/sql/179_seller_event_trigger.sql` on `marketplace_user_listings` add one
//! `seller_api_events` row whenever the listing's change number moves, carry the
//! after-image of the row, and queue it for every live grant of that seller.
//!
//! On a real Postgres, because the rule is the database's. The tests of
//! `price_ownership_flow.rs` drive the handlers; these drive the statements, since what is
//! decided here is which writes of a listing row — an application statement, a bulk reprice,
//! an import, a hard delete, the outbox's own legacy log — end up in the event log, and what
//! the event says about them.
//!
//! ```text
//! docker run -d --rm --name pokoin-listing-event-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55495:5432 --tmpfs /var/lib/postgresql/data postgres:19-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55495/postgres \
//!   cargo test -p pokoin-commerce --test listing_event_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the tests are skipped. Each test runs in a database of
//! its own beside the one the variable names — created with `flow_listing_event_<case>`,
//! dropped first when an earlier run left one — so no test waits for another and none can see
//! another's rows or schema. A test that changes the schema (`odd`, `revert`) is where that
//! matters. The databases are left behind on purpose, to be read after a red run.
//!
//! The tables come from `tests/sql/flow_listings.sql`, migrations 096 and 115, the change
//! numbers from 171, the position from 178, and the rule from the migration and revert files
//! themselves, loaded from `scripts/` rather than copied here. The read of the log goes through
//! `seller_api::event_page` and its companions, which are the statements the `events` and
//! `sales` actions run, and the page statement is explained through that same text, so the pair
//! cursor, the horizon, the `more` of a page and the order it reads in are proved here and not
//! only guessed from the handler.

use std::collections::BTreeSet;

use pokoin_commerce::seller_api;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use uuid::Uuid;

const LISTINGS_SQL: &str = include_str!("sql/flow_listings.sql");
const OUTBOX_SQL: &str = include_str!("../../../../scripts/sql/096_marketplace_outbox.sql");
const GRANTS_SQL: &str = include_str!("../../../../scripts/sql/115_seller_api_grants.sql");
const REVISION_SQL: &str = include_str!("../../../../scripts/sql/171_listing_revision.sql");
const POSITION_SQL: &str = include_str!("../../../../scripts/sql/178_seller_event_position.sql");
const TOOL_SQL: &str = include_str!("../../../../scripts/sql/199_tool_sign_ins.sql");
const POSITION_REVERT: &str =
    include_str!("../../../../scripts/sql-reverts/178_seller_event_position.revert.sql");
const MIGRATION: &str = include_str!("../../../../scripts/sql/179_seller_event_trigger.sql");
const REVERT: &str =
    include_str!("../../../../scripts/sql-reverts/179_seller_event_trigger.revert.sql");

const SELLER: &str = "seller-1";
const HOOK: &str = "https://hooks.example.com/listening";

/// The envelope of 1.1: seven keys, one of which is the body of the event.
const ENVELOPE_FIELDS: [&str; 7] = [
    "id",
    "time",
    "cause",
    "object_class",
    "object_id",
    "mode",
    "data",
];

/// The data fields of 1.1, in the order the spec names them.
const DATA_FIELDS: [&str; 29] = [
    "listing_id",
    "revision",
    "transaction",
    "occurred_at",
    "card_id",
    "game",
    "name",
    "set_name",
    "collector_number",
    "quantity",
    "status",
    "price_pkn",
    "price_eur_cents",
    "condition",
    "language",
    "reverse",
    "first_edition",
    "signed",
    "altered",
    "foil_state",
    "variant_state",
    "sealed",
    "graded",
    "location",
    "ct_product_id",
    "source_listing_id",
    "deleted",
    "mutation",
    "cause_detail",
];

/// The columns a listing change is measured on: the column, the data field the event names
/// it by, the value a new row of this file holds for it, and a different one. SQL text.
const CHANGES: [(&str, &str, &str, &str); 17] = [
    ("quantity_available", "quantity", "1", "4"),
    ("status", "status", "'active'", "'paused'"),
    ("price_pkn", "price_pkn", "400", "410"),
    ("location", "location", "''", "'BIN-30'"),
    ("card_id", "card_id", "'220962'", "'10'"),
    (
        "marketplace_game",
        "game",
        "'pokemon'",
        "'battle_spirits_saga'",
    ),
    ("condition", "condition", "'NM'", "'LP'"),
    ("language", "language", "'EN'", "'IT'"),
    ("reverse", "reverse", "false", "true"),
    ("first_edition", "first_edition", "false", "true"),
    ("signed", "signed", "false", "true"),
    ("altered", "altered", "false", "true"),
    ("foil_state", "foil_state", "'standard'", "'holo'"),
    ("variant_state", "variant_state", "''", "'etched'"),
    ("sealed", "sealed", "false", "true"),
    ("graded", "graded", "false", "true"),
    (
        "source_listing_id",
        "source_listing_id",
        "''",
        "'ct:99332211'",
    ),
];

struct Db {
    pool: PgPool,
}

/// The files every case starts from: the tables, the change numbers of 171, the event position
/// of 178, the grant columns of 199.
const SCHEMA: [&str; 6] = [
    LISTINGS_SQL,
    OUTBOX_SQL,
    GRANTS_SQL,
    REVISION_SQL,
    POSITION_SQL,
    TOOL_SQL,
];

/// A throwaway database with the seller-API tables and the trigger of 179 on the listing table,
/// unless the test wants to be the one that runs it.
async fn database(case: &str, triggered: bool) -> Option<Db> {
    let db = build(case, &SCHEMA).await?;
    if triggered {
        apply(&db.pool, MIGRATION).await;
    }
    Some(db)
}

/// A throwaway database with these migration files applied in order, as the operator runs them.
async fn build(case: &str, files: &[&str]) -> Option<Db> {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return None;
    };
    let name = format!("flow_listing_event_{case}");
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
            .unwrap_or_else(|error| panic!("{sql}: {error}"));
    }
    drop(admin);

    let url = format!("{server}/{name}");
    let pool = PgPoolOptions::new()
        .max_connections(6)
        .connect(&url)
        .await
        .unwrap_or_else(|error| panic!("connecting to {name}: {error}"));
    for sql in files {
        apply(&pool, sql).await;
    }
    Some(Db { pool })
}

/// One file of SQL, statements and all, as the operator runs it.
async fn apply(pool: &PgPool, sql: &str) {
    sqlx::raw_sql(sql)
        .execute(pool)
        .await
        .unwrap_or_else(|error| panic!("the sql file runs: {error}"));
}

/// One file of SQL that has to refuse, and say why in these words.
///
/// A migration file opens with `begin` and the whole text goes over as one simple query, so a
/// refusal leaves that transaction aborted on the connection that ran it. The run therefore takes
/// a connection of its own and sends `rollback` on that same connection before it goes back to the
/// pool: otherwise the next statement that happens to draw the connection answers "current
/// transaction is aborted" instead of what the case is about.
async fn refuses(pool: &PgPool, sql: &str, because: &str) -> String {
    let mut db = pool.acquire().await.expect("a connection to refuse on");
    let error = sqlx::raw_sql(sql)
        .execute(&mut *db)
        .await
        .expect_err("the file refuses this schema");
    let said = error.to_string();
    sqlx::raw_sql("rollback")
        .execute(&mut *db)
        .await
        .unwrap_or_else(|error| panic!("ending the refused run: {error}"));
    assert!(
        said.contains(because),
        "it refused for something else: {said}"
    );
    said
}

/// A grant of `seller`. `revoked` stands the tool down, and an empty webhook URL keeps a
/// seller's events in the log without queueing a delivery for that grant.
async fn grant(pool: &PgPool, seller: &str, url: &str, revoked: bool) {
    sqlx::query(
        "insert into public.seller_api_grants \
           (seller_uid, client, scope, token_hash, token_prefix, shared_secret, webhook_url, \
            revoked_at) \
         values ($1, 'card-rails', 'seller:stock', $2, 'pkn_test', '{}'::jsonb, $3, \
                 case when $4 then now() else null end)",
    )
    .bind(seller)
    .bind(Uuid::new_v4().to_string())
    .bind(url)
    .bind(revoked)
    .execute(pool)
    .await
    .unwrap_or_else(|error| panic!("a grant for {seller}: {error}"));
}

/// A new listing of `seller`, and the change number it was born with.
async fn listing(pool: &PgPool, seller: &str) -> (Uuid, i64) {
    sqlx::query_as::<_, (Uuid, i64)>(
        "insert into public.marketplace_user_listings \
           (card_id, seller_uid, seller_name, price_pkn, quantity_available, card_name, set_name, \
            collector_number) \
         values ('220962', $1, 'alice', 400, 1, 'Espurr', 'Twilight Mask', '017/100') \
         returning id, revision",
    )
    .bind(seller)
    .fetch_one(pool)
    .await
    .unwrap_or_else(|error| panic!("a listing and its number: {error}"))
}

/// A listing of a seller with a connected tool: the case most rules below are about.
async fn connected(case: &str) -> Option<(Db, Uuid, i64)> {
    let db = database(case, true).await?;
    grant(&db.pool, SELLER, HOOK, false).await;
    let (id, revision) = listing(&db.pool, SELLER).await;
    Some((db, id, revision))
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
        .unwrap_or_else(|error| panic!("writing {assignment}: {error}"))
}

/// One event of the log, as the table holds it.
struct Event {
    id: i64,
    key: String,
    cause: String,
    transaction: String,
    body: Value,
}

impl Event {
    fn data(&self) -> &Value {
        &self.body["data"]
    }

    /// What the event says of a data field, as text: a string as it stands, anything else as
    /// JSON writes it.
    fn says(&self, field: &str) -> String {
        match &self.data()[field] {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        }
    }

    /// The change number the event is keyed on.
    fn revision(&self) -> i64 {
        self.says("revision").parse().expect("a change number")
    }
}

/// The events in the log, oldest first, with the position each was written at.
async fn events(pool: &PgPool) -> Vec<Event> {
    let rows = sqlx::query_as::<_, (i64, String, String, String, String)>(
        "select id, event_id, cause, transaction::text, body from public.seller_api_events \
         order by id",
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
            body: serde_json::from_str(&body).expect("the body of an event is json"),
        })
        .collect()
}

/// The events of one listing, in the order they were written.
async fn for_listing(pool: &PgPool, id: Uuid) -> Vec<Event> {
    let prefix = format!("listing:{id}:");
    events(pool)
        .await
        .into_iter()
        .filter(|event| event.key.starts_with(&prefix))
        .collect()
}

/// The last event of one listing.
async fn last_for(pool: &PgPool, id: Uuid) -> Event {
    for_listing(pool, id)
        .await
        .pop()
        .unwrap_or_else(|| panic!("no event of listing {id}"))
}

/// How many events the log holds, and how many deliveries queue behind them.
async fn counts(pool: &PgPool) -> (i64, i64) {
    sqlx::query_as::<_, (i64, i64)>(
        "select (select count(*) from public.seller_api_events), \
                (select count(*) from public.seller_webhook_deliveries)",
    )
    .fetch_one(pool)
    .await
    .expect("the two counts")
}

/// The rows the legacy path wrote, counted in the log itself: what its insert returns is the
/// deliveries it queued, and a grant with no webhook URL queues none.
async fn legacy_rows(pool: &PgPool) -> i64 {
    sqlx::query_scalar(
        "select count(*) from public.seller_api_events \
         where event_id in ('listing:77', 'listing:78')",
    )
    .fetch_one(pool)
    .await
    .expect("the rows of the legacy keys")
}

/// Wait until no transaction of this server is running that could hold the reader's horizon
/// below the rows this case wrote.
///
/// `pg_snapshot_xmin` is a value of the whole server, not of one database: a case that runs
/// beside this one with an open transaction, or an autovacuum, keeps the horizon under its id,
/// and then `event_page`'s horizon test holds back rows that are committed and there. So a read
/// that expects rows first asks the server to come up past an id of its own choosing: the id is
/// taken here, and every 20 ms the horizon is compared with it until the horizon has passed it.
/// Twenty seconds of that is not a slow test but a schema whose horizon nothing releases, and it
/// says so rather than failing on an empty page.
///
/// A case that keeps a transaction open on purpose — the horizon case — must not wait while that
/// transaction is running: its own rows are what the horizon is holding back.
async fn settled(pool: &PgPool) {
    let ours: String = sqlx::query_scalar("select pg_current_xact_id()::text")
        .fetch_one(pool)
        .await
        .unwrap_or_else(|error| panic!("this transaction id: {error}"));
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
        "the server's horizon stayed at or under {ours} for 20 s: a transaction of this server \
         is still open, so its rows are held back and this page cannot be read yet"
    );
}

/// `settled` for the rows whose positions are written by hand: what has to fall behind the horizon
/// is a position named in the case, not this transaction's id. A cluster that has handed out fewer
/// numbers than that leaves such a row in front of its horizon, so each round takes a number of its
/// own — `pg_current_xact_id()` assigns one even where nothing is written — and then asks.
async fn settled_past(pool: &PgPool, position: &str) {
    for _ in 0..1_000 {
        sqlx::query("select pg_current_xact_id()")
            .execute(pool)
            .await
            .unwrap_or_else(|error| panic!("a transaction number: {error}"));
        let past: bool =
            sqlx::query_scalar("select $1::xid8 < pg_snapshot_xmin(pg_current_snapshot())")
                .bind(position)
                .fetch_one(pool)
                .await
                .unwrap_or_else(|error| panic!("the horizon against {position}: {error}"));
        if past {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!(
        "the server's horizon stayed at or under {position} for 20 s: it never handed out numbers \
         enough to put the positions this case writes in the past"
    );
}

/// One page of the log, read through `seller_api::event_page`: the statement the `events` and
/// `sales` actions run, so the pair cursor, the horizon and `more` are proved where they are used.
async fn page(
    pool: &PgPool,
    seller: &str,
    cursor: (&str, i64),
    limit: i64,
) -> (Vec<seller_api::EventRow>, bool) {
    let (rows, more) = seller_api::event_page(pool, seller, cursor.0, cursor.1, false, limit)
        .await
        .unwrap_or_else(|error| panic!("the page after ({}, {}): {error}", cursor.0, cursor.1));
    let kept: Vec<seller_api::EventRow> = rows
        .into_iter()
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
        .collect();
    (kept, more)
}

/// The id of every row of a page, in the order the reader got them.
fn ids(rows: &[seller_api::EventRow]) -> Vec<i64> {
    rows.iter().map(|row| row.id).collect()
}

/// The listing a row of a page is about.
fn about(row: &seller_api::EventRow) -> String {
    let body = serde_json::from_str::<Value>(&row.body).expect("the body of an event is json");
    body["data"]["listing_id"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// The keys an event holds: the list it is checked against, and no other.
fn assert_keys(of: &Value, wanted: &[&str]) {
    let held: BTreeSet<&str> = of
        .as_object()
        .expect("the part of an event that is checked is an object")
        .keys()
        .map(String::as_str)
        .collect();
    let wanted: BTreeSet<&str> = wanted.iter().copied().collect();
    assert_eq!(held, wanted, "the fields of an event body");
}

/// An outbox payload of the shape the listing worker carries, for the legacy log path.
fn payload(id: Uuid) -> Value {
    json!({
        "listingId": id.to_string(),
        "sellerUid": SELLER,
        "cardId": "220962",
        "game": "pokemon",
        "mutation": "LISTING_QUANTITY_CHANGED",
        "quantityAvailable": 3,
        "status": "active",
        "merchantListing": {
            "pricePkn": 400,
            "condition": "NM",
            "language": "EN",
            "cardName": "Espurr",
            "setName": "Twilight Mask",
            "collectorNumber": "017/100",
        },
    })
}

/// An insert is a change like any other: one event, keyed on the listing and its first
/// number, carrying 1.1's whole body and one delivery for the seller's grant.
#[tokio::test]
async fn an_insert_writes_one_event_with_the_whole_body() {
    let Some((db, id, revision)) = connected("insert").await else {
        return;
    };
    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 1, "one insert is one event");
    let event = logged.first().expect("the create");

    assert_eq!(event.key, format!("listing:{id}:{revision}"), "1.3's key");
    assert_eq!(event.cause, "listing.create");
    assert_keys(&event.body, &ENVELOPE_FIELDS);
    assert_eq!(
        event.body["id"],
        json!(event.key),
        "the envelope names the event"
    );
    assert_eq!(event.body["cause"], "listing.create");
    assert_eq!(event.body["object_class"], "Listing");
    assert_eq!(event.body["object_id"], json!(id.to_string()));
    assert_eq!(event.body["mode"], "live");
    assert!(
        event.body["time"].is_i64(),
        "an instant in seconds, not a float: {}",
        event.body["time"]
    );

    assert_keys(event.data(), &DATA_FIELDS);
    let data = event.data();
    assert_eq!(data["listing_id"], json!(id.to_string()));
    assert_eq!(data["revision"], json!(revision));
    assert_eq!(data["deleted"], json!(false), "a create is not a destroy");
    assert_eq!(data["mutation"], "LISTING_CREATED");
    assert_eq!(data["cause_detail"], "");
    assert_eq!(event.says("status"), "active");
    assert_eq!(event.says("quantity"), "1");
    assert_eq!(event.says("price_pkn"), "400");
    assert_eq!(
        event.says("price_eur_cents"),
        "200",
        "display only, and rounded"
    );
    assert_eq!(event.says("name"), "Espurr");
    assert_eq!(event.says("set_name"), "Twilight Mask");
    assert_eq!(event.says("collector_number"), "017/100");
    assert_eq!(event.says("game"), "pokemon");
    assert_eq!(event.says("card_id"), "220962");
    assert_eq!(event.says("source_listing_id"), "");
    assert_eq!(
        data["ct_product_id"],
        Value::Null,
        "nothing stands behind it"
    );
    assert_eq!(
        event.transaction,
        event.says("transaction"),
        "the body names the position of the row"
    );
    assert!(
        event.says("occurred_at").ends_with('Z'),
        "an instant, in UTC: {}",
        event.says("occurred_at")
    );
    assert_eq!(
        counts(&db.pool).await,
        (1, 1),
        "and one delivery for the one grant"
    );
}

/// Every column the change number watches is a change of its own, and the event says what the
/// row holds after it. Writing the value the row already holds moves no number and writes
/// nothing; writing an older value back is a change again.
#[tokio::test]
async fn each_changed_column_writes_its_own_event() {
    let Some(db) = database("columns", true).await else {
        return;
    };
    grant(&db.pool, SELLER, HOOK, false).await;
    for (column, field, born_value, other) in CHANGES {
        let (id, born) = listing(&db.pool, SELLER).await;
        let moved = write(&db.pool, id, &format!("{column} = {other}")).await;
        assert!(
            moved > born,
            "writing {column} = {other} left the number at {born}"
        );

        let logged = for_listing(&db.pool, id).await;
        assert_eq!(
            logged.len(),
            2,
            "the create and this change, and nothing else"
        );
        let event = logged.last().expect("the event of the change");
        assert_eq!(event.key, format!("listing:{id}:{moved}"));
        assert_eq!(event.cause, "listing.update");
        assert_eq!(
            event.data()["deleted"],
            json!(false),
            "the row is still on the books"
        );
        assert_eq!(
            event.says(field),
            other.trim_matches('\''),
            "data.{field} after {column} = {other}"
        );

        // The value the row holds, written again, moves no number and writes no event:
        // 1.2's guard is over the values, not over the statement.
        let again = write(&db.pool, id, &format!("{column} = {other}")).await;
        assert_eq!(
            again, moved,
            "writing {column} = {other} again is no change"
        );
        assert_eq!(
            for_listing(&db.pool, id).await.len(),
            2,
            "and no event either"
        );

        // Back to the value it was born with is a change of its own: the event follows the
        // number, and holds no memory of what the row once was.
        let back = write(&db.pool, id, &format!("{column} = {born_value}")).await;
        assert!(
            back > moved,
            "writing {column} = {born_value} back left the number at {moved}"
        );
        let logged = for_listing(&db.pool, id).await;
        assert_eq!(logged.len(), 3, "and that write is an event too");
        let event = logged.last().expect("the event of the write back");
        assert_eq!(event.key, format!("listing:{id}:{back}"));
        assert_eq!(
            event.says(field),
            born_value.trim_matches('\''),
            "data.{field} after {column} = {born_value}"
        );
    }
    let (events, deliveries) = counts(&db.pool).await;
    assert_eq!(events, deliveries, "and each event queued once");
}

/// An update that changes no watched column, and one that changes a watched column to what it
/// already was, both leave the log alone: 171 moves no number, and the event follows the number.
#[tokio::test]
async fn an_update_that_changes_nothing_writes_no_event() {
    let Some((db, id, revision)) = connected("silent").await else {
        return;
    };
    for assignment in [
        "updated_at = now() + interval '6 hours'",
        "card_name = 'Espurr (was: Espurr)'",
        "seller_comment = 'posted again from the app'",
        "photo_urls = array['_listing-1.webp']",
        "quantity_available = 1",
        "price_pkn = 400.00",
        "status = 'active'",
        "location = ''",
    ] {
        let kept = write(&db.pool, id, assignment).await;
        assert_eq!(kept, revision, "writing {assignment} moved the number");
    }
    assert_eq!(
        counts(&db.pool).await,
        (1, 1),
        "the create's event and its delivery, alone"
    );
}

/// A statement that takes the number itself is a change like any other: the trigger watches the
/// number and none of the columns, so the event carries the number the statement chose and is keyed
/// on it.
#[tokio::test]
async fn a_number_taken_by_hand_writes_an_event_of_its_own() {
    let Some((db, id, _)) = connected("hand_number").await else {
        return;
    };
    let raised = write(&db.pool, id, "revision = 900000").await;
    assert_eq!(raised, 900000, "a statement may take the number itself");
    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 2, "and the event follows it");
    assert_eq!(logged[1].key, format!("listing:{id}:900000"));
    assert_eq!(logged[1].revision(), 900000);
}

/// A hand-taken number can be far above what the sequence has reached, and a delete draws its own
/// number from that sequence. Taken alone, the draw would name a number a reader of this listing has
/// already passed — a tool that only follows a listing's number forward has no reason to mind a lower
/// one, so the destroy would never be mirrored, and the change before it would be keyed the same way
/// if the draw ever landed exactly on it. A delete therefore takes the greater of the draw and the
/// row's own number plus one, so it always stands above the row it removes.
#[tokio::test]
async fn a_delete_of_a_row_numbered_by_hand_still_follows_that_row() {
    let Some((db, id, _)) = connected("delete_above").await else {
        return;
    };
    let raised = write(&db.pool, id, "revision = 900000").await;
    assert_eq!(raised, 900000, "the row was put above the sequence");
    let reached: i64 =
        sqlx::query_scalar("select last_value from public.marketplace_listing_revision_seq")
            .fetch_one(&db.pool)
            .await
            .expect("how far the sequence has come");
    assert!(
        reached < 900000,
        "and the sequence is still behind it, at {reached}"
    );

    sqlx::query("delete from public.marketplace_user_listings where id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .expect("the listing is deleted");

    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 3, "create, the number taken by hand, destroy");
    let event = logged.last().expect("the destroy");
    assert_eq!(event.cause, "listing.destroy");
    assert_eq!(event.says("deleted"), "true");
    assert!(
        event.revision() > 900000,
        "the delete is above the number the row held, not at the draw of {reached}: {}",
        event.revision()
    );
    assert_eq!(event.revision(), 900001, "one above is enough");
    assert_eq!(event.key, format!("listing:{id}:900001"));
}

/// A column 171 does not watch is not a change, whatever the seller's grant looks like: the
/// write stands and the log stays as it was. The bulk `updated_at` bump of 1.2, on both sides
/// of 5.2's gate.
#[tokio::test]
async fn an_unwatched_column_writes_no_event_granted_or_not() {
    let Some((db, id, born)) = connected("unwatched_granted").await else {
        return;
    };
    let (events, deliveries) = counts(&db.pool).await;
    assert_eq!(
        (events, deliveries),
        (1, 1),
        "the create of the listing, and nothing else"
    );
    for assignment in [
        "updated_at = now() - interval '1 hour'",
        "seller_comment = 'a note no consumer mirrors'",
        "card_image_url = 'https://cdn.example.com/other.jpg'",
        "collector_number = '018/100'",
        "seller_name = 'alice again'",
    ] {
        let held = write(&db.pool, id, assignment).await;
        assert_eq!(held, born, "writing {assignment} moved the number");
        assert_eq!(
            counts(&db.pool).await,
            (events, deliveries),
            "and wrote no event, grant or none"
        );
    }

    // The same writes for a seller no tool is connected to: the row is written there
    // too, and the log never heard of it.
    let Some(db) = database("unwatched_free", true).await else {
        return;
    };
    let (id, born) = listing(&db.pool, SELLER).await;
    assert_eq!(
        counts(&db.pool).await,
        (0, 0),
        "not even the insert was logged"
    );
    let held = write(&db.pool, id, "updated_at = now() - interval '1 hour'").await;
    assert_eq!(held, born, "the bump moved no number");
    let moved = write(&db.pool, id, "price_pkn = 405").await;
    assert!(
        moved > born,
        "and a watched column did: the row was written"
    );
    assert_eq!(
        counts(&db.pool).await,
        (0, 0),
        "with no grant there is no event either way"
    );
    let rows =
        sqlx::query_scalar::<_, i64>("select count(*) from public.marketplace_user_listings")
            .fetch_one(&db.pool)
            .await
            .expect("the listings");
    assert_eq!(
        rows, 1,
        "one listing, written under a trigger that had nothing to say"
    );
}

/// A delete draws a number of its own, so it cannot be swallowed by the key of the change
/// before it, and it is the one event that says the row is out of the book.
#[tokio::test]
async fn a_delete_takes_a_number_of_its_own_and_reports_deleted() {
    let Some((db, id, born)) = connected("delete").await else {
        return;
    };
    let moved = write(&db.pool, id, "quantity_available = 0, status = 'sold_out'").await;

    sqlx::query("delete from public.marketplace_user_listings where id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .expect("the listing is deleted");

    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 3, "create, update, destroy");
    let event = logged.last().expect("the destroy");
    let drawn = event.revision();
    assert_eq!(event.cause, "listing.destroy");
    assert_eq!(event.data()["deleted"], json!(true));
    assert_eq!(event.data()["mutation"], "LISTING_DELETED");
    assert!(
        drawn > moved,
        "a delete's number is its own: {moved} then {drawn}"
    );
    assert_eq!(event.says("quantity"), "0", "the last image of the row");
    assert_eq!(
        event.says("listing_id"),
        id.to_string(),
        "of a row no longer there"
    );

    // The number it drew came off the sequence, so the next listing is born above it.
    let (_, later) = listing(&db.pool, SELLER).await;
    assert!(later > drawn, "and it was spent: {drawn} then {later}");
    assert_eq!(
        counts(&db.pool).await,
        (4, 4),
        "one event and one delivery each"
    );
    assert!(born < moved);
}

/// Two changes of one listing in one transaction are two events at one position, in the order
/// the statements ran: the position orders across listings, the id inside one.
#[tokio::test]
async fn two_changes_in_one_transaction_are_two_events_at_one_position() {
    let Some((db, id, born)) = connected("one_transaction").await else {
        return;
    };
    let mut tx = db.pool.begin().await.expect("one writer");
    let mut numbers = Vec::new();
    for (quantity, price) in [(5, 700), (3, 900)] {
        let moved: i64 = sqlx::query_scalar(
            "update public.marketplace_user_listings \
                set quantity_available = $2, price_pkn = $3 where id = $1 returning revision",
        )
        .bind(id)
        .bind(quantity)
        .bind(price)
        .fetch_optional(&mut *tx)
        .await
        .expect("a change")
        .unwrap_or_else(|| panic!("the write of {quantity} at {price} left no row"));
        assert!(moved > born, "{quantity} at {price}");
        numbers.push(moved);
    }
    tx.commit().await.expect("both changes commit together");

    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 3, "the create and the two changes");
    assert_eq!(
        logged[1].transaction, logged[2].transaction,
        "one transaction, one position"
    );
    assert_ne!(
        logged[0].transaction, logged[1].transaction,
        "the create was another"
    );
    assert!(
        logged[1].id < logged[2].id,
        "and the id keeps the statement order"
    );
    assert_eq!(
        logged[1].revision(),
        numbers[0],
        "the number of the first write"
    );
    assert_eq!(logged[2].revision(), numbers[1], "and of the second");
    assert_eq!(logged[2].says("quantity"), "3");
    assert_eq!(logged[2].says("price_pkn"), "900");
}

/// A delete in the same transaction as an update keeps its event behind the update's and
/// shares its position, so a consumer reads the row out of the book last.
#[tokio::test]
async fn an_update_and_a_delete_in_one_transaction_share_a_position() {
    let Some((db, id, _)) = connected("update_then_delete").await else {
        return;
    };
    let mut tx = db.pool.begin().await.expect("one writer");
    sqlx::query("update public.marketplace_user_listings set quantity_available = 4 where id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .expect("the update");
    sqlx::query("delete from public.marketplace_user_listings where id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await
        .expect("the delete");
    tx.commit().await.expect("both together");

    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 3, "create, update, destroy");
    assert_eq!(
        logged[1].transaction, logged[2].transaction,
        "one position for one transaction"
    );
    assert_eq!(logged[1].cause, "listing.update");
    assert_eq!(logged[2].cause, "listing.destroy");
    assert_eq!(logged[2].data()["deleted"], json!(true));
    assert!(
        logged[2].revision() > logged[1].revision(),
        "the delete is keyed above the update"
    );
    assert_eq!(
        logged[2].says("quantity"),
        "4",
        "the row's last image, not a zeroed one"
    );
    assert_eq!(counts(&db.pool).await, (3, 3));
}

/// Sold out and back on sale are two updates that keep the row, and a seller's own delete is a
/// destroy of a row that stays: `deleted` is what tells the two apart.
#[tokio::test]
async fn sold_out_and_back_are_two_updates_that_keep_the_row() {
    let Some((db, id, _)) = connected("sold_out").await else {
        return;
    };
    write(&db.pool, id, "quantity_available = 0, status = 'sold_out'").await;
    write(&db.pool, id, "quantity_available = 2, status = 'active'").await;

    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 3, "the create, the sale, the return");
    assert_eq!(logged[1].cause, "listing.update", "a sale is not a destroy");
    assert_eq!(logged[1].data()["mutation"], "LISTING_SOLD");
    assert_eq!(logged[1].data()["deleted"], json!(false));
    assert_eq!(logged[1].says("quantity"), "0");
    assert_eq!(logged[1].says("status"), "sold_out");
    assert_eq!(logged[2].says("quantity"), "2");
    assert_eq!(
        logged[2].data()["mutation"],
        "LISTING_REACTIVATED",
        "back on sale from sold_out"
    );

    // The seller's own delete: off the market, and still on the books.
    let kept = write(&db.pool, id, "quantity_available = 0, status = 'inactive'").await;
    let event = last_for(&db.pool, id).await;
    assert_eq!(event.cause, "listing.destroy");
    assert_eq!(
        event.data()["deleted"],
        json!(false),
        "the row is still there"
    );
    assert_eq!(event.data()["mutation"], "LISTING_DELETED");
    assert_eq!(event.key, format!("listing:{id}:{kept}"));
    assert_eq!(counts(&db.pool).await, (4, 4));
}

/// What the row pair alone decides: each kind of change gets one `mutation` word of the outbox
/// vocabulary and one of the three causes, with no request body to read them from — a write path
/// with no outbox row at all still says what the change was. `listing_sync::mutation()` is close to
/// this and not equal to it, and 179's header names where the two differ.
#[tokio::test]
async fn the_row_pair_decides_the_mutation_word_and_the_cause() {
    let Some((db, id, _)) = connected("mutations").await else {
        return;
    };
    for (assignment, word) in [
        ("price_pkn = 410", "LISTING_PRICE_CHANGED"),
        ("quantity_available = 3", "LISTING_QUANTITY_CHANGED"),
        ("price_pkn = 500, quantity_available = 0", "LISTING_SOLD"),
        ("quantity_available = 2", "LISTING_QUANTITY_CHANGED"),
        ("status = 'paused'", "LISTING_DEACTIVATED"),
        ("status = 'active'", "LISTING_REACTIVATED"),
        ("location = 'BIN-7'", "LISTING_UPDATED"),
        ("condition = 'LP'", "LISTING_UPDATED"),
        ("status = 'inactive'", "LISTING_DELETED"),
    ] {
        write(&db.pool, id, assignment).await;
        let event = last_for(&db.pool, id).await;
        assert_eq!(
            event.data()["mutation"],
            json!(word),
            "the event of {assignment}"
        );
        assert_eq!(
            event.cause,
            if assignment.contains("'inactive'") {
                "listing.destroy"
            } else {
                "listing.update"
            },
            "and its cause, of {assignment}"
        );
    }
}

/// The price is a `numeric` and the body is built in SQL, so three decimals come back as the
/// same text the row holds, with no float anywhere between them.
#[tokio::test]
async fn a_price_with_three_decimals_is_written_as_that_text() {
    let Some(db) = database("decimals", true).await else {
        return;
    };
    grant(&db.pool, SELLER, HOOK, false).await;
    let (id, born): (Uuid, i64) = sqlx::query_as(
        "insert into public.marketplace_user_listings (card_id, seller_uid, price_pkn) \
         values ('220962', $1, 4.567) returning id, revision",
    )
    .bind(SELLER)
    .fetch_one(&db.pool)
    .await
    .expect("a listing priced to three decimals");

    let stored: String = sqlx::query_scalar(
        "select price_pkn::text from public.marketplace_user_listings where id = $1",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .expect("the stored decimal");
    let event = last_for(&db.pool, id).await;
    assert_eq!(event.revision(), born);
    assert_eq!(
        event.says("price_pkn"),
        stored,
        "the event's price is the stored text"
    );
    assert_eq!(event.says("price_pkn"), "4.567");
    assert_eq!(
        event.says("price_eur_cents"),
        "2",
        "and the display price is rounded"
    );

    let repriced = write(&db.pool, id, "price_pkn = 5.125").await;
    let event = last_for(&db.pool, id).await;
    assert_eq!(event.key, format!("listing:{id}:{repriced}"));
    assert_eq!(event.says("price_pkn"), "5.125");
    assert_eq!(event.says("price_eur_cents"), "3");
}

/// `ct_product_id` is the `ct:` prefix of the source id, and otherwise the seller's product
/// link for the row — never a product the listing does not stand on, and only digits name one.
#[tokio::test]
async fn the_product_id_comes_from_the_prefix_or_from_the_link() {
    let Some((db, linked, _)) = connected("product").await else {
        return;
    };

    // The link table alone: an imported copy whose source id carries no prefix.
    sqlx::query(
        "insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, listing_id) \
         values ($1, ' 445566 ', $2)",
    )
    .bind(SELLER)
    .bind(linked)
    .execute(&db.pool)
    .await
    .expect("a product link");
    write(&db.pool, linked, "quantity_available = 2").await;
    assert_eq!(
        last_for(&db.pool, linked).await.says("ct_product_id"),
        "445566",
        "the link, trimmed"
    );

    // The prefix, and it wins over the link.
    let prefixed = write(&db.pool, linked, "source_listing_id = 'ct:99332211'").await;
    let event = last_for(&db.pool, linked).await;
    assert_eq!(event.says("ct_product_id"), "99332211");
    assert_eq!(event.key, format!("listing:{linked}:{prefixed}"));

    // Leading zeros and spaces around the digits are an id like any other, as the read of
    // a listing takes them.
    write(&db.pool, linked, "source_listing_id = 'ct:000123'").await;
    assert_eq!(
        last_for(&db.pool, linked).await.says("ct_product_id"),
        "000123"
    );

    // What names no product, on a row with no link to fall back on.
    let (plain, _) = listing(&db.pool, SELLER).await;
    for value in [
        "",
        "ct:",
        "ct:0",
        "ct:00",
        "CT:55",
        "ct:55x",
        "ct:-4",
        "ct:1e4",
        "55",
        "ct:99332211993322119933221199",
    ] {
        write(&db.pool, plain, &format!("source_listing_id = '{value}'")).await;
        let event = last_for(&db.pool, plain).await;
        assert_eq!(
            event.data()["ct_product_id"],
            Value::Null,
            "{value:?} names no product"
        );
    }
    write(&db.pool, plain, "source_listing_id = 'ct: 55 '").await;
    assert_eq!(last_for(&db.pool, plain).await.says("ct_product_id"), "55");

    // A link that is not a number is no product either.
    let (loose, _) = listing(&db.pool, SELLER).await;
    sqlx::query(
        "insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, listing_id) \
         values ($1, 'nope', $2)",
    )
    .bind(SELLER)
    .bind(loose)
    .execute(&db.pool)
    .await
    .expect("a link of no digits");
    write(&db.pool, loose, "quantity_available = 3").await;
    assert_eq!(
        last_for(&db.pool, loose).await.data()["ct_product_id"],
        Value::Null
    );
}

/// What `ct_product_digits` trims is whitespace, not just the space a form leaves behind, and both
/// halves of the field are trimmed the same way: a `ct:` followed by a tab and digits names that
/// product, and so does a link wrapped in a vertical tab. The set is the one Rust's `trim` removes
/// from ASCII text — space, tab, newline, carriage return, form feed, vertical tab — so an event
/// never names a product different from the one `listings` names. The vertical tab is written
/// `\x0B`, because an escape string reads `\v` as the letter v; the letter is not whitespace and
/// stays in the value, where it stops that value naming a product at all. Each blank stands in a
/// literal of its own so that the digits behind a hex escape cannot be read as part of it.
#[tokio::test]
async fn whitespace_around_the_digits_is_trimmed_on_both_halves() {
    let Some((db, id, _)) = connected("ct_trim").await else {
        return;
    };
    let blanks = [
        ("tab", "E'\\t'"),
        ("newline", "E'\\n'"),
        ("carriage return", "E'\\r'"),
        ("form feed", "E'\\f'"),
        ("vertical tab", "E'\\x0B'"),
        ("space", "' '"),
    ];
    for (name, blank) in blanks {
        write(
            &db.pool,
            id,
            &format!("source_listing_id = 'ct:' || {blank} || '99332211'"),
        )
        .await;
        assert_eq!(
            last_for(&db.pool, id).await.says("ct_product_id"),
            "99332211",
            "a `ct:` and a {name} before the digits name one product"
        );
    }

    // The letter the old `\v` spelling trimmed: `v` at either end of the digits is a value that is no
    // longer a number, which is what `ct_product_digits` says too.
    for shape in ["v55", "55v"] {
        write(&db.pool, id, &format!("source_listing_id = 'ct:{shape}'")).await;
        assert_eq!(
            last_for(&db.pool, id).await.data()["ct_product_id"],
            Value::Null,
            "`ct:{shape}` names no product"
        );
    }

    // A real vertical tab, on both sides of the digits.
    write(
        &db.pool,
        id,
        "source_listing_id = 'ct:' || E'\\x0B' || '55' || E'\\x0B'",
    )
    .await;
    assert_eq!(
        last_for(&db.pool, id).await.says("ct_product_id"),
        "55",
        "the tab is trimmed and the digits name the product"
    );

    // The link half, with whitespace on both sides of the digits.
    sqlx::query(
        "insert into public.marketplace_cardtrader_product_links \
           (seller_uid, ct_product_id, listing_id) \
         values ($1, E'\\t445566\\x0B', $2)",
    )
    .bind(SELLER)
    .bind(id)
    .execute(&db.pool)
    .await
    .expect("a link wrapped in whitespace");
    write(&db.pool, id, "source_listing_id = 'other:77'").await;
    assert_eq!(
        last_for(&db.pool, id).await.says("ct_product_id"),
        "445566",
        "the link, trimmed of the same set"
    );
}

/// A listing created before its product link is an event whose `ct_product_id` is null: the
/// trigger reads the row it just wrote and the link is not there yet, and it cannot go back. 179's
/// header says what follows from that — the field is not final before a link write raises the
/// listing's number. That write is `scripts/sql/181_cardtrader_link_trigger.sql`, which this file's
/// schema stops at 179, so here the link really does write nothing.
#[tokio::test]
async fn a_link_that_arrives_afterwards_leaves_the_create_at_null() {
    let Some((db, id, born)) = connected("late_link").await else {
        return;
    };
    let created = last_for(&db.pool, id).await;
    assert_eq!(
        created.key,
        format!("listing:{id}:{born}"),
        "the create of the row"
    );
    assert_eq!(
        created.data()["ct_product_id"],
        Value::Null,
        "it says no product was linked, which was true when the row was written"
    );

    // The link arrives, and no change of the listing row follows it: still the one event, still
    // null. Here a link is not a change of the listing; only 181 makes the listing report it.
    sqlx::query(
        "insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, listing_id) \
         values ($1, '445566', $2)",
    )
    .bind(SELLER)
    .bind(id)
    .execute(&db.pool)
    .await
    .expect("a product link of a listing that is already there");
    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 1, "the link wrote no event of its own");
    assert_eq!(logged[0].data()["ct_product_id"], Value::Null);
    assert_eq!(
        logged[0].revision(),
        born,
        "and the listing kept its number"
    );

    // The next change reads the link, and that is the event a consumer of the field must wait for.
    let moved = write(&db.pool, id, "quantity_available = 5").await;
    let event = last_for(&db.pool, id).await;
    assert_eq!(event.says("ct_product_id"), "445566");
    assert_eq!(event.key, format!("listing:{id}:{moved}"));
}

/// A seller who never connected a tool costs the trigger one lookup and nothing else: no
/// event, no delivery, and the write of the listing itself untouched.
#[tokio::test]
async fn a_seller_without_a_grant_writes_nothing_at_all() {
    let Some(db) = database("no_grant", true).await else {
        return;
    };
    grant(&db.pool, "other-seller", HOOK, false).await;
    let (id, born) = listing(&db.pool, SELLER).await;
    let moved = write(&db.pool, id, "price_pkn = 512").await;
    sqlx::query("delete from public.marketplace_user_listings where id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .expect("the listing is deleted");

    assert_eq!(
        counts(&db.pool).await,
        (0, 0),
        "another seller's grant is not this one's"
    );
    assert!(moved > born, "and the listing was changed all the same");
    let rows =
        sqlx::query_scalar::<_, i64>("select count(*) from public.marketplace_user_listings")
            .fetch_one(&db.pool)
            .await
            .expect("the listings");
    assert_eq!(rows, 0, "including the one just deleted");
}

/// A revoked grant is no grant: the seller's changes stop being logged, exactly as the
/// application's own log path decides it, and nothing is written back when it returns — 3.3 says
/// the log holds nothing from before the grant.
#[tokio::test]
async fn a_revoked_grant_writes_nothing() {
    let Some(db) = database("revoked", true).await else {
        return;
    };
    grant(&db.pool, SELLER, HOOK, true).await;
    let (id, _) = listing(&db.pool, SELLER).await;
    write(&db.pool, id, "quantity_available = 9").await;
    sqlx::query("delete from public.marketplace_user_listings where id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .expect("the listing is deleted");
    assert_eq!(
        counts(&db.pool).await,
        (0, 0),
        "no event for a seller with no live grant"
    );

    // The same seller with a live grant after it: from that write on every change is an
    // event, and 1.2 counts the birth of a listing as one of them. The changes made while
    // the grant was revoked stay unwritten.
    grant(&db.pool, SELLER, HOOK, false).await;
    let (fresh, born) = listing(&db.pool, SELLER).await;
    let moved = write(&db.pool, fresh, "quantity_available = 4").await;
    assert_eq!(
        counts(&db.pool).await,
        (2, 2),
        "one event for the new listing and one for its change, each queued once"
    );
    let silent: Vec<String> = for_listing(&db.pool, id)
        .await
        .into_iter()
        .map(|event| event.key)
        .collect();
    assert_eq!(
        silent,
        Vec::<String>::new(),
        "what happened under the revoked grant is not written back"
    );
    let logged: Vec<String> = for_listing(&db.pool, fresh)
        .await
        .into_iter()
        .map(|event| event.key)
        .collect();
    assert_eq!(
        logged,
        vec![
            format!("listing:{fresh}:{born}"),
            format!("listing:{fresh}:{moved}")
        ],
        "the create and the change, in the order they happened"
    );
}

/// Every unrevoked grant of the seller with a webhook URL gets the event, once each; one
/// without a URL keeps the event in the log and queues nothing.
#[tokio::test]
async fn two_grants_queue_two_deliveries_of_one_event() {
    let Some(db) = database("grants", true).await else {
        return;
    };
    grant(&db.pool, SELLER, "https://one.example.com/hook", false).await;
    grant(&db.pool, SELLER, "https://two.example.com/hook", false).await;
    grant(&db.pool, SELLER, "", false).await;
    let (id, _) = listing(&db.pool, SELLER).await;
    assert_eq!(
        counts(&db.pool).await,
        (1, 2),
        "one event, one delivery per endpoint"
    );

    write(&db.pool, id, "quantity_available = 3").await;
    assert_eq!(
        counts(&db.pool).await,
        (2, 4),
        "and the same again for the next change"
    );

    sqlx::query("delete from public.marketplace_user_listings where id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .expect("the listing is deleted");
    assert_eq!(counts(&db.pool).await, (3, 6), "a destroy reaches them too");

    let keys: Vec<String> = events(&db.pool)
        .await
        .into_iter()
        .map(|event| event.key)
        .collect();
    let unique: BTreeSet<&String> = keys.iter().collect();
    assert_eq!(unique.len(), keys.len(), "one key per event: {keys:?}");
}

/// The outbox still logs a listing event for one release. While the trigger is on the table that
/// insert writes nothing at all — the test for the trigger is inside the statement, so the two
/// paths never share a key and there is no order in which one of them could add a second event of
/// a change the trigger wrote.
#[tokio::test]
async fn the_legacy_log_writes_nothing_while_the_trigger_exists() {
    let Some((db, id, revision)) = connected("legacy_after").await else {
        return;
    };
    let queued = seller_api::log_listing_change(&db.pool, 77, &payload(id), 1_770_000_000_000)
        .await
        .expect("the legacy path runs");
    assert_eq!(queued, 0, "the insert stops at the trigger");
    assert_eq!(
        legacy_rows(&db.pool).await,
        0,
        "and the log holds no row of its keys"
    );
    assert_eq!(
        counts(&db.pool).await,
        (1, 1),
        "only the create the trigger wrote is in the log"
    );
    let keys: Vec<String> = events(&db.pool)
        .await
        .into_iter()
        .map(|event| event.key)
        .collect();
    assert_eq!(
        keys,
        vec![format!("listing:{id}:{revision}")],
        "the old key `listing:77` never appears once the trigger is on"
    );

    // The outbox row of a later change, drained after the trigger wrote that change: the same
    // nothing, and still one event per change.
    let later = write(&db.pool, id, "quantity_available = 6").await;
    let queued = seller_api::log_listing_change(&db.pool, 78, &payload(id), 1_770_000_000_000)
        .await
        .expect("the legacy path runs");
    assert_eq!(queued, 0);
    assert_eq!(
        legacy_rows(&db.pool).await,
        0,
        "and no row of the log came from it, for a change the trigger wrote"
    );
    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 2);
    assert_eq!(logged[1].key, format!("listing:{id}:{later}"));
    assert_eq!(counts(&db.pool).await, (2, 2));
}

/// Before the trigger exists the old path is the only writer of listing events, and its key is the
/// outbox row: two waiting changes of one listing are two events, not one. Once 179 runs the same
/// calls add nothing, and the next change is the trigger's own event on the change number.
#[tokio::test]
async fn the_old_path_writes_until_the_trigger_takes_over() {
    let Some(db) = database("legacy_switch", false).await else {
        return;
    };
    grant(&db.pool, SELLER, HOOK, false).await;
    let (id, _) = listing(&db.pool, SELLER).await;

    for outbox in [77, 78] {
        let added =
            seller_api::log_listing_change(&db.pool, outbox, &payload(id), 1_770_000_000_000)
                .await
                .unwrap_or_else(|error| panic!("the old path on outbox row {outbox}: {error}"));
        assert_eq!(added, 1, "each waiting change queues its own delivery");
    }
    let keys: Vec<String> = events(&db.pool)
        .await
        .into_iter()
        .map(|event| event.key)
        .collect();
    assert_eq!(
        keys,
        vec!["listing:77", "listing:78"],
        "two waiting changes of one listing are two events"
    );
    assert_eq!(counts(&db.pool).await, (2, 2));

    apply(&db.pool, MIGRATION).await;
    for outbox in [77, 79] {
        let added =
            seller_api::log_listing_change(&db.pool, outbox, &payload(id), 1_770_000_000_000)
                .await
                .unwrap_or_else(|error| panic!("the old path after the switch: {error}"));
        assert_eq!(added, 0, "the same call now writes nothing, new row or old");
    }
    let (after, born) = listing(&db.pool, SELLER).await;
    let keys: Vec<String> = events(&db.pool)
        .await
        .into_iter()
        .map(|event| event.key)
        .collect();
    assert_eq!(
        keys,
        vec![
            "listing:77".to_string(),
            "listing:78".to_string(),
            format!("listing:{after}:{born}")
        ],
        "the two of the old path, and one event the trigger wrote"
    );
    assert_eq!(counts(&db.pool).await, (3, 3));
}

/// 179 makes the switch exact. It takes the listing table in `share row exclusive` mode, so no
/// change can commit while it looks, and it refuses while a `listing.changed` row still waits in
/// the outbox: that change is one the old path was going to log and the trigger never saw, so
/// applying the file around it would drop the event. The operator runs it again once the worker has
/// drained the row.
#[tokio::test]
async fn the_trigger_file_waits_for_the_outbox_to_drain() {
    let Some(db) = database("outbox_gate", false).await else {
        return;
    };
    grant(&db.pool, SELLER, HOOK, false).await;
    let (id, _) = listing(&db.pool, SELLER).await;
    assert_eq!(
        counts(&db.pool).await,
        (0, 0),
        "with no trigger an insert of a listing writes no event"
    );
    let waiting = sqlx::query_scalar::<_, i64>(
        "insert into public.marketplace_outbox \
           (event_type, aggregate_id, payload, idempotency_key) \
         values ('listing.changed', $1, '{}'::jsonb, 'listing.changed:gate') returning id",
    )
    .bind(id.to_string())
    .fetch_one(&db.pool)
    .await
    .expect("an outbox row waits");

    let said = refuses(&db.pool, MIGRATION, "unprocessed listing.changed").await;
    assert!(
        said.contains("again"),
        "and it says to run it again: {said}"
    );
    assert_eq!(
        objects(&db.pool).await,
        (0, 0),
        "a refusal leaves nothing half-applied"
    );

    sqlx::query("update public.marketplace_outbox set processed_at = now() where id = $1")
        .bind(waiting)
        .execute(&db.pool)
        .await
        .expect("the worker drained the row");
    apply(&db.pool, MIGRATION).await;
    assert_eq!(
        objects(&db.pool).await,
        (1, 1),
        "drained, the same run applies"
    );

    let moved = write(&db.pool, id, "quantity_available = 3").await;
    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 1, "and the next change is one event");
    assert_eq!(logged[0].key, format!("listing:{id}:{moved}"));
    assert_eq!(counts(&db.pool).await, (1, 1));
}

/// The gate names what it waits for. A refusal the operator has to act on has to say which rows
/// stand in the way — how many there are and the first of them by their outbox id and their claim
/// count — because a row that reached the ceiling of 8 attempts is never claimed again and the
/// worker will therefore never drain it by itself: its `attempts` go back to 0, the event is written
/// on the next pass, and the file runs again. The file skips no row and logs none itself.
#[tokio::test]
async fn the_outbox_refusal_names_the_rows_it_waits_for() {
    let Some(db) = database("gate_names", false).await else {
        return;
    };
    grant(&db.pool, SELLER, HOOK, false).await;
    let (id, _) = listing(&db.pool, SELLER).await;
    let mut waiting = Vec::new();
    for (key, attempts) in [("first", 0), ("dead", 8)] {
        let id = sqlx::query_scalar::<_, i64>(
            "insert into public.marketplace_outbox \
               (event_type, aggregate_id, payload, idempotency_key, attempts) \
             values ('listing.changed', $1, '{}'::jsonb, $2, $3) returning id",
        )
        .bind(id.to_string())
        .bind(format!("listing.changed:{key}"))
        .bind(attempts)
        .fetch_one(&db.pool)
        .await
        .expect("a row waits in the outbox");
        waiting.push(id);
    }

    let said = refuses(&db.pool, MIGRATION, "2 unprocessed listing.changed rows").await;
    let named = waiting
        .iter()
        .zip([0, 8])
        .map(|(id, attempts)| format!("{id} (attempts {attempts})"))
        .collect::<Vec<_>>();
    for row in named {
        assert!(said.contains(&row), "the refusal names {row}: {said}");
    }
    assert!(
        said.contains("attempts to 0"),
        "and says what to do with a row the worker will not claim again: {said}"
    );
    assert_eq!(
        objects(&db.pool).await,
        (0, 0),
        "a refusal that names rows still applies nothing"
    );
}

/// 179 also refuses before 178: without the position column an event has nothing to order by, and
/// a reader of a log written at no position cannot be told where to start again.
#[tokio::test]
async fn the_trigger_file_refuses_before_the_position_file() {
    let Some(db) = build(
        "no_position",
        &[LISTINGS_SQL, OUTBOX_SQL, GRANTS_SQL, REVISION_SQL],
    )
    .await
    else {
        return;
    };
    grant(&db.pool, SELLER, HOOK, false).await;
    let (id, _) = listing(&db.pool, SELLER).await;
    assert!(
        !has_column(&db.pool, "public.seller_api_events", "transaction").await,
        "178 has not run"
    );
    refuses(
        &db.pool,
        MIGRATION,
        "scripts/sql/178_seller_event_position.sql first",
    )
    .await;

    // With 178 applied after it, the same run goes through and writes a positioned event.
    apply(&db.pool, POSITION_SQL).await;
    apply(&db.pool, MIGRATION).await;
    let moved = write(&db.pool, id, "quantity_available = 4").await;
    let logged = for_listing(&db.pool, id).await;
    assert_eq!(
        logged.len(),
        1,
        "the create before the trigger was never logged, this one is"
    );
    assert_eq!(logged[0].key, format!("listing:{id}:{moved}"));
    assert!(!logged[0].transaction.is_empty(), "and it holds a position");
}

/// 179 refuses when 171 is not really in place. This trigger follows a change number, so a schema
/// where no number ever moves is the one case a silent log is guaranteed and nothing else says so: an
/// update leaves the row's number where it was, this trigger never fires, and every listing write
/// still succeeds. A trigger disabled with `alter table … disable trigger` is as silent as one that
/// was never created, and it is still in `pg_trigger`, so both have to be refused. A delete draws its
/// number from 171's sequence, so a schema without that one cannot install the trigger either. Each
/// refusal applies nothing, and once 171 stands again the same run goes through.
#[tokio::test]
async fn the_trigger_file_refuses_without_the_change_numbers_of_171() {
    let Some(db) = database("no_revision_trigger", false).await else {
        return;
    };
    grant(&db.pool, SELLER, HOOK, false).await;
    let (id, _) = listing(&db.pool, SELLER).await;

    sqlx::raw_sql(
        "alter table public.marketplace_user_listings \
           disable trigger marketplace_user_listings_revision_trg",
    )
    .execute(&db.pool)
    .await
    .expect("171's trigger is disabled");
    let said = refuses(&db.pool, MIGRATION, "nothing moves a listing change number").await;
    assert!(
        said.contains("scripts/sql/171_listing_revision.sql first"),
        "and it names the file to run: {said}"
    );
    assert_eq!(
        objects(&db.pool).await,
        (0, 0),
        "a disabled trigger is refused before anything is created"
    );

    sqlx::raw_sql(
        "alter table public.marketplace_user_listings \
           enable trigger marketplace_user_listings_revision_trg",
    )
    .execute(&db.pool)
    .await
    .expect("171's trigger is enabled again");
    sqlx::raw_sql(
        "drop trigger marketplace_user_listings_revision_trg on public.marketplace_user_listings",
    )
    .execute(&db.pool)
    .await
    .expect("171's trigger is dropped");
    refuses(&db.pool, MIGRATION, "nothing moves a listing change number").await;

    // Its sequence too, which no column of 171 can stand in for. The default of the column is the
    // only other thing that names the sequence, and it goes with it.
    sqlx::raw_sql(
        "alter table public.marketplace_user_listings alter column revision drop default",
    )
    .execute(&db.pool)
    .await
    .expect("the column stops naming the sequence");
    sqlx::raw_sql("drop sequence public.marketplace_listing_revision_seq")
        .execute(&db.pool)
        .await
        .expect("171's sequence is dropped");
    refuses(&db.pool, MIGRATION, "no sequence to draw from").await;
    assert_eq!(
        objects(&db.pool).await,
        (0, 0),
        "and that refusal applied nothing either"
    );

    // 171 again, and the same run applies. Its guarded `add column` finds the column here and so
    // does not put the number default back, which this case had dropped along with the sequence;
    // the go-live order of 179 does not depend on that, but the fixture should stay 171's schema.
    apply(&db.pool, REVISION_SQL).await;
    sqlx::raw_sql(
        "alter table public.marketplace_user_listings \
           alter column revision set default nextval('public.marketplace_listing_revision_seq')",
    )
    .execute(&db.pool)
    .await
    .expect("the number default is back");
    apply(&db.pool, MIGRATION).await;
    let moved = write(&db.pool, id, "quantity_available = 4").await;
    let logged = for_listing(&db.pool, id).await;
    assert_eq!(
        logged.len(),
        1,
        "the writes before the trigger were never logged, this one is"
    );
    assert_eq!(logged[0].key, format!("listing:{id}:{moved}"));
    assert!(!logged[0].transaction.is_empty(), "and it holds a position");
}

/// Odd data is data a listing write has to survive: a null where the column allows one, an
/// empty string, a price of nothing, a price that is no number at all, a source id of every
/// shape, a row of no seller. None of it may fail the statement, and the event says what the
/// row holds.
#[tokio::test]
async fn odd_data_never_fails_the_write() {
    let Some(db) = database("odd", true).await else {
        return;
    };
    // The fixture closes what the live table only bounds: a price of nothing, and a status
    // outside the set.
    sqlx::raw_sql(
        "alter table public.marketplace_user_listings \
           drop constraint marketplace_user_listings_price_pkn_check; \
         alter table public.marketplace_user_listings \
           drop constraint marketplace_user_listings_status_check; \
         alter table public.marketplace_user_listings alter column card_name drop not null; \
         alter table public.marketplace_user_listings alter column location drop not null; \
         alter table public.marketplace_user_listings alter column source_listing_id drop not null",
    )
    .execute(&db.pool)
    .await
    .expect("the columns opened");
    grant(&db.pool, SELLER, HOOK, false).await;
    let (id, _) = listing(&db.pool, SELLER).await;

    for assignment in [
        "card_name = null, location = null, price_pkn = 0, status = 'paused'",
        "status = ''",
        "quantity_available = 0",
        "marketplace_game = ''",
        "source_listing_id = 'ct:'",
    ] {
        write(&db.pool, id, assignment).await;
    }
    let event = last_for(&db.pool, id).await;
    assert_eq!(
        event.says("source_listing_id"),
        "ct:",
        "the row's odd source id is kept as it stands"
    );
    assert_eq!(
        event.data()["ct_product_id"],
        Value::Null,
        "a prefix of nothing names no product"
    );

    write(&db.pool, id, "source_listing_id = null").await;
    let event = last_for(&db.pool, id).await;
    assert_eq!(event.data()["name"], "", "a null card name is no name");
    assert_eq!(event.data()["location"], "", "a null location is no shelf");
    assert_eq!(
        event.says("price_pkn"),
        "0",
        "a price of nothing is still a price"
    );
    assert_eq!(event.says("price_eur_cents"), "0");
    assert_eq!(event.says("quantity"), "0");
    assert_eq!(
        event.says("status"),
        "",
        "an empty status is what the row holds"
    );
    assert_eq!(
        event.says("game"),
        "pokemon",
        "a listing of no game is a Pokémon one"
    );
    assert_eq!(
        event.says("source_listing_id"),
        "",
        "a null source id is no source"
    );
    assert_eq!(event.says("foil_state"), "standard");
    assert_eq!(event.data()["deleted"], json!(false));
    assert_eq!(event.data()["ct_product_id"], Value::Null);
    let (events, deliveries) = counts(&db.pool).await;
    assert_eq!(events, 7, "every one of those changes is an event");
    assert_eq!(deliveries, events, "each with its one delivery");

    // A `numeric` that is not a finite number has no place in a json value: jsonb refuses NaN and
    // Infinity outright, so the body reads such a price as zero rather than failing the listing
    // write with it. The live check on the column lets all three through (`price_pkn >= 0 and
    // (price_pkn > 0 or status <> 'active')`), which is why this case drops it first.
    for assignment in [
        "price_pkn = 'NaN'::numeric",
        "price_pkn = 'Infinity'::numeric",
        "price_pkn = '-Infinity'::numeric",
    ] {
        let raised = write(&db.pool, id, assignment).await;
        assert!(raised > 0, "the row survived {assignment}");
        let event = last_for(&db.pool, id).await;
        assert_eq!(
            event.says("price_pkn"),
            "0",
            "and the event of {assignment} reads the price as zero"
        );
        assert_eq!(event.says("price_eur_cents"), "0");
    }
    // The row keeps what it was given: only the json body of an event cannot hold such a number.
    let stored = sqlx::query_scalar::<_, String>(
        "select price_pkn::text from public.marketplace_user_listings where id = $1",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .expect("the price the row holds");
    assert_eq!(stored, "-Infinity", "the last of the three is in the row");
    let (events, deliveries) = counts(&db.pool).await;
    assert_eq!(events, 10, "three more changes, three more events");
    assert_eq!(deliveries, events);
}

/// A listing row of no seller cannot be keyed, so the trigger writes nothing for it — and the
/// write of the row itself stands, as it does for a seller with no grant.
#[tokio::test]
async fn a_row_of_no_seller_is_written_and_never_logged() {
    let Some(db) = database("no_seller", true).await else {
        return;
    };
    grant(&db.pool, SELLER, HOOK, false).await;
    let (id, _) = listing(&db.pool, SELLER).await;

    let (orphan, _) = listing(&db.pool, "").await;
    let moved = write(&db.pool, orphan, "quantity_available = 7").await;
    assert!(moved > 0, "the row of nobody was written all the same");
    let mine = sqlx::query_scalar::<_, i64>(
        "select count(*) from public.seller_api_events where seller_uid = ''",
    )
    .fetch_one(&db.pool)
    .await
    .expect("the events of nobody");
    assert_eq!(mine, 0, "and nothing was logged for it");
    assert_eq!(
        counts(&db.pool).await,
        (1, 1),
        "the connected seller's own rows are untouched"
    );
    write(&db.pool, id, "quantity_available = 4").await;
    assert_eq!(counts(&db.pool).await, (2, 2));
}

/// The oldest event a reader can still reach, and whether a cursor sits below it (3.3). The wait
/// first: `oldest` names only rows below the horizon of what is finished, so a read taken before the
/// server has passed the transactions that wrote them names none. A case that wants the empty answer
/// calls `seller_api::event_horizon` itself.
async fn horizon(pool: &PgPool, cursor: &str, id: i64) -> (String, i64, bool) {
    settled(pool).await;
    let read = seller_api::event_horizon(pool, SELLER, cursor, id, false)
        .await
        .expect("the oldest event of the log");
    assert!(
        !read.foreign,
        "a cursor of this cluster is one the log was written by"
    );
    let (transaction, id) = read.oldest.expect("the log holds an event");
    (transaction, id, read.truncated)
}

/// A reader of the log is told the events of finished transactions and nothing else, and loses
/// nothing: while one session holds a listing write open a second one commits an event behind it,
/// and the reader is held at its cursor; once the first session ends, both come back in position
/// order. This is why the cursor is a pair and not the row id — an import that draws its ids over
/// minutes commits after a small edit whose id is above all of them, and a reader told to continue
/// from that id is never brought back to the import.
#[tokio::test]
async fn an_open_transaction_holds_its_events_back_and_loses_nothing() {
    let Some((db, id, _)) = connected("horizon").await else {
        return;
    };
    let logged = events(&db.pool).await;
    let (create, create_id) = (logged[0].transaction.clone(), logged[0].id);

    // Settled *before* the transaction opens: while it is open its own id is what holds the
    // horizon, so waiting then would wait for it and prove nothing.
    settled(&db.pool).await;
    let mut open = db.pool.begin().await.expect("the session that stays open");
    sqlx::query("update public.marketplace_user_listings set quantity_available = 5 where id = $1")
        .bind(id)
        .execute(&mut *open)
        .await
        .expect("a change that is not committed");
    let (other, _) = listing(&db.pool, SELLER).await;

    // The second listing's row is committed and there for a plain read to count: only the horizon
    // keeps it off the page.
    let stored = sqlx::query_scalar::<_, i64>(
        "select count(*) from public.seller_api_events where (transaction, id) > ($1::xid8, $2)",
    )
    .bind(&create)
    .bind(create_id)
    .fetch_one(&db.pool)
    .await
    .expect("the rows behind the cursor");
    assert_eq!(
        stored, 1,
        "one committed row waits behind the cursor and one is still in flight"
    );
    let (rows, more) = page(&db.pool, SELLER, (&create, create_id), 100).await;
    assert!(
        rows.is_empty(),
        "the reader is held at its cursor: {:?}",
        ids(&rows)
    );
    assert!(!more, "and is told nothing waits past it");

    open.commit().await.expect("the first session ends");
    // Now the held rows are the server's past, so the page has to bring them.
    settled(&db.pool).await;
    let (rows, more) = page(&db.pool, SELLER, (&create, create_id), 100).await;
    assert_eq!(
        rows.iter().map(about).collect::<Vec<_>>(),
        vec![id.to_string(), other.to_string()],
        "both events come back, the held one first: its transaction began before the other"
    );
    assert!(!more, "and none of them was lost on the way");
}

/// A row the horizon holds back is coming, not lost. One session holds a listing write open and
/// stands at the front of the server's horizon; a second session commits an event behind it. A
/// reader from the start is given neither row, so the log names no oldest event for it — and it is
/// not told `truncated`, because nothing it should have been given was taken away. When the first
/// session ends, both rows are reachable and the start of the log is named.
#[tokio::test]
async fn a_log_held_whole_back_has_no_oldest_event_and_truncates_nobody() {
    let Some(db) = database("horizon_held", true).await else {
        return;
    };
    grant(&db.pool, SELLER, HOOK, false).await;

    // Settled *before* the session opens: while it is open its own id is what holds the horizon.
    settled(&db.pool).await;
    let mut open = db.pool.begin().await.expect("the session that stays open");
    sqlx::query(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_name, price_pkn, \
           quantity_available, card_name) \
         values ('220962', $1, 'alice', 400, 1, 'Espurr')",
    )
    .bind(SELLER)
    .execute(&mut *open)
    .await
    .expect("a listing write that is not committed");
    listing(&db.pool, SELLER).await;

    let stored = sqlx::query_scalar::<_, i64>("select count(*) from public.seller_api_events")
        .fetch_one(&db.pool)
        .await
        .expect("the rows of the log");
    assert_eq!(
        stored, 1,
        "one event is committed and stands in the log, its writer behind it is still open"
    );
    // No wait before this read: the session above is what the horizon is holding back, and waiting
    // for it would wait for the case's own transaction.
    let held = seller_api::event_horizon(&db.pool, SELLER, "0", 0, false)
        .await
        .expect("the horizon of a held log");
    assert_eq!(
        held.oldest, None,
        "and neither row is below the horizon, so none of them is the oldest"
    );
    assert!(
        !held.truncated,
        "a reader from the start has been given nothing it should have been given, and lost nothing"
    );
    let (rows, more) = page(&db.pool, SELLER, ("0", 0), 100).await;
    assert!(
        rows.is_empty() && !more,
        "the read stays where it stands: {:?}",
        ids(&rows)
    );

    open.commit().await.expect("the first session ends");
    settled(&db.pool).await;
    let given = seller_api::event_horizon(&db.pool, SELLER, "0", 0, false)
        .await
        .expect("the horizon once both are finished");
    assert!(
        given.oldest.is_some(),
        "the log names the oldest row a reader can reach"
    );
    assert!(
        given.truncated,
        "and a cursor below it is told the log does not start where it stands"
    );
    let (rows, more) = page(&db.pool, SELLER, ("0", 0), 100).await;
    assert_eq!(ids(&rows).len(), 2, "both creates are readable now");
    assert!(!more, "and nothing waits behind them");
}

/// The log is read in transaction order and not in id order: a transaction that drew its number
/// first can write its event row last, and the reader still places it first. Two sessions, the
/// older one holding the higher id.
#[tokio::test]
async fn the_log_is_read_in_transaction_order_and_not_by_id() {
    let Some((db, id, _)) = connected("tx_order").await else {
        return;
    };
    let (other, _) = listing(&db.pool, SELLER).await;
    let mut older = db.pool.begin().await.expect("the older transaction");
    // A column the trigger does not watch: this transaction holds a number of its own and has
    // written no event, so the two event rows are drawn in the other order.
    sqlx::query(
        "update public.marketplace_user_listings set seller_comment = 'a note' where id = $1",
    )
    .bind(id)
    .execute(&mut *older)
    .await
    .expect("a write that is no change");
    write(&db.pool, other, "price_pkn = 900").await;
    sqlx::query("update public.marketplace_user_listings set quantity_available = 4 where id = $1")
        .bind(id)
        .execute(&mut *older)
        .await
        .expect("the watched change of the older transaction");
    older.commit().await.expect("the older transaction ends");

    settled(&db.pool).await;
    let (rows, more) = page(&db.pool, SELLER, ("0", 0), 100).await;
    assert!(!more, "the whole log fits in one page");
    let last = rows.len();
    assert!(last >= 4, "two creates and two changes: {last} rows");
    let (first, second) = (&rows[last - 2], &rows[last - 1]);
    assert_eq!(
        first.cause, "listing.update",
        "the watched change of the old transaction"
    );
    assert_eq!(about(first), id.to_string());
    assert_eq!(
        second.cause, "listing.update",
        "the price of the other listing"
    );
    assert_eq!(about(second), other.to_string());
    assert!(
        first.id > second.id,
        "the read-first event drew the higher id: a page ordered by id returns these two the other \
         way round"
    );
}

/// A position is ordered as the number it is and not as its text. The select list of the page makes
/// the *text* of the position an output column named `transaction`, and a bare name in `order by` is
/// the output column first: ordered that way a log reads 10, 100, 9, 99, the cursor is drawn from
/// what came back, and the rows a page skipped are never read again. Four rows written by hand at 9,
/// 10, 99 and 100, with ids in yet another order, tell the two readings apart.
#[tokio::test]
async fn a_position_is_ordered_as_a_number_and_not_as_text() {
    let Some(db) = database("tx_digits", false).await else {
        return;
    };
    // No trigger on this schema: these rows are what the case is about, not a listing change that
    // happens to leave one behind, and each carries a position of its own.
    for (position, id) in [("100", 400_i64), ("9", 700), ("99", 500), ("10", 600)] {
        sqlx::query(
            "insert into public.seller_api_events (id, seller_uid, event_id, cause, body, \
             transaction) values ($1, $2, $3, 'listing.update', '{}', $4::xid8)",
        )
        .bind(id)
        .bind(SELLER)
        .bind(format!("listing:text-order:{id}"))
        .bind(position)
        .execute(&db.pool)
        .await
        .unwrap_or_else(|error| panic!("the row at {position}: {error}"));
    }
    settled_past(&db.pool, "100").await;

    // Pages of one row, each read from the cursor the page before gave: the order the reader is left
    // believing is the order the pages came in, so a row no page handed over is a row it lost.
    let mut at = String::from("0");
    let mut id = 0;
    let mut seen: Vec<String> = Vec::new();
    let mut more = true;
    while more {
        let (rows, gone_on) = page(&db.pool, SELLER, (&at, id), 1).await;
        let want = seen.len() + 1;
        assert_eq!(rows.len(), 1, "page {want} of a log of four rows: {seen:?}");
        let row = rows.first().expect("the row of the page");
        seen.push(format!("{}:{}", row.transaction, row.id));
        at = row.transaction.clone();
        id = row.id;
        more = gone_on;
    }
    assert!(!more, "the last page said the log stops there: {seen:?}");
    assert_eq!(
        seen,
        ["9:700", "10:600", "99:500", "100:400"],
        "the pages came in numeric order; in text order they would be 10:600, 100:400, 9:700, \
         99:500, and this reader stops after the second of them"
    );

    let (oldest, oldest_id, truncated) = horizon(&db.pool, "0", 0).await;
    assert_eq!(
        (oldest.as_str(), oldest_id),
        ("9", 700),
        "and the oldest position the log holds is the lowest number, not the one text sorts first"
    );
    assert!(truncated, "a cursor at the start of the log is below it");
}

/// A cursor of the form this endpoint answered with before the pair existed — the whole number of
/// the last row read, as a JSON number or as text — keeps working: the number is resolved through
/// the row it names, and the read goes on from that row's position (3.3). A tool that stored
/// yesterday's number and a tool that stores today's pair are brought to the same next row.
#[tokio::test]
async fn a_whole_number_cursor_lands_on_the_row_it_names() {
    let Some((db, id, _)) = connected("number_cursor").await else {
        return;
    };
    write(&db.pool, id, "quantity_available = 2").await;
    let logged = events(&db.pool).await;
    let first = logged.first().expect("the create");
    let wanted: Vec<i64> = logged.iter().skip(1).map(|event| event.id).collect();

    let position = seller_api::event_position(&db.pool, SELLER, first.id)
        .await
        .expect("the lookup of a number")
        .expect("the row the number names is there");
    assert_eq!(
        position, first.transaction,
        "the number names a row, and the row holds the position it was written at"
    );
    settled(&db.pool).await;
    let (rows, more) = page(&db.pool, SELLER, (&position, first.id), 100).await;
    assert_eq!(
        ids(&rows),
        wanted,
        "the read goes on after the row the number named"
    );
    assert!(!more);

    // A cursor at the last row of the log reads nothing, and a number no row carries comes back as
    // nothing: that is where 3.3 starts a reader over.
    let last = logged.last().expect("an event");
    let (rows, more) = page(&db.pool, SELLER, (&last.transaction, last.id), 100).await;
    assert!(
        rows.is_empty() && !more,
        "the end of the log is a cursor like any other"
    );
    assert_eq!(
        seller_api::event_position(&db.pool, SELLER, last.id + 1_000)
            .await
            .expect("the lookup of a number the log does not hold"),
        None,
        "nothing names that row"
    );

    // `0` is the beginning, as no cursor is.
    settled(&db.pool).await;
    let (rows, _) = page(&db.pool, SELLER, ("0", 0), 100).await;
    assert_eq!(
        ids(&rows),
        logged.iter().map(|event| event.id).collect::<Vec<_>>(),
        "the whole log from the beginning"
    );
}

/// The retention takes old events, and a cursor can well point at one of them. That is what
/// `truncated` is for: it is the difference between a tool that has seen everything the log holds
/// and one whose history is gone, which sends it to a full read of `listings` and on from the cursor
/// of that answer (3.3). `oldest` names where the log does start, as information.
#[tokio::test]
async fn a_cursor_below_the_oldest_event_says_truncated() {
    let Some((db, id, _)) = connected("pruned").await else {
        return;
    };
    write(&db.pool, id, "quantity_available = 2").await;
    let logged = events(&db.pool).await;
    let (oldest, oldest_id) = (logged[0].transaction.clone(), logged[0].id);

    let (seen, seen_id, truncated) = horizon(&db.pool, &oldest, oldest_id).await;
    assert_eq!(
        (seen.as_str(), seen_id),
        (oldest.as_str(), oldest_id),
        "the row it names"
    );
    assert!(
        !truncated,
        "a cursor at the oldest event of the log has lost nothing"
    );
    let (_, _, fresh) = horizon(&db.pool, "0", 0).await;
    assert!(
        fresh,
        "a cursor below it is told the log does not reach that far"
    );

    // The prune takes that oldest row, its delivery with it.
    sqlx::query("delete from public.seller_api_events where id = $1")
        .bind(oldest_id)
        .execute(&db.pool)
        .await
        .expect("the retention takes the row");
    assert_eq!(
        seller_api::event_position(&db.pool, SELLER, oldest_id)
            .await
            .expect("the lookup of the pruned number"),
        None,
        "the row is gone, so an id cursor of it resolves to nothing"
    );
    let (kept, kept_id, truncated) = horizon(&db.pool, &oldest, oldest_id).await;
    assert_eq!(
        kept_id, logged[1].id,
        "the oldest row of the log is now the second one"
    );
    assert_eq!(kept, logged[1].transaction);
    assert!(
        truncated,
        "and the cursor of the row that was pruned is below it: history the reader cannot get"
    );
    settled(&db.pool).await;
    let (rows, _) = page(&db.pool, SELLER, ("0", 0), 100).await;
    assert_eq!(
        ids(&rows),
        vec![logged[1].id],
        "a read from the beginning returns what is left"
    );

    // An empty log has no oldest event to be below, and a cursor this server wrote has lost nothing.
    sqlx::query("delete from public.seller_api_events")
        .execute(&db.pool)
        .await
        .expect("the last row of the log");
    settled(&db.pool).await;
    let empty = seller_api::event_horizon(&db.pool, SELLER, "0", 0, false)
        .await
        .expect("the empty log");
    assert_eq!(empty.oldest, None, "there is no oldest event to name");
    assert!(
        !empty.truncated,
        "and nothing is reported as truncated when there is nothing to compare with"
    );
    assert!(
        !empty.foreign,
        "nor is the log foreign to a cursor this server wrote, empty or not"
    );
}

/// A cursor of another cluster. `pg_snapshot_xmax(pg_current_snapshot())` is the first transaction
/// id a running transaction of this one can be given, so a cursor at or above it was never written
/// here — it came from a restore, a clone, a failover — and every row it stood above is out of reach
/// whatever this log holds. The rule holds on an empty log too, where there is no oldest row to be
/// below and a reader would otherwise be told its history is intact. That test on its own is
/// `foreign`, which is what lets a reader of another cluster be sent to the beginning of this log
/// rather than stood at a cursor it can never be given an answer for.
#[tokio::test]
async fn a_cursor_above_what_this_server_runs_says_truncated() {
    let Some((db, id, _)) = connected("foreign_cursor").await else {
        return;
    };
    write(&db.pool, id, "quantity_available = 2").await;
    settled(&db.pool).await;

    // The largest position a transaction id can be: beyond every number this server has handed out
    // or can hand out, which is what the last id of a restored cluster stands at least as high as.
    let above = "18446744073709551615";

    let read = seller_api::event_horizon(&db.pool, SELLER, above, 900, false)
        .await
        .expect("the horizon of a foreign cursor");
    assert!(
        read.truncated,
        "the log holds events, and a cursor of another cluster is above all of them anyway"
    );
    assert!(
        read.foreign,
        "and it is the transaction of the cursor, not its place in this log, that says so"
    );
    assert!(
        read.oldest.is_some(),
        "the oldest row it names is this cluster's own, which that cursor never read"
    );

    // The same answer with nothing in the log: a restore that came with no rows is the case the
    // rule exists for, and a statement that stopped at the empty log would report it as a whole
    // history.
    sqlx::query("delete from public.seller_api_events")
        .execute(&db.pool)
        .await
        .expect("the last row of the log");
    settled(&db.pool).await;
    let empty = seller_api::event_horizon(&db.pool, SELLER, above, 900, false)
        .await
        .expect("the horizon of an empty log");
    assert_eq!(empty.oldest, None, "no row to name");
    assert!(empty.truncated, "and the cursor still comes from elsewhere");
    assert!(
        empty.foreign,
        "the very same test, with no row to compare it against"
    );
}

/// A full page is not the end of the log: `more` comes from fetching one row beyond the limit, so
/// 100 rows with one behind them say yes and 100 rows that are the whole log say no (3.2). The two
/// cases are one row apart, and a rule that reads a full page as "there is more" gets the second
/// one wrong — the reader would come back for nothing forever.
#[tokio::test]
async fn a_page_of_exactly_the_limit_says_whether_the_log_goes_on() {
    let Some(db) = database("more", true).await else {
        return;
    };
    grant(&db.pool, SELLER, HOOK, false).await;
    // One statement, 101 listings: 101 events of one transaction sharing one position, which is
    // the shape of a bulk reprice, and the `id` half of the cursor is what orders them.
    let born = sqlx::query_scalar::<_, i64>(
        "with rows as (insert into public.marketplace_user_listings \
           (card_id, seller_uid, card_name, price_pkn, quantity_available) \
         select '220962', $1, 'Espurr', 400, 1 from generate_series(1, 101) returning 1) \
         select count(*) from rows",
    )
    .bind(SELLER)
    .fetch_one(&db.pool)
    .await
    .unwrap_or_else(|error| panic!("101 listings at once: {error}"));
    assert_eq!(born, 101);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from public.seller_api_events")
            .fetch_one(&db.pool)
            .await
            .expect("the log"),
        101,
        "one event each"
    );

    // Every row of this case was written before the wait, and the pages below read nothing but
    // those rows, so one settling covers all three reads.
    settled(&db.pool).await;
    let (rows, more) = page(&db.pool, SELLER, ("0", 0), 100).await;
    assert_eq!(rows.len(), 100, "the default page");
    assert!(more, "with one row of the log behind it");
    let last = rows.last().expect("a row");
    let (rows, more) = page(&db.pool, SELLER, (&last.transaction, last.id), 100).await;
    assert_eq!(
        rows.len(),
        1,
        "and the next page holds the row that was left"
    );
    assert!(!more, "with nothing after it");

    // The case the rule is about: a full page that is the whole log.
    sqlx::query("delete from public.seller_api_events where id = (select min(id) from public.seller_api_events)")
        .execute(&db.pool)
        .await
        .expect("one row is taken by the retention");
    let (rows, more) = page(&db.pool, SELLER, ("0", 0), 100).await;
    assert_eq!(rows.len(), 100, "still a full page");
    assert!(
        !more,
        "and no row behind it: the count of the page is not the answer"
    );
}

/// The order of a page is the order the index of 178 holds, so reading one is a walk and not a sort:
/// an unqualified `order by transaction` named the text alias of the position, no index holds that
/// order, and the server sorted the whole log of the seller for every page it handed over. After
/// `analyze` of a log of a few thousand rows of one seller, the plan of the page statement holds no
/// `Sort` node.
#[tokio::test]
async fn a_page_reads_the_index_in_order_and_sorts_nothing() {
    let Some(db) = database("plan", false).await else {
        return;
    };
    // The shape the log has in production: one seller, a body the width of a real event, one position
    // per row. Which of them a page may see is the horizon's business and not this case's — what is
    // read here is how the statement plans.
    let written = sqlx::query(
        "insert into public.seller_api_events (seller_uid, event_id, cause, body, transaction) \
         select $1, 'listing:plan:' || i, 'listing.update', \
                json_build_object('id', 'listing:plan:' || i, 'cause', 'listing.update', \
                                  'object_class', 'Listing', 'object_id', i::text, 'mode', \
                                  'update', 'data', json_build_object('listing_id', i::text, \
                                                                      'revision', i, 'status', \
                                                                      'active', 'price_pkn', 400, \
                                                                      'quantity', 1))::text, \
                (i % 4000 + 1)::text::xid8 \
         from generate_series(1, 4000) as i",
    )
    .bind(SELLER)
    .execute(&db.pool)
    .await
    .unwrap_or_else(|error| panic!("a log of a few thousand rows: {error}"));
    assert_eq!(written.rows_affected(), 4_000, "one insert statement");
    sqlx::raw_sql("analyze public.seller_api_events")
        .execute(&db.pool)
        .await
        .unwrap_or_else(|error| panic!("the statistics of the log: {error}"));

    // The statement a page runs, prepared and explained here: what the order of a page is proved on
    // has to be the text `event_page` binds and not a copy of it. The values are a first page of 100
    // rows of the whole log, which is what a reader that stored nothing asks for.
    let mut conn = db
        .pool
        .acquire()
        .await
        .expect("a connection to plan the page on");
    let prepare = format!("prepare flow_page as {}", seller_api::EVENT_PAGE_SQL);
    sqlx::raw_sql(&prepare)
        .execute(&mut *conn)
        .await
        .unwrap_or_else(|error| panic!("the page statement prepares: {error}"));
    let plan = sqlx::query_scalar::<_, String>(&format!(
        "explain execute flow_page('{SELLER}', '0', 0, false, 100)"
    ))
    .fetch_all(&mut *conn)
    .await
    .expect("the plan of the page statement");
    let said = plan.join("\n");
    assert!(!plan.is_empty(), "explain brought back no plan");
    for line in &plan {
        assert!(
            !line.contains("Sort"),
            "a page of the log is read in the order the index holds it:\n{said}"
        );
    }
}

/// A delete is the last word about its listing whoever races it, in both orders of two sessions.
/// The row lock makes the second writer wait for the first, so the change number of the delete and
/// the event of it come after the other write: a tool is never left holding a row that is gone and
/// one that is on the shelf. Where the two could still be read out of order — a session that took
/// its transaction number earlier and then blocked — the delete keeps the higher change number, and
/// an event at or below what the consumer stored changes nothing (2.2).
#[tokio::test]
async fn a_delete_is_the_last_event_of_its_listing() {
    let Some(db) = database("delete_race", true).await else {
        return;
    };
    grant(&db.pool, SELLER, HOOK, false).await;
    let removal = "delete from public.marketplace_user_listings where id = $1";
    let change = "update public.marketplace_user_listings set quantity_available = 9 where id = $1";
    // Which of the two writes reaches the row first is the database's choice, and the
    // log differs between them: a delete that came first takes the row away, so the
    // update behind it touches no row and writes no event of its own.
    let races: [(&str, &str, &str, &[&str]); 2] = [
        (
            "the delete first",
            removal,
            change,
            &["listing.create", "listing.destroy"],
        ),
        (
            "the update first",
            change,
            removal,
            &["listing.create", "listing.update", "listing.destroy"],
        ),
    ];
    for (which, ahead, behind, expected) in races {
        let (id, born) = listing(&db.pool, SELLER).await;
        let mut first = db
            .pool
            .begin()
            .await
            .expect("the session that writes first");
        let mut second = db.pool.begin().await.expect("the session that races it");
        sqlx::query(ahead)
            .bind(id)
            .execute(&mut *first)
            .await
            .unwrap_or_else(|error| panic!("{which}: the first write: {error}"));
        // The racing write waits on the row the first session holds, so the database is what
        // orders the two events and not the schedule of this case.
        let (late, released) = {
            let late = async { sqlx::query(behind).bind(id).execute(&mut *second).await };
            let released = async { first.commit().await };
            tokio::join!(late, released)
        };
        released.expect("the first session commits");
        let late = late.unwrap_or_else(|error| panic!("{which}: the racing write: {error}"));
        second.commit().await.expect("the racing session ends");

        settled(&db.pool).await;
        let (rows, more) = page(&db.pool, SELLER, ("0", 0), 500).await;
        assert!(!more, "{which}: the log of one case is a short one");
        let mine: Vec<&seller_api::EventRow> = rows
            .iter()
            .filter(|row| about(row) == id.to_string())
            .collect();
        let causes: Vec<&str> = mine.iter().map(|row| row.cause.as_str()).collect();
        assert_eq!(
            causes,
            expected.to_vec(),
            "{which}: the causes this race leaves"
        );
        let last = mine
            .last()
            .expect("the last position this listing stands at");
        assert_eq!(
            last.cause, "listing.destroy",
            "{which}: the delete is read last"
        );
        assert_eq!(
            serde_json::from_str::<Value>(&last.body).expect("the body")["data"]["deleted"],
            json!(true),
            "{which}: and it says the row is gone"
        );
        let revisions: Vec<i64> = mine
            .iter()
            .map(|row| {
                serde_json::from_str::<Value>(&row.body).expect("the body")["data"]["revision"]
                    .as_i64()
                    .expect("a change number")
            })
            .collect();
        assert!(
            revisions.windows(2).all(|pair| pair[0] < pair[1]),
            "{which}: the change numbers rise in the order the reader gets them: {revisions:?}"
        );
        assert_eq!(revisions[0], born, "the number it was born with");
        if behind == change {
            assert_eq!(late.rows_affected(), 0, "{which}: the update lost the row");
        } else {
            assert_eq!(
                late.rows_affected(),
                1,
                "{which}: the delete had a row to take"
            );
        }
        assert_eq!(
            sqlx::query_scalar::<_, i64>("select count(*) from public.marketplace_user_listings")
                .fetch_one(&db.pool)
                .await
                .expect("the rows"),
            0,
            "{which}: the row is gone, whichever write got there first"
        );
    }
}

/// The file may be run again: on an applied schema it leaves one trigger, one function, the
/// position column and its index, and the next change is still exactly one event.
#[tokio::test]
async fn the_migration_applied_twice_writes_one_event_per_change() {
    let Some((db, id, _)) = connected("twice").await else {
        return;
    };
    let before = counts(&db.pool).await;
    apply(&db.pool, MIGRATION).await;

    assert_eq!(
        objects(&db.pool).await,
        (1, 1),
        "one trigger and one function"
    );
    assert!(
        has_column(&db.pool, "public.seller_api_events", "transaction").await,
        "the position column stays"
    );
    assert!(has_index(&db.pool).await, "and its index");
    assert_eq!(
        counts(&db.pool).await,
        before,
        "a second run logged nothing new"
    );

    let moved = write(&db.pool, id, "quantity_available = 5").await;
    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 2, "and the next change is one event");
    assert_eq!(logged[1].key, format!("listing:{id}:{moved}"));
    assert_eq!(
        counts(&db.pool).await,
        (before.0 + 1, before.1 + 1),
        "queued once"
    );
}

/// What the migration put in the schema, counted: the trigger and the function.
async fn objects(pool: &PgPool) -> (i64, i64) {
    sqlx::query_as::<_, (i64, i64)>(
        "select (select count(*) from pg_trigger t join pg_class c on c.oid = t.tgrelid \
                 where c.oid = 'public.marketplace_user_listings'::regclass and not t.tgisinternal \
                   and t.tgname = 'marketplace_user_listings_event_trg'), \
                (select count(*) from pg_proc where proname = 'marketplace_listing_event_log')",
    )
    .fetch_one(pool)
    .await
    .expect("the objects of the migration")
}

async fn has_column(pool: &PgPool, table: &str, column: &str) -> bool {
    sqlx::query_scalar(
        "select exists (select 1 from pg_attribute \
         where attrelid = $1::regclass and attname = $2 and not attisdropped)",
    )
    .bind(table)
    .bind(column)
    .fetch_one(pool)
    .await
    .expect("a column of the table")
}

async fn has_index(pool: &PgPool) -> bool {
    sqlx::query_scalar("select to_regclass('public.seller_api_events_seller_tx_idx') is not null")
        .fetch_one(pool)
        .await
        .expect("the index")
}

/// 179's revert takes the trigger and its function back and leaves the position column, its index,
/// the event log and the change numbers alone: the reader keeps paging the same log, and the old
/// path writes listing events again, on a key 179 cannot collide with. 178's revert refuses while
/// that trigger is on, and the two files then run again in their go-live order.
#[tokio::test]
async fn the_revert_stops_the_events_and_the_migration_runs_again() {
    let Some((db, id, _)) = connected("revert").await else {
        return;
    };
    let kept = counts(&db.pool).await;
    let (oldest, oldest_id) = sqlx::query_as::<_, (String, i64)>(
        "select e.transaction::text, e.id from public.seller_api_events e where e.seller_uid = $1 \
         order by e.transaction, e.id limit 1",
    )
    .bind(SELLER)
    .fetch_one(&db.pool)
    .await
    .expect("the position of the oldest event");

    refuses(
        &db.pool,
        POSITION_REVERT,
        "179_seller_event_trigger.sql is applied",
    )
    .await;
    assert!(
        has_column(&db.pool, "public.seller_api_events", "transaction").await,
        "and 178's column is still there: a refusal applies nothing"
    );

    apply(&db.pool, REVERT).await;
    assert_eq!(
        objects(&db.pool).await,
        (0, 0),
        "the trigger and the function are gone"
    );
    assert!(
        has_column(&db.pool, "public.seller_api_events", "transaction").await,
        "the position column stays: 178 is a file of its own"
    );
    assert!(has_index(&db.pool).await, "and its index with it");
    assert_eq!(
        counts(&db.pool).await,
        kept,
        "the events written before the revert stay, with their deliveries"
    );

    // A change of the listing takes its number and writes no event of its own; the old path
    // logs one, and that row is written at a position too, so the reader still pages it.
    let moved = write(&db.pool, id, "quantity_available = 6").await;
    assert!(moved > 0, "the change number of 171 still moves");
    assert_eq!(
        counts(&db.pool).await,
        kept,
        "and nothing was logged for the change itself"
    );
    let queued = seller_api::log_listing_change(&db.pool, 91, &payload(id), 1_770_000_000_000)
        .await
        .expect("the old path runs again");
    assert_eq!(queued, 1, "on its outbox key");
    settled(&db.pool).await;
    let (rows, more) = page(&db.pool, SELLER, (&oldest, oldest_id), 100).await;
    assert_eq!(
        rows.iter()
            .map(|row| row.cause.as_str())
            .collect::<Vec<_>>(),
        vec!["listing.update"],
        "the reader of that cursor finds the new one, and only it"
    );
    assert!(!more, "and it is the last of the log");
    assert_ne!(
        rows[0].transaction, oldest,
        "an event the column default placed at its own transaction"
    );

    // 178's own revert, now that no trigger writes at a position.
    apply(&db.pool, POSITION_REVERT).await;
    assert!(
        !has_column(&db.pool, "public.seller_api_events", "transaction").await,
        "the position column is gone"
    );
    assert!(!has_index(&db.pool).await, "and the index with it");
    assert_eq!(
        counts(&db.pool).await,
        (kept.0 + 1, kept.1 + 1),
        "the event rows themselves stayed"
    );

    // And the two files run again, in the order the release goes out: position, application,
    // trigger.
    apply(&db.pool, POSITION_SQL).await;
    apply(&db.pool, MIGRATION).await;
    assert_eq!(
        objects(&db.pool).await,
        (1, 1),
        "the trigger is back after both reverts"
    );
    let again = write(&db.pool, id, "quantity_available = 7").await;
    let logged = for_listing(&db.pool, id).await;
    assert_eq!(
        logged.last().expect("an event").key,
        format!("listing:{id}:{again}"),
        "and the next change is the trigger's once more"
    );
    assert!(
        !logged.last().expect("an event").transaction.is_empty(),
        "at a position again"
    );
}
