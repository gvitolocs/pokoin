//! A changed product link reaches the seller's tools: `scripts/sql/181_cardtrader_link_trigger.sql`
//! raises the change number of a listing when a write of `marketplace_cardtrader_product_links`
//! changes the product *that listing's event would carry*, and
//! `scripts/sql/180_listing_revision_floor.sql` keeps that listing's next change above the number
//! raised. 179's trigger sees the number move and writes the event and its deliveries; nothing here
//! writes an event of its own.
//!
//! On a real Postgres, because which link writes are changes of a listing is the database's decision.
//! The statements are the ones the writers run — the group-leave trio of
//! `crates/commerce/src/listing_sync.rs`, the link upsert of `crates/external/src/cardtrader/sync.rs`
//! — so the cases say what those paths do to the log, not what a hand-written statement does.
//!
//! ```text
//! docker run -d --rm --name pokoin-link-trigger-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55496:5432 --tmpfs /var/lib/postgresql/data postgres:19-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55496/postgres \
//!   cargo test -p pokoin-commerce --test listing_link_trigger_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the tests are skipped. Each runs in a database of its own,
//! created as `flow_link_trigger_<case>` beside the one the variable names and dropped first when an
//! earlier run left one, so no case waits for another and none can read another's rows or schema. The
//! databases are left behind on purpose, to be read after a red run.
//!
//! The listings and product links come from `tests/sql/flow_listings.sql`, the event log from 115 and
//! 096, the change numbers from 171, the position from 178, the event trigger from 179, and the rule
//! under test from the migration and revert files themselves, read from `scripts/` rather than copied
//! here. The cases that change the schema say so in their own words — the odd-data case opens a
//! `not null`, the two guard cases drop 089's one-link-per-listing key, disable a trigger or write a
//! stub function, and put it back — and only they may. Every other case, the two-session lock-order
//! case included, runs on the schema exactly as the migrations leave it.

use pokoin_commerce::listing_sync::{DROP_LEFT_LINK_SQL, HAND_OVER_LINK_SQL, LEAVE_GROUP_SQL};
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use uuid::Uuid;

const LISTINGS_SQL: &str = include_str!("sql/flow_listings.sql");
const OUTBOX_SQL: &str = include_str!("../../../../scripts/sql/096_marketplace_outbox.sql");
const GRANTS_SQL: &str = include_str!("../../../../scripts/sql/115_seller_api_grants.sql");
const REVISION_SQL: &str = include_str!("../../../../scripts/sql/171_listing_revision.sql");
const POSITION_SQL: &str = include_str!("../../../../scripts/sql/178_seller_event_position.sql");
const EVENT_SQL: &str = include_str!("../../../../scripts/sql/179_seller_event_trigger.sql");
const FLOOR: &str = include_str!("../../../../scripts/sql/180_listing_revision_floor.sql");
const FLOOR_REVERT: &str =
    include_str!("../../../../scripts/sql-reverts/180_listing_revision_floor.revert.sql");
const MIGRATION: &str = include_str!("../../../../scripts/sql/181_cardtrader_link_trigger.sql");
const REVERT: &str =
    include_str!("../../../../scripts/sql-reverts/181_cardtrader_link_trigger.revert.sql");
/// 199, the newest file that names the grants table: what it adds is read of every grant, a
/// hand-made one included, so a schema without it answers no token at all.
const TOOL_SQL: &str = include_str!("../../../../scripts/sql/199_tool_sign_ins.sql");

const SELLER: &str = "seller-1";
const OTHER: &str = "seller-2";
const HOOK: &str = "https://hooks.example.com/listening";

/// A product of the shape CardTrader hands out: plain digits, no leading zero.
const PRODUCT: &str = "445566";
/// Another product of the same seller, for the statements that move a listing about.
const SECOND: &str = "778899";
/// A third product, for the cases that need a link row of their own while the two above are spent.
const THIRD: &str = "223344";
/// The product as a listing's `source_listing_id` names it.
const PREFIX: &str = "ct:445566";
/// The other product, likewise.
const OTHER_PREFIX: &str = "ct:778899";

/// The read of a product a listing's event names, as 179's body writes it: the `ct:` prefix of the
/// source id and otherwise the link row, each trimmed of the same six whitespace characters and each
/// only when it is 1 to 20 digits and not all zeros. `ct_product_digits` is that rule in one function,
/// and `the_digits_rule_of_181_is_the_rule_179_reads_by` proves the two agree: 179 is on main and
/// live, so it keeps its own copy of the text and nothing here may drift from it.
const READ_179: &str = "case \
    when btrim($1, E' \\t\\n\\r\\f\\x0B') ~ '^[0-9]{1,20}$' \
         and trim(leading '0' from btrim($1, E' \\t\\n\\r\\f\\x0B')) <> '' \
      then btrim($1, E' \\t\\n\\r\\f\\x0B') end";

struct Db {
    pool: PgPool,
}

/// The files every case starts from, 181 included unless the case is about applying it.
const SCHEMA: [&str; 7] = [
    LISTINGS_SQL,
    OUTBOX_SQL,
    GRANTS_SQL,
    REVISION_SQL,
    POSITION_SQL,
    EVENT_SQL,
    TOOL_SQL,
];

/// A throwaway database with these files applied in order, as the operator runs them.
async fn build(case: &str, files: &[&str]) -> Option<Db> {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return None;
    };
    let name = format!("flow_link_trigger_{case}");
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

/// A database with the rule under test already applied, in its go-live order.
async fn database(case: &str) -> Option<Db> {
    let mut files = Vec::with_capacity(SCHEMA.len() + 2);
    files.extend_from_slice(&SCHEMA);
    files.push(FLOOR);
    files.push(MIGRATION);
    build(case, &files).await
}

/// One file of SQL, statements and all, as the operator runs it.
async fn apply(pool: &PgPool, sql: &str) {
    sqlx::raw_sql(sql)
        .execute(pool)
        .await
        .unwrap_or_else(|error| panic!("the sql file runs: {error}"));
}

/// One file of SQL that has to refuse, and say why in these words. A file opens with `begin` and goes
/// over as one simple query, so a refusal leaves that transaction aborted: the run takes a connection
/// of its own and sends `rollback` on it before it returns to the pool.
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

/// A live grant of `seller` with a webhook URL, so every event the rule raises is queued too.
async fn grant(pool: &PgPool, seller: &str) {
    sqlx::query(
        "insert into public.seller_api_grants \
           (seller_uid, client, scope, token_hash, token_prefix, shared_secret, webhook_url, \
            revoked_at) \
         values ($1, 'card-rails', 'seller:stock', $2, 'pkn_test', '{}'::jsonb, $3, null)",
    )
    .bind(seller)
    .bind(Uuid::new_v4().to_string())
    .bind(HOOK)
    .execute(pool)
    .await
    .unwrap_or_else(|error| panic!("a grant for {seller}: {error}"));
}

/// A new listing of `seller` with no `ct:` prefix, and the change number it was born with.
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

/// A listing whose `source_listing_id` names a product: the listing 179 reads the product from,
/// whatever a link row holds. Its birth and the write of the prefix are its own two events.
async fn prefixed(pool: &PgPool, seller: &str, source: &str) -> (Uuid, i64) {
    let (id, _) = listing(pool, seller).await;
    let held = sqlx::query_scalar::<_, i64>(
        "update public.marketplace_user_listings set source_listing_id = $2 where id = $1 \
         returning revision",
    )
    .bind(id)
    .bind(source)
    .fetch_one(pool)
    .await
    .unwrap_or_else(|error| panic!("a listing named {source}: {error}"));
    (id, held)
}

/// A database of a seller with a connected tool, one listing of no prefix, and a grant.
async fn connected(case: &str) -> Option<(Db, Uuid, i64)> {
    let db = database(case).await?;
    grant(&db.pool, SELLER).await;
    let (id, revision) = listing(&db.pool, SELLER).await;
    Some((db, id, revision))
}

/// The change number a listing holds now.
async fn revision(pool: &PgPool, id: Uuid) -> i64 {
    sqlx::query_scalar("select revision from public.marketplace_user_listings where id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap_or_else(|error| panic!("the number of {id}: {error}"))
}

/// A product link of `product` for the listing `id`, of `seller`: the statement an import runs.
async fn link_of(pool: &PgPool, seller: &str, product: &str, id: Uuid) {
    sqlx::query(
        "insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, \
           listing_id, origin) values ($1, $2, $3, 'import')",
    )
    .bind(seller)
    .bind(product)
    .bind(id)
    .execute(pool)
    .await
    .unwrap_or_else(|error| panic!("the link of {product} by {seller}: {error}"));
}

/// The same, of this case's seller.
async fn link(pool: &PgPool, product: &str, id: Uuid) {
    link_of(pool, SELLER, product, id).await;
}

/// The listing a product's link row names.
async fn linked(pool: &PgPool, product: &str) -> Option<Uuid> {
    sqlx::query_scalar(
        "select listing_id from public.marketplace_cardtrader_product_links \
         where seller_uid = $1 and ct_product_id = $2",
    )
    .bind(SELLER)
    .bind(product)
    .fetch_optional(pool)
    .await
    .expect("the link row")
}

/// The link row of one product taken away: the unlink of the seller's tools.
async fn unlink(pool: &PgPool, product: &str) {
    sqlx::query(
        "delete from public.marketplace_cardtrader_product_links \
         where seller_uid = $1 and ct_product_id = $2",
    )
    .bind(SELLER)
    .bind(product)
    .execute(pool)
    .await
    .unwrap_or_else(|error| panic!("the link of {product} is gone: {error}"));
}

/// The listing a product's row is moved onto, in one statement: `HAND_OVER_LINK_SQL` without a group.
async fn move_link(pool: &PgPool, product: &str, id: Uuid) {
    sqlx::query(
        "update public.marketplace_cardtrader_product_links set listing_id = $2, \
           updated_at = now() where seller_uid = $1 and ct_product_id = $3",
    )
    .bind(SELLER)
    .bind(id)
    .bind(product)
    .execute(pool)
    .await
    .unwrap_or_else(|error| panic!("the link of {product} moves: {error}"));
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

/// How many events the log holds.
async fn event_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("select count(*) from public.seller_api_events")
        .fetch_one(pool)
        .await
        .expect("the log")
}

/// One event of the log, as the table holds it.
struct Event {
    key: String,
    cause: String,
    body: Value,
}

impl Event {
    fn data(&self) -> &Value {
        &self.body["data"]
    }

    /// The product the event names, or nothing.
    fn product(&self) -> Option<String> {
        self.data()["ct_product_id"].as_str().map(str::to_string)
    }

    /// The change number the event is keyed on.
    fn revision(&self) -> i64 {
        self.data()["revision"].as_i64().expect("a change number")
    }
}

/// The events of one listing, in the order they were written.
async fn for_listing(pool: &PgPool, id: Uuid) -> Vec<Event> {
    let prefix = format!("listing:{id}:");
    let rows = sqlx::query_as::<_, (String, String, String)>(
        "select event_id, cause, body from public.seller_api_events where seller_uid = $1 \
         order by id",
    )
    .bind(SELLER)
    .fetch_all(pool)
    .await
    .expect("the event log");
    rows.into_iter()
        .filter(|(key, _, _)| key.starts_with(&prefix))
        .map(|(key, cause, body)| Event {
            key,
            cause,
            body: serde_json::from_str(&body).expect("the body of an event is json"),
        })
        .collect()
}

/// The last event of one listing.
async fn last_for(pool: &PgPool, id: Uuid) -> Event {
    for_listing(pool, id)
        .await
        .pop()
        .unwrap_or_else(|| panic!("no event of listing {id}"))
}

/// The products of a listing's events, oldest first: the story a consumer of that one listing reads.
async fn products(pool: &PgPool, id: Uuid) -> Vec<Option<String>> {
    for_listing(pool, id)
        .await
        .iter()
        .map(Event::product)
        .collect()
}

/// The change numbers of a listing's events, oldest first.
async fn numbers(pool: &PgPool, id: Uuid) -> Vec<i64> {
    for_listing(pool, id)
        .await
        .iter()
        .map(Event::revision)
        .collect()
}

/// 181's digits rule, read for one value: the product it names, or nothing.
async fn digits(pool: &PgPool, value: Option<&str>) -> Option<String> {
    sqlx::query_scalar("select public.ct_product_digits($1)")
        .bind(value)
        .fetch_one(pool)
        .await
        .expect("the product a value names")
}

/// What the migration put in the schema: the three triggers on the link table, the trigger function,
/// and the digits rule it calls — 179 keeps its own copy of that text, so this counts only these.
async fn objects(pool: &PgPool) -> i64 {
    sqlx::query_scalar(
        "select (select count(*) from pg_trigger t where t.tgrelid = \
                   'public.marketplace_cardtrader_product_links'::regclass \
                   and not t.tgisinternal \
                   and t.tgname like 'marketplace_cardtrader_product_links_bump_%') + \
                (select count(*) from pg_proc p where p.proname in \
                   ('marketplace_listing_link_bump', 'ct_product_digits'))",
    )
    .fetch_one(pool)
    .await
    .expect("the objects of the migration")
}

/// The migration's three triggers and its two functions, taken off the schema so a case can test what
/// its file refuses without them. Triggers first: they depend on the function.
async fn take_the_rule_off(pool: &PgPool) {
    for name in [
        "marketplace_cardtrader_product_links_bump_ins",
        "marketplace_cardtrader_product_links_bump_upd",
        "marketplace_cardtrader_product_links_bump_del",
    ] {
        sqlx::raw_sql(&format!(
            "drop trigger if exists {name} on public.marketplace_cardtrader_product_links"
        ))
        .execute(pool)
        .await
        .unwrap_or_else(|error| panic!("dropping {name}: {error}"));
    }
    sqlx::raw_sql(
        "drop function if exists public.marketplace_listing_link_bump(); \
         drop function if exists public.ct_product_digits(text)",
    )
    .execute(pool)
    .await
    .expect("the functions are gone");
}

/// 171's and 179's triggers, off the listing table and back on. A disabled one is refused as a
/// missing one, and the file says so.
async fn toggle(pool: &PgPool, trigger: &str, enabled: bool) {
    let how = if enabled { "enable" } else { "disable" };
    sqlx::raw_sql(&format!(
        "alter table public.marketplace_user_listings {how} trigger {trigger}"
    ))
    .execute(pool)
    .await
    .unwrap_or_else(|error| panic!("{how}s {trigger}: {error}"));
}

/// A listing with no prefix gets a link: the write changes what the listing's event would carry, so it
/// raises the listing's number and 179 writes one event — the first one that names the product.
#[tokio::test]
async fn a_link_for_a_listing_of_no_prefix_writes_one_event_of_the_product() {
    let Some((db, id, born)) = connected("arrives").await else {
        return;
    };
    assert_eq!(
        last_for(&db.pool, id).await.product(),
        None,
        "the event of the birth names no product"
    );

    link(&db.pool, PRODUCT, id).await;
    assert_eq!(linked(&db.pool, PRODUCT).await, Some(id));

    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 2, "the birth and this, and nothing else");
    let event = logged.last().expect("the event of the link");
    assert_eq!(event.cause, "listing.update", "179's word for it");
    assert_eq!(event.product().as_deref(), Some(PRODUCT));
    let moved = revision(&db.pool, id).await;
    assert!(moved > born, "the number moved: {born} then {moved}");
    assert_eq!(
        event.key,
        format!("listing:{id}:{moved}"),
        "and is keyed on it"
    );
    assert_eq!(
        event.data()["quantity"],
        json!(1),
        "the body is the row, which the link write left alone"
    );
    assert_eq!(
        counts(&db.pool).await,
        (2, 2),
        "one event and one delivery, as for any other change of the listing"
    );
}

/// A padded link is the same product, because the digits rule trims what 179 trims. And a link that
/// names no product is no change of the listing either way: the event said no product before the write
/// and says no product after it.
#[tokio::test]
async fn a_link_of_padded_digits_names_the_trimmed_product() {
    let Some((db, id, _)) = connected("padded").await else {
        return;
    };
    link(&db.pool, " 445566 ", id).await;
    assert_eq!(
        last_for(&db.pool, id).await.product().as_deref(),
        Some(PRODUCT),
        "the event says what the listing read would say"
    );

    let (loose, held) = listing(&db.pool, SELLER).await;
    let too_long = "5".repeat(21);
    for value in [
        "",
        " ",
        "nope",
        "0",
        "00",
        "000",
        "44x",
        "-4",
        "1e4",
        too_long.as_str(),
    ] {
        let before = counts(&db.pool).await;
        link(&db.pool, value, loose).await;
        unlink(&db.pool, value).await;
        assert_eq!(
            (revision(&db.pool, loose).await, counts(&db.pool).await),
            (held, before),
            "{value:?} names no product, so the write and its undo are silent"
        );
    }
}

/// The link goes: one event, and it names no product. A link row deleted under a listing of no prefix
/// is the unlink the seller's tools have to be able to see.
#[tokio::test]
async fn the_link_going_writes_one_event_of_no_product() {
    let Some((db, id, _)) = connected("goes").await else {
        return;
    };
    link(&db.pool, PRODUCT, id).await;
    let with_product = revision(&db.pool, id).await;
    let before = counts(&db.pool).await;

    unlink(&db.pool, PRODUCT).await;
    assert_eq!(linked(&db.pool, PRODUCT).await, None);

    let logged = for_listing(&db.pool, id).await;
    assert_eq!(logged.len(), 3, "birth, the link, the unlink");
    let event = logged.last().expect("the event of the unlink");
    assert_eq!(event.product(), None, "and it names no product");
    let after = revision(&db.pool, id).await;
    assert!(after > with_product, "{with_product} then {after}");
    assert_eq!(event.key, format!("listing:{id}:{after}"));
    assert_eq!(
        products(&db.pool, id).await,
        vec![None, Some(PRODUCT.into()), None],
        "and the log reads as the product arriving and going"
    );
    assert_eq!(counts(&db.pool).await, (before.0 + 1, before.1 + 1));
}

/// One statement moves the link row from listing A to listing B and neither names a product in its own
/// prefix: A's event loses the product and B's gains it, so that one statement raises both — and raises
/// each of them once, however many link rows it touched.
#[tokio::test]
async fn a_link_that_moves_between_two_listings_writes_one_event_each() {
    let Some(db) = database("moves").await else {
        return;
    };
    grant(&db.pool, SELLER).await;
    let (first, first_born) = listing(&db.pool, SELLER).await;
    let (second, second_born) = listing(&db.pool, SELLER).await;
    link(&db.pool, PRODUCT, first).await;
    let before = counts(&db.pool).await;

    move_link(&db.pool, PRODUCT, second).await;
    assert_eq!(linked(&db.pool, PRODUCT).await, Some(second));

    assert_eq!(
        products(&db.pool, first).await,
        vec![None, Some(PRODUCT.into()), None],
        "A lost the product, and says so"
    );
    assert_eq!(
        products(&db.pool, second).await,
        vec![None, Some(PRODUCT.into())],
        "and B gained it"
    );
    assert!(
        revision(&db.pool, first).await > first_born + 1,
        "A was raised by the link and again by the move"
    );
    assert!(revision(&db.pool, second).await > second_born);
    assert_eq!(
        counts(&db.pool).await.0 - before.0,
        2,
        "two events for the one statement, and no more"
    );
}

/// A listing whose own `ct:` prefix names a product is raised by no link write at all: 179's body
/// reads the prefix and never looks at the link row, so its event names that product whatever the row
/// holds. This is the narrowing of the rule — an import that writes a listing and then its link stays
/// one event, not two.
#[tokio::test]
async fn a_link_of_a_listing_whose_prefix_names_a_product_writes_nothing() {
    let Some(db) = database("prefixed").await else {
        return;
    };
    grant(&db.pool, SELLER).await;
    let (id, held) = prefixed(&db.pool, SELLER, PREFIX).await;
    // The listing the row moves to names the other product in its own prefix too, so it is as silent
    // about the link as the one the row leaves.
    let (other, other_held) = prefixed(&db.pool, SELLER, OTHER_PREFIX).await;
    let before = counts(&db.pool).await;
    assert_eq!(
        last_for(&db.pool, id).await.product().as_deref(),
        Some(PRODUCT),
        "the event of the prefix names the product"
    );

    // The same product as the prefix, another product, the row moved off this listing, the row gone:
    // none of them changes what this listing's event would carry.
    link(&db.pool, PRODUCT, id).await;
    sqlx::query(
        "update public.marketplace_cardtrader_product_links set ct_product_id = $2 \
         where seller_uid = $1 and ct_product_id = $3",
    )
    .bind(SELLER)
    .bind(SECOND)
    .bind(PRODUCT)
    .execute(&db.pool)
    .await
    .expect("the row names another product");
    move_link(&db.pool, SECOND, other).await;
    sqlx::query("delete from public.marketplace_cardtrader_product_links where seller_uid = $1")
        .bind(SELLER)
        .execute(&db.pool)
        .await
        .expect("and the row is gone");

    assert_eq!(revision(&db.pool, id).await, held, "the number it had");
    assert_eq!(
        revision(&db.pool, other).await,
        other_held,
        "and the number the row came to"
    );
    assert_eq!(counts(&db.pool).await, before, "and the log kept its rows");
    assert_eq!(
        last_for(&db.pool, id).await.product().as_deref(),
        Some(PRODUCT),
        "still the product of the prefix, with no link row left anywhere"
    );
}

/// The rule is read a second time on the locked listing row, not only in the filter that collects the
/// listings. Session A gives a listing a `ct:` prefix of its own and stays open; session B's link write
/// reaches the trigger with no committed prefix in view, so it takes that listing as one to raise and
/// stands waiting on the row. A commits, B finishes — and by then the listing's own event names the same
/// product it named before, so B writes no event and raises no number.
#[tokio::test]
async fn a_prefix_committed_while_the_trigger_waits_raises_nothing() {
    let Some((db, id, _)) = connected("prefix_race").await else {
        return;
    };

    // Session A, holding the listing row to the commit below. Its own change of a watched column is one
    // event, which is the number the listing is to keep.
    let mut label = db.pool.begin().await.expect("the session that labels");
    sqlx::query("update public.marketplace_user_listings set source_listing_id = $2 where id = $1")
        .bind(id)
        .bind(PREFIX)
        .execute(&mut *label)
        .await
        .expect("the prefix is written");

    let write = async {
        sqlx::query(
            "insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, \
               listing_id, origin) values ($1, $2, $3, 'import')",
        )
        .bind(SELLER)
        .bind(PRODUCT)
        .bind(id)
        .execute(&db.pool)
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
    };
    let commit = async {
        wait_for_a_lock(&db.pool).await;
        label
            .commit()
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    };
    let (write, committed) = tokio::join!(write, commit);
    write.expect("the link write finishes once the prefix is committed");
    committed.expect("the prefix commits");

    assert_eq!(
        products(&db.pool, id).await,
        vec![None, Some(PRODUCT.into())],
        "the birth and A's own change of the prefix, and nothing at all for the link write"
    );
    assert_eq!(
        revision(&db.pool, id).await,
        last_for(&db.pool, id).await.revision(),
        "and the number the listing holds is the one A's change took, not one raised for the link"
    );
    assert_eq!(
        linked(&db.pool, PRODUCT).await,
        Some(id),
        "the link row itself stands, it simply says nothing 179 would read"
    );
}

/// A link row whose listing does not move and whose product does not move is no change of the listing:
/// `last_seen_at` and the rest of the bookkeeping are written on every pass of the sync, and may not
/// make an event each time.
#[tokio::test]
async fn an_update_of_the_link_that_moves_nothing_named_writes_no_event() {
    let Some((db, id, born)) = connected("bookkeeping").await else {
        return;
    };
    link(&db.pool, PRODUCT, id).await;
    let raised = revision(&db.pool, id).await;
    assert!(raised > born, "the link itself was a change");
    let before = counts(&db.pool).await;

    for assignment in [
        "last_seen_at = now() + interval '1 hour'",
        "last_ct_quantity = 7",
        "missing_from_ct = true",
        "origin = 'push'",
        "blueprint_id = 'bp-1'",
        "unresolved_reason = 'no blueprint'",
        "updated_at = now()",
        "seller_uid = seller_uid",
    ] {
        sqlx::query(&format!(
            "update public.marketplace_cardtrader_product_links set {assignment} \
             where seller_uid = $1 and ct_product_id = $2"
        ))
        .bind(SELLER)
        .bind(PRODUCT)
        .execute(&db.pool)
        .await
        .unwrap_or_else(|error| panic!("writing {assignment}: {error}"));
        assert_eq!(
            (revision(&db.pool, id).await, counts(&db.pool).await),
            (raised, before),
            "writing {assignment} moved the number or wrote an event"
        );
    }
}

/// `insert … on conflict do update` is what both import paths run. One of them writes what the row
/// already holds and raises nothing; the other moves the link to another listing, and that is one event
/// for the listing it left and one for the one it came to.
#[tokio::test]
async fn a_conflict_that_changes_nothing_writes_nothing_and_one_that_moves_it_writes_it() {
    let Some(db) = database("conflict").await else {
        return;
    };
    grant(&db.pool, SELLER).await;
    let (first, _) = listing(&db.pool, SELLER).await;
    let (second, _) = listing(&db.pool, SELLER).await;
    link(&db.pool, PRODUCT, first).await;
    let held = revision(&db.pool, first).await;
    let before = counts(&db.pool).await;

    // The same product imported again for the same listing: `do update` runs, and changes nothing a
    // reader of the log mirrors.
    for _ in 0..3 {
        sqlx::query(
            "insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, \
               listing_id, last_ct_quantity, last_seen_at, origin) \
             values ($1, $2, $3, 4, now(), 'import') \
             on conflict (seller_uid, ct_product_id) do update \
               set listing_id = excluded.listing_id, last_seen_at = now()",
        )
        .bind(SELLER)
        .bind(PRODUCT)
        .bind(first)
        .execute(&db.pool)
        .await
        .expect("the same import again");
    }
    assert_eq!(
        (revision(&db.pool, first).await, counts(&db.pool).await),
        (held, before),
        "the row still names the same listing, so nothing was written"
    );

    // The same statement naming another listing: the link moves, and both listings say so.
    sqlx::query(
        "insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, \
           listing_id, origin) values ($1, $2, $3, 'import') \
         on conflict (seller_uid, ct_product_id) do update set listing_id = excluded.listing_id",
    )
    .bind(SELLER)
    .bind(PRODUCT)
    .bind(second)
    .execute(&db.pool)
    .await
    .expect("the import re-links the product to another listing");
    assert_eq!(linked(&db.pool, PRODUCT).await, Some(second));
    assert_eq!(
        products(&db.pool, first).await,
        vec![None, Some(PRODUCT.into()), None],
        "the listing it left names no product in its last event"
    );
    assert_eq!(
        products(&db.pool, second).await,
        vec![None, Some(PRODUCT.into())],
        "and the one it came to names the product"
    );
    assert_eq!(
        counts(&db.pool).await.0 - before.0,
        2,
        "two events, one per listing"
    );
}

/// The three group-leave statements of `listing_sync.rs`, in one transaction and in the order the
/// three handlers run them after their `select … for update`. The listing that leaves its group keeps
/// no product, so its last event names none. The member the product passes to names the product in its
/// own prefix, so it gets no event at all. `DROP_LEFT_LINK_SQL` then matches no row, because the
/// hand-over moved the link first.
#[tokio::test]
async fn the_group_leave_statements_leave_the_leaver_with_no_product() {
    let Some(db) = database("leave_group").await else {
        return;
    };
    grant(&db.pool, SELLER).await;
    let (leaver, _) = prefixed(&db.pool, SELLER, PREFIX).await;
    let (member, member_held) = prefixed(&db.pool, SELLER, PREFIX).await;
    link(&db.pool, PRODUCT, leaver).await;
    let before = counts(&db.pool).await;

    let mut leave = db.pool.begin().await.expect("the leave transaction");
    // `handlers/listings.rs:1716`, and the two sites beside it, take the row first.
    sqlx::query("select id from public.marketplace_user_listings where id = $1 for update")
        .bind(leaver)
        .fetch_optional(&mut *leave)
        .await
        .expect("the leaving row is locked");
    sqlx::query(LEAVE_GROUP_SQL)
        .bind(leaver)
        .bind(PREFIX)
        .execute(&mut *leave)
        .await
        .expect("the listing leaves its group");
    sqlx::query(HAND_OVER_LINK_SQL)
        .bind(leaver)
        .bind(PREFIX)
        .bind(SELLER)
        .execute(&mut *leave)
        .await
        .expect("the product passes to the next member");
    sqlx::query(DROP_LEFT_LINK_SQL)
        .bind(leaver)
        .bind(PREFIX)
        .execute(&mut *leave)
        .await
        .expect("and the row goes when no member is left");
    leave
        .commit()
        .await
        .expect("all three statements are one change");

    assert_eq!(
        linked(&db.pool, PRODUCT).await,
        Some(member),
        "the product stands on the member that stayed"
    );
    assert_eq!(
        products(&db.pool, leaver).await,
        vec![None, Some(PRODUCT.into()), Some(PRODUCT.into()), None],
        "clearing the prefix is a change while the link still names the leaver, and the hand-over is \
         the write that clears the product from its last event"
    );
    assert_eq!(
        revision(&db.pool, member).await,
        member_held,
        "the member keeping the product is raised by nothing"
    );
    assert_eq!(
        counts(&db.pool).await.0 - before.0,
        2,
        "the leave and the hand-over, and nothing for the delete that matched no row"
    );
}

/// The same trio with no member left on the product: the hand-over matches no row, so the link goes by
/// `DROP_LEFT_LINK_SQL`, and the delete of that row is the write that clears the product from the
/// leaver's event.
#[tokio::test]
async fn a_leave_with_no_member_left_clears_the_product_by_the_link_going() {
    let Some(db) = database("leave_alone").await else {
        return;
    };
    grant(&db.pool, SELLER).await;
    let (leaver, _) = prefixed(&db.pool, SELLER, PREFIX).await;
    link(&db.pool, PRODUCT, leaver).await;

    let mut leave = db.pool.begin().await.expect("the leave transaction");
    sqlx::query("select id from public.marketplace_user_listings where id = $1 for update")
        .bind(leaver)
        .fetch_optional(&mut *leave)
        .await
        .expect("the leaving row is locked");
    sqlx::query(LEAVE_GROUP_SQL)
        .bind(leaver)
        .bind(PREFIX)
        .execute(&mut *leave)
        .await
        .expect("the listing leaves its group");
    sqlx::query(HAND_OVER_LINK_SQL)
        .bind(leaver)
        .bind(PREFIX)
        .bind(SELLER)
        .execute(&mut *leave)
        .await
        .expect("no member is left, so the hand-over writes nothing");
    sqlx::query(DROP_LEFT_LINK_SQL)
        .bind(leaver)
        .bind(PREFIX)
        .execute(&mut *leave)
        .await
        .expect("and the row goes with the group");
    leave.commit().await.expect("the leave commits");

    assert_eq!(
        linked(&db.pool, PRODUCT).await,
        None,
        "the link row is gone"
    );
    assert_eq!(
        products(&db.pool, leaver).await,
        vec![None, Some(PRODUCT.into()), Some(PRODUCT.into()), None],
        "the unlink of the row is what writes the event naming no product"
    );
    let rose = numbers(&db.pool, leaver).await;
    assert!(
        rose.windows(2).all(|pair| pair[0] < pair[1]),
        "and the numbers a reader follows rise in the order it gets them: {rose:?}"
    );
}

/// One statement writing 500 links raises 500 listings and writes 500 events — in one update of the
/// listing table, which is what a statement-level trigger with transition tables is for. The counter is
/// a test trigger of my own, counting the update statements that touched the listing table.
#[tokio::test]
async fn one_statement_of_five_hundred_links_raises_them_in_one_update() {
    let Some(db) = database("bulk").await else {
        return;
    };
    grant(&db.pool, SELLER).await;
    let born = sqlx::query_scalar::<_, i64>(
        "with rows as (insert into public.marketplace_user_listings \
           (card_id, seller_uid, card_name, price_pkn, quantity_available) \
         select '220962', $1, 'Espurr', 400, 1 from generate_series(1, 500) returning id) \
         select count(*) from rows",
    )
    .bind(SELLER)
    .fetch_one(&db.pool)
    .await
    .expect("500 listings at once");
    assert_eq!(born, 500);
    assert_eq!(
        event_count(&db.pool).await,
        500,
        "one event each for their birth"
    );

    sqlx::raw_sql(
        "create table public.flow_update_count (which text); \
         create or replace function public.flow_count_update() returns trigger \
           language plpgsql as $$ \
           begin insert into public.flow_update_count values (tg_table_name); return null; end; \
         $$; \
         create trigger flow_update_count_trg after update on public.marketplace_user_listings \
           for each statement execute function public.flow_count_update()",
    )
    .execute(&db.pool)
    .await
    .expect("the update counter");
    sqlx::raw_sql("delete from public.flow_update_count")
        .execute(&db.pool)
        .await
        .expect("the counter starts at nothing");

    let written = sqlx::query(
        "insert into public.marketplace_cardtrader_product_links \
           (seller_uid, ct_product_id, listing_id, origin) \
         select $1, (100000 + rows.n)::text, rows.id, 'import' \
           from (select id, row_number() over (order by id) as n \
                   from public.marketplace_user_listings where seller_uid = $1) rows",
    )
    .bind(SELLER)
    .execute(&db.pool)
    .await
    .expect("500 links at once");
    assert_eq!(written.rows_affected(), 500, "one statement");

    assert_eq!(
        event_count(&db.pool).await,
        1_000,
        "500 more events, one per listing named"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from public.flow_update_count")
            .fetch_one(&db.pool)
            .await
            .expect("the counter"),
        1,
        "one update of the listing table, not 500"
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "select count(*) from public.seller_api_events \
             where (body::jsonb -> 'data' ->> 'ct_product_id') is not null"
        )
        .fetch_one(&db.pool)
        .await
        .expect("the products of the log"),
        500,
        "and each of those events carries the product its listing stands on"
    );
}

/// A link row naming a listing that is not there is no error and writes nothing, and a listing deleted
/// before its link drops out of the raise that link write would have made: no event for a row that is
/// gone, and no failure of the link statement either way round.
#[tokio::test]
async fn a_link_of_a_listing_that_is_not_there_raises_nothing() {
    let Some((db, id, _)) = connected("absent").await else {
        return;
    };

    // A listing id no row carries: the import of a product whose listing went away under it.
    link(&db.pool, PRODUCT, Uuid::new_v4()).await;
    assert_eq!(
        counts(&db.pool).await,
        (1, 1),
        "the birth of this case's listing, and nothing for a listing that is not there"
    );

    // The listing goes first and its link after it, in one transaction.
    link(&db.pool, SECOND, id).await;
    let before = counts(&db.pool).await;
    let mut gone = db.pool.begin().await.expect("one transaction");
    sqlx::query("delete from public.marketplace_user_listings where id = $1")
        .bind(id)
        .execute(&mut *gone)
        .await
        .expect("the listing is deleted");
    sqlx::query(
        "delete from public.marketplace_cardtrader_product_links \
         where seller_uid = $1 and ct_product_id = $2",
    )
    .bind(SELLER)
    .bind(SECOND)
    .execute(&mut *gone)
    .await
    .expect("and its link after it");
    gone.commit().await.expect("both go together");

    let logged = for_listing(&db.pool, id).await;
    assert_eq!(
        logged
            .iter()
            .map(|event| event.cause.as_str())
            .collect::<Vec<_>>(),
        vec!["listing.create", "listing.update", "listing.destroy"],
        "the unlink found no listing to raise"
    );
    assert_eq!(logged[2].product().as_deref(), Some(SECOND));
    assert_eq!(
        counts(&db.pool).await.0 - before.0,
        1,
        "the destroy, and nothing for the link that went after it"
    );

    // The other order — the link first, the listing after — is the ordinary pair of statements. A
    // third product, because one row per product can exist and `PRODUCT`'s row still names the
    // listing that was never there.
    let (next, _) = listing(&db.pool, SELLER).await;
    link(&db.pool, THIRD, next).await;
    unlink(&db.pool, THIRD).await;
    sqlx::query("delete from public.marketplace_user_listings where id = $1")
        .bind(next)
        .execute(&db.pool)
        .await
        .expect("then the listing");
    assert_eq!(
        for_listing(&db.pool, next)
            .await
            .iter()
            .map(|event| event.cause.as_str())
            .collect::<Vec<_>>(),
        vec![
            "listing.create",
            "listing.update",
            "listing.update",
            "listing.destroy"
        ],
        "the unlink is an event while the row is still there, and then the destroy"
    );
}

/// The link row moved to another listing, with the seller open: the writers all name their own seller,
/// and the trigger may not assume it is the listing's.
async fn move_link_of(pool: &PgPool, seller: &str, product: &str, id: Uuid) {
    sqlx::query(
        "update public.marketplace_cardtrader_product_links set listing_id = $3 \
         where seller_uid = $1 and ct_product_id = $2",
    )
    .bind(seller)
    .bind(product)
    .bind(id)
    .execute(pool)
    .await
    .unwrap_or_else(|error| panic!("the link of {product} by {seller} moves: {error}"));
}

/// Odd data must not fail a link write: a link row of no listing, a row of another seller, a product of
/// nothing but zeros, a listing of a seller no tool is connected to. The rule reads what the write did
/// to the product a listing's event would carry and nothing else, so each of these is either no change
/// or one ordinary event — never an error, and never a raise that says nothing changed.
#[tokio::test]
async fn odd_link_data_never_fails_the_write() {
    let Some((db, id, _)) = connected("odd").await else {
        return;
    };
    sqlx::raw_sql(
        "alter table public.marketplace_cardtrader_product_links \
           alter column listing_id drop not null",
    )
    .execute(&db.pool)
    .await
    .expect("the column opened");

    // A row naming no listing: nothing to raise, and no failure.
    sqlx::query(
        "insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, \
           listing_id) values ($1, $2, null)",
    )
    .bind(SELLER)
    .bind(PRODUCT)
    .execute(&db.pool)
    .await
    .expect("a link of no listing");
    assert_eq!(
        counts(&db.pool).await,
        (1, 1),
        "and the log holds only the birth"
    );

    // A row of another seller pointing at this seller's listing. 179's own read of the link table names
    // no seller, so that product is this listing's as much as anyone's: one event for it.
    let before = counts(&db.pool).await;
    link_of(&db.pool, OTHER, SECOND, id).await;
    assert_eq!(
        last_for(&db.pool, id).await.product().as_deref(),
        Some(SECOND)
    );
    assert_eq!(
        counts(&db.pool).await,
        (before.0 + 1, before.1 + 1),
        "the event follows the listing, as 179's read does"
    );

    // The same row moved to a listing of a seller with no grant: the link write stands, that seller is
    // written nothing, and this listing reads the move as the product going.
    let (stranger, _) = listing(&db.pool, OTHER).await;
    move_link_of(&db.pool, OTHER, SECOND, stranger).await;
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "select count(*) from public.seller_api_events \
             where body::jsonb -> 'data' ->> 'listing_id' = $1"
        )
        .bind(stranger.to_string())
        .fetch_one(&db.pool)
        .await
        .expect("the events of the other seller"),
        0,
        "a seller with no grant is written nothing, raised or not"
    );
    assert_eq!(
        products(&db.pool, id).await,
        vec![None, Some(SECOND.into()), None],
        "and this seller's listing reads the move as the product going"
    );

    // A listing numbered above the sequence keeps its lead through a link write, and a product of only
    // zeros names nothing at all.
    sqlx::query("update public.marketplace_user_listings set revision = 900000 where id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .expect("the number taken by hand");
    link(&db.pool, "000", id).await;
    assert_eq!(
        revision(&db.pool, id).await,
        900000,
        "a product of only zeros names nothing, so the link write raised nothing and the row holds \
         exactly the number it was given"
    );
}

/// A number taken by hand stands above what the sequence has reached, and 180 is what stops the next
/// ordinary change from drawing below it. This is the state 181 makes routine rather than rare: a raise
/// here is the row's own number plus one, and 171 alone would let the next draw undercut it.
#[tokio::test]
async fn a_number_taken_by_hand_is_not_undercut_by_the_next_change() {
    let Some((db, id, _)) = connected("floor").await else {
        return;
    };
    sqlx::query("update public.marketplace_user_listings set revision = 900000 where id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .expect("a number of the statement's own choosing");
    let reached: i64 =
        sqlx::query_scalar("select last_value from public.marketplace_listing_revision_seq")
            .fetch_one(&db.pool)
            .await
            .expect("how far the sequence has come");
    assert!(
        reached < 900000,
        "and the sequence is behind it, at {reached}"
    );

    // The link write goes above it, which is what put the listing there.
    link(&db.pool, PRODUCT, id).await;
    let by_link = revision(&db.pool, id).await;
    assert_eq!(by_link, 900001, "the row's own number plus one, not a draw");
    assert_eq!(last_for(&db.pool, id).await.revision(), by_link);

    // And the next ordinary change is above that, not at the draw of the sequence.
    let edited = sqlx::query_scalar::<_, i64>(
        "update public.marketplace_user_listings set price_pkn = 410 where id = $1 \
         returning revision",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .expect("a watched column");
    assert!(
        edited > by_link,
        "the change is above the raised number: {by_link} then {edited}, the sequence at {reached}"
    );
    let rose = numbers(&db.pool, id).await;
    assert!(
        rose.windows(2).all(|pair| pair[0] < pair[1]),
        "so the numbers a consumer follows rise in one direction: {rose:?}"
    );
}

/// 180's floor, seen from the log: a listing raised above the sequence and then changed four times over
/// cannot leave a reader with two events at one number. 1.3's key makes one number one event, so a draw
/// below the raised number is not merely unread — landing on a number the listing already used, it is
/// dropped by `on conflict (seller_uid, event_id) do nothing`.
#[tokio::test]
async fn no_two_events_of_one_listing_share_a_number() {
    let Some((db, id, _)) = connected("one_number").await else {
        return;
    };
    sqlx::query("update public.marketplace_user_listings set revision = 900000 where id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .expect("a number taken by hand");
    link(&db.pool, PRODUCT, id).await;
    for assignment in [
        "price_pkn = 410",
        "quantity_available = 3",
        "status = 'paused'",
        "location = 'BIN-3'",
    ] {
        sqlx::query(&format!(
            "update public.marketplace_user_listings set {assignment} where id = $1"
        ))
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap_or_else(|error| panic!("{assignment}: {error}"));
        // The sync's pass over the same link row, between the changes: it names nothing different.
        sqlx::query(
            "update public.marketplace_cardtrader_product_links set last_ct_quantity = 2 \
             where seller_uid = $1",
        )
        .bind(SELLER)
        .execute(&db.pool)
        .await
        .expect("a write of the link that moves no product");
    }

    let logged = for_listing(&db.pool, id).await;
    let keys: Vec<String> = logged.iter().map(|event| event.key.clone()).collect();
    let unique: std::collections::BTreeSet<&String> = keys.iter().collect();
    assert_eq!(
        unique.len(),
        keys.len(),
        "one key per event, none dropped: {keys:?}"
    );
    let rose: Vec<i64> = logged.iter().map(Event::revision).collect();
    assert_eq!(
        rose.len(),
        7,
        "birth, the number taken by hand, the link, four changes: {rose:?}"
    );
    assert!(
        rose.windows(2).all(|pair| pair[0] < pair[1]),
        "and each above the last: {rose:?}"
    );
}

/// The digits rule of 181 and the copy 179's body writes must name the same product for every value:
/// 179 is on main and live and this change touches nothing in it, so a test is what keeps the two from
/// drifting apart. Plain digits, each of the six whitespace characters on either side, leading zeros,
/// all zeros, 21 digits, letters, the empty string and a null.
#[tokio::test]
async fn the_digits_rule_of_181_is_the_rule_179_reads_by() {
    let Some(db) = database("digits").await else {
        return;
    };
    let all_six = "\n\u{0b}\u{0c}\r\t 445566\n\u{0b}\u{0c}\r\t ".to_string();
    let values: Vec<Option<String>> = vec![
        Some("445566".into()),
        Some("0".into()),
        Some("00".into()),
        Some("000123".into()),
        Some("0".repeat(21)),
        Some("12345678901234567890".into()),
        Some("123456789012345678901".into()),
        Some("".into()),
        Some(" ".into()),
        Some("445566 ".into()),
        Some(" 445566".into()),
        Some("\t445566".into()),
        Some("445566\t".into()),
        Some("\n445566".into()),
        Some("445566\n".into()),
        Some("\r445566".into()),
        Some("445566\r".into()),
        Some("\u{0c}445566".into()),
        Some("445566\u{0c}".into()),
        Some("\u{0b}445566".into()),
        Some("445566\u{0b}".into()),
        Some("v445566".into()),
        Some("445566v".into()),
        Some("44x566".into()),
        Some("-445566".into()),
        Some("445566.0".into()),
        Some("1e4".into()),
        Some("4 4".into()),
        Some("+7".into()),
        Some(all_six.clone()),
        None,
    ];

    for value in &values {
        let agreed: (Option<String>, Option<String>) = sqlx::query_as(&format!(
            "select public.ct_product_digits($1), ({READ_179})"
        ))
        .bind(value.as_deref())
        .fetch_one(&db.pool)
        .await
        .unwrap_or_else(|error| panic!("reading {value:?}: {error}"));
        assert_eq!(
            agreed.0, agreed.1,
            "181's rule and 179's read disagree about {value:?}"
        );
    }

    // Two of them read out loud: the six characters really are the six, and the letter that `\v` used
    // to mean in an escape string is no whitespace at all.
    assert_eq!(
        digits(&db.pool, Some(all_six.as_str())).await,
        Some(PRODUCT.to_string())
    );
    assert_eq!(
        digits(&db.pool, Some("vv445566vv")).await,
        None,
        "an escape string reads `\\v` as the letter v, so writing the vertical tab that way would \
         trim a v off a value"
    );
}

/// Wait until one session of this database stands on a lock, so the commit that follows releases a
/// write that is really waiting rather than one that already finished. Three seconds of that is a pair
/// that never met, which is what this bar is here to fail on. The read is barred to this database: the
/// cases run beside each other, and another case's wait is not this one's.
async fn wait_for_a_lock(pool: &PgPool) {
    for _ in 0..150 {
        let waiting: i64 = sqlx::query_scalar(
            "select count(*) from pg_stat_activity \
             where datname = current_database() and wait_event_type = 'Lock' \
               and state = 'active' and pid <> pg_backend_pid()",
        )
        .fetch_one(pool)
        .await
        .expect("the waiting sessions");
        if waiting >= 1 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("no session stood on a lock in 3 s, so the two statements never met");
}

/// Two sessions that both move links across the same two listings both finish. The pair is the one the
/// live schema leaves room for: one transaction unlinks both listings in one statement and stays open,
/// the other brings two new products onto those same two listings in one statement, naming them the
/// other way round. Under 089's one-link-per-listing key the arriving statement stands on the other's
/// link rows before it reaches a listing, so no listing is held twice. What the trigger's ascending
/// `id` buys is one order for its own listing locks, whatever else waits for them; what this pair
/// proves is that the shape finishes — no unique violation, no aborted session, and both listings
/// raised by each of the two statements.
#[tokio::test]
async fn two_sessions_writing_links_over_the_same_two_listings_both_finish() {
    let Some(db) = database("lock_order").await else {
        return;
    };
    grant(&db.pool, SELLER).await;
    let (first, first_born) = listing(&db.pool, SELLER).await;
    let (second, second_born) = listing(&db.pool, SELLER).await;
    link_of(&db.pool, SELLER, "200011", first).await;
    link_of(&db.pool, SELLER, "200012", second).await;
    let before = counts(&db.pool).await;

    // Session one holds both link rows and both listing locks until the commit below.
    let mut unlink = db.pool.begin().await.expect("the unlink session");
    sqlx::query(
        "delete from public.marketplace_cardtrader_product_links \
         where seller_uid = $1 and ct_product_id in ($2, $3)",
    )
    .bind(SELLER)
    .bind("200011")
    .bind("200012")
    .execute(&mut *unlink)
    .await
    .expect("one statement leaves both listings");

    // Session two names the two listings in the other order.
    let arriving = async {
        sqlx::query(
            "insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, \
               listing_id, origin) values ($1, $2, $3, 'import'), ($1, $4, $5, 'import')",
        )
        .bind(SELLER)
        .bind("200021")
        .bind(second)
        .bind("200022")
        .bind(first)
        .execute(&db.pool)
        .await
        .map(|_| ())
        .map_err(|error| error.to_string())
    };
    let release = async {
        wait_for_a_lock(&db.pool).await;
        unlink
            .commit()
            .await
            .map(|_| ())
            .map_err(|error| error.to_string())
    };
    let (arriving, released) = tokio::join!(arriving, release);
    arriving.expect("the arriving pair finishes, whichever listing it named first");
    released.expect("the unlink commits");

    assert_eq!(
        counts(&db.pool).await.0 - before.0,
        4,
        "two sessions, two listings, four events"
    );
    for (id, born) in [(first, first_born), (second, second_born)] {
        let rose = numbers(&db.pool, id).await;
        assert_eq!(
            rose.len(),
            4,
            "birth, the link this case starts with, the unlink and the arrival, none dropped for \
             want of a number: {rose:?}"
        );
        assert!(
            rose.windows(2).all(|pair| pair[0] < pair[1]),
            "one number above the last, {born} at birth: {rose:?}"
        );
    }
    assert_eq!(
        (
            linked(&db.pool, "200021").await,
            linked(&db.pool, "200022").await
        ),
        (Some(second), Some(first)),
        "and both of the arriving rows stand on the listing it named"
    );
}

/// The reconcile's own upsert (`crates/external/src/cardtrader/sync.rs:42`), in a transaction with a
/// short lock timeout: a trigger that wanted a listing another session holds would abort here rather
/// than wait, which is what the case below reads as "no listing was waited for".
async fn relink_under_a_lock_timeout(pool: &PgPool, product: &str, listing: Uuid) {
    let mut tx = pool.begin().await.expect("the reconcile transaction");
    sqlx::raw_sql("set local lock_timeout = '2s'")
        .execute(&mut *tx)
        .await
        .expect("the lock timeout is set");
    sqlx::query(
        "insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, \
           listing_id, last_ct_quantity, last_seen_at, origin) \
         values ($1, $2, $3, 2, now(), 'import') \
         on conflict (seller_uid, ct_product_id) do update \
           set listing_id = excluded.listing_id, last_seen_at = now()",
    )
    .bind(SELLER)
    .bind(product)
    .bind(listing)
    .execute(&mut *tx)
    .await
    .expect("the link write finishes, with no listing waited for");
    tx.commit()
        .await
        .expect("the product stands on the listing it moved to");
}

/// The leave and the reconcile that re-links the same product both finish, and neither waits for a
/// listing. The reconcile's trigger reads the leaving listing's prefix from the committed row — still
/// the product, because the leave has not committed — and a listing whose own prefix names the product
/// is dropped before any lock, so the write takes no listing lock at all.
///
/// What is left is one narrow stale read, asserted below: the leave's event was built while the relink
/// had not committed, so the leaver's last event names the product its link row has already left, and
/// nothing corrects it until that listing changes again — which its next push does.
#[tokio::test]
async fn a_group_leave_racing_the_same_products_relink_waits_for_no_listing() {
    let Some(db) = database("no_listing_wait").await else {
        return;
    };
    grant(&db.pool, SELLER).await;
    let (leaver, _) = prefixed(&db.pool, SELLER, PREFIX).await;
    let (member, member_held) = prefixed(&db.pool, SELLER, PREFIX).await;
    link(&db.pool, PRODUCT, leaver).await;
    let before = counts(&db.pool).await;

    let mut leave = db.pool.begin().await.expect("the leave transaction");
    sqlx::query("select id from public.marketplace_user_listings where id = $1 for update")
        .bind(leaver)
        .fetch_optional(&mut *leave)
        .await
        .expect("the leaving row is locked");
    sqlx::query(LEAVE_GROUP_SQL)
        .bind(leaver)
        .bind(PREFIX)
        .execute(&mut *leave)
        .await
        .expect("its prefix is cleared");

    // The reconcile moves the product's row onto the member while the leave holds the listing the row
    // leaves.
    relink_under_a_lock_timeout(&db.pool, PRODUCT, member).await;

    // The leave goes on with the link statements of its own, in handler order.
    sqlx::query(HAND_OVER_LINK_SQL)
        .bind(leaver)
        .bind(PREFIX)
        .bind(SELLER)
        .execute(&mut *leave)
        .await
        .expect("the hand-over matches no row, because the row has moved");
    sqlx::query(DROP_LEFT_LINK_SQL)
        .bind(leaver)
        .bind(PREFIX)
        .execute(&mut *leave)
        .await
        .expect("the delete matches no row either");
    leave.commit().await.expect("both sessions finish");

    assert_eq!(
        linked(&db.pool, PRODUCT).await,
        Some(member),
        "the reconcile moved the row while the leave held the listing"
    );
    assert_eq!(
        last_for(&db.pool, leaver).await.product().as_deref(),
        Some(PRODUCT),
        "the stale read, until the listing changes again"
    );
    assert_eq!(
        revision(&db.pool, member).await,
        member_held,
        "the member that took the row is raised by nothing: its own prefix names the product"
    );
    assert_eq!(
        counts(&db.pool).await.0 - before.0,
        1,
        "one event between the two sessions, the leave's: the link write raised nothing"
    );
}

/// Both files may be run again: three triggers, two functions, nothing written by the second run, and
/// the next link write is still exactly one event.
#[tokio::test]
async fn both_files_applied_twice_leave_the_same_rule() {
    let Some((db, id, _)) = connected("twice").await else {
        return;
    };
    let before = counts(&db.pool).await;
    apply(&db.pool, FLOOR).await;
    apply(&db.pool, MIGRATION).await;

    assert_eq!(
        objects(&db.pool).await,
        5,
        "three triggers and two functions"
    );
    assert_eq!(
        counts(&db.pool).await,
        before,
        "and a second run wrote nothing"
    );

    link(&db.pool, PRODUCT, id).await;
    let held = revision(&db.pool, id).await;
    assert_eq!(
        products(&db.pool, id).await,
        vec![None, Some(PRODUCT.into())],
        "one link is one event"
    );
    let edited = sqlx::query_scalar::<_, i64>(
        "update public.marketplace_user_listings set price_pkn = 420 where id = $1 \
         returning revision",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .expect("an ordinary change");
    assert!(
        edited > held,
        "and the listing moves on from it: {held} then {edited}"
    );
}

/// The guards that read the other migrations' objects, and the words they refuse with. A refusal
/// applies nothing: no trigger on the link table, no function of 181.
#[tokio::test]
async fn the_files_refuse_a_schema_whose_migrations_are_not_there() {
    let Some(db) = database("guards").await else {
        return;
    };
    grant(&db.pool, SELLER).await;

    // 181 without 179's trigger: a raised number would write no event at all.
    toggle(&db.pool, "marketplace_user_listings_event_trg", false).await;
    take_the_rule_off(&db.pool).await;
    let said = refuses(
        &db.pool,
        MIGRATION,
        "scripts/sql/179_seller_event_trigger.sql first",
    )
    .await;
    assert!(
        said.contains("would write no event"),
        "and says what is lost: {said}"
    );
    toggle(&db.pool, "marketplace_user_listings_event_trg", true).await;

    // 181 without 180's floor, which is what keeps a listing's next change above a raise here. The
    // floor is read off the body of 171's function, so that is what this takes out.
    take_the_rule_off(&db.pool).await;
    sqlx::raw_sql(
        "create or replace function public.marketplace_listing_revision_bump() returns trigger \
         language plpgsql as $$ begin return new; end; $$",
    )
    .execute(&db.pool)
    .await
    .expect("the floor is gone from the body");
    refuses(
        &db.pool,
        MIGRATION,
        "scripts/sql/180_listing_revision_floor.sql first",
    )
    .await;
    assert_eq!(objects(&db.pool).await, 0, "a refusal creates nothing");
    apply(&db.pool, FLOOR).await;
}

/// The guard of 181 on 089's key and on 171's before trigger, and the guard of 180's revert on 181's
/// triggers.
#[tokio::test]
async fn the_files_refuse_a_schema_whose_tables_and_keys_are_not_there() {
    let Some(db) = database("guards_two").await else {
        return;
    };
    grant(&db.pool, SELLER).await;

    // 089's key that lets one row name one listing: without it an inserted row could be a second row
    // naming the same listing, and the event it writes would say nothing had changed.
    take_the_rule_off(&db.pool).await;
    sqlx::raw_sql("drop index marketplace_cardtrader_product_links_listing_uidx")
        .execute(&db.pool)
        .await
        .expect("the key is gone");
    let said = refuses(
        &db.pool,
        MIGRATION,
        "nothing keeps one product link per listing",
    )
    .await;
    assert!(said.contains("089"), "and it names 089: {said}");
    sqlx::raw_sql(
        "create unique index marketplace_cardtrader_product_links_listing_uidx \
         on public.marketplace_cardtrader_product_links (listing_id)",
    )
    .execute(&db.pool)
    .await
    .expect("the key is back");

    // 171's before trigger, which a raised number enters the row through.
    toggle(&db.pool, "marketplace_user_listings_revision_trg", false).await;
    let said = refuses(&db.pool, MIGRATION, "nothing moves a listing change number").await;
    assert!(said.contains("171"), "and it names 171: {said}");
    toggle(&db.pool, "marketplace_user_listings_revision_trg", true).await;

    // 180's revert refuses while a link write is still raising numbers above the sequence — and none
    // of the refusals broke the rule, so the next link write is one event.
    apply(&db.pool, MIGRATION).await;
    let said = refuses(
        &db.pool,
        FLOOR_REVERT,
        "scripts/sql-reverts/181_cardtrader_link_trigger.revert.sql first",
    )
    .await;
    assert!(said.contains("181"), "and names the file: {said}");
    let (id, _) = listing(&db.pool, SELLER).await;
    link(&db.pool, PRODUCT, id).await;
    assert_eq!(
        products(&db.pool, id).await,
        vec![None, Some(PRODUCT.into())]
    );
}

/// 180 and its revert refuse a database 171 was never applied to, rather than writing half of the rule
/// there, and 180 refuses a database where 171's trigger is disabled for the same reason. Once 171 is
/// there the floor holds: a number taken by hand is not undercut by the next change.
#[tokio::test]
async fn the_floor_refuses_a_schema_without_the_change_numbers() {
    let Some(db) = build("no_revision", &[LISTINGS_SQL, OUTBOX_SQL, GRANTS_SQL]).await else {
        return;
    };
    let said = refuses(
        &db.pool,
        FLOOR,
        "scripts/sql/171_listing_revision.sql first",
    )
    .await;
    assert!(
        said.contains("nothing moves a listing change number"),
        "and says why: {said}"
    );

    // 180's revert carries the same checks, so it cannot be the file that leaves a trigger function
    // nothing calls on a database 171 never ran on.
    refuses(
        &db.pool,
        FLOOR_REVERT,
        "scripts/sql/171_listing_revision.sql first",
    )
    .await;
    assert!(
        sqlx::query_scalar::<_, bool>(
            "select to_regprocedure('public.marketplace_listing_revision_bump()') is null"
        )
        .fetch_one(&db.pool)
        .await
        .expect("the catalogue"),
        "and neither refusal created the function"
    );

    apply(&db.pool, REVISION_SQL).await;

    // The trigger rather than the function: with it disabled nothing calls what 180 writes, so the
    // database is refused the same way and 171's own text stays where it is.
    toggle(&db.pool, "marketplace_user_listings_revision_trg", false).await;
    refuses(
        &db.pool,
        FLOOR,
        "scripts/sql/171_listing_revision.sql first",
    )
    .await;
    assert!(
        !sqlx::query_scalar::<_, String>(
            "select p.prosrc from pg_proc p join pg_namespace n on n.oid = p.pronamespace \
             where n.nspname = 'public' and p.proname = 'marketplace_listing_revision_bump'"
        )
        .fetch_one(&db.pool)
        .await
        .expect("the function that is there")
        .contains("greatest(nextval("),
        "and the refusal wrote nothing over 171's text"
    );
    toggle(&db.pool, "marketplace_user_listings_revision_trg", true).await;

    apply(&db.pool, FLOOR).await;
    let (id, born) = listing(&db.pool, SELLER).await;
    sqlx::query("update public.marketplace_user_listings set revision = 900000 where id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .expect("the number taken by hand");
    let edited = sqlx::query_scalar::<_, i64>(
        "update public.marketplace_user_listings set price_pkn = 410 where id = $1 \
         returning revision",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .expect("an ordinary change");
    assert!(
        edited > 900000,
        "the floor is in place: {born} at birth, 900000 by hand, {edited} now"
    );
}

/// The two reverts in the order they run take the rule back: a link write raises nothing and writes no
/// event, 180's revert refuses while the trigger is on, and with both reverted a hand-taken number is
/// undercut by the next watched change again — the state 180 exists to refuse. Then both files run.
#[tokio::test]
async fn the_reverts_take_the_rule_back_and_the_files_run_again() {
    let Some((db, id, _)) = connected("revert").await else {
        return;
    };
    link(&db.pool, PRODUCT, id).await;
    let raised = revision(&db.pool, id).await;
    let before = counts(&db.pool).await;
    assert_eq!(
        products(&db.pool, id).await,
        vec![None, Some(PRODUCT.into())]
    );

    refuses(
        &db.pool,
        FLOOR_REVERT,
        "scripts/sql-reverts/181_cardtrader_link_trigger.revert.sql first",
    )
    .await;
    apply(&db.pool, REVERT).await;
    assert_eq!(
        objects(&db.pool).await,
        0,
        "three triggers, the trigger function and the digits rule are all gone; 179 keeps its own \
         copy of the rule"
    );
    assert_eq!(
        counts(&db.pool).await,
        before,
        "the events written while the rule was on stay, with their deliveries"
    );

    // A link write is silent again, exactly as it was before 181.
    let (other, other_born) = listing(&db.pool, SELLER).await;
    link(&db.pool, SECOND, other).await;
    assert_eq!(
        (
            for_listing(&db.pool, other).await.len(),
            revision(&db.pool, other).await
        ),
        (1, other_born),
        "the link wrote no event and moved no number"
    );

    // 180's revert now runs, and with it the floor goes: the row can fall below a number a reader
    // holds, which is what 171 does alone and why 181's revert has to come first.
    apply(&db.pool, FLOOR_REVERT).await;
    sqlx::query("update public.marketplace_user_listings set revision = 900000 where id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .expect("a number above the sequence");
    let undercut = sqlx::query_scalar::<_, i64>(
        "update public.marketplace_user_listings set price_pkn = 430 where id = $1 \
         returning revision",
    )
    .bind(id)
    .fetch_one(&db.pool)
    .await
    .expect("an ordinary change");
    assert!(
        undercut < 900000,
        "without the floor the next draw falls below what the row was given: {undercut}, after a \
         raise to {raised}"
    );

    // And both files run again, in their go-live order.
    apply(&db.pool, FLOOR).await;
    apply(&db.pool, MIGRATION).await;
    assert_eq!(objects(&db.pool).await, 5, "the rule is back");
    let (fresh, _) = listing(&db.pool, SELLER).await;
    link(&db.pool, "112233", fresh).await;
    assert_eq!(
        products(&db.pool, fresh).await,
        vec![None, Some("112233".into())],
        "and a link write is one event again"
    );
}
