//! End-to-end seller API flow on a real Postgres: a seller creates a grant,
//! the tool connects with it, sets stock and lists a card, and every change
//! reaches the event log and the webhook queue.
//!
//! Needs a throwaway database (the test drops and recreates its tables):
//!
//! ```text
//! docker run -d --rm --name pokoin-seller-api-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55473:5432 --tmpfs /var/lib/postgresql/data postgres:17-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55473/postgres \
//!   cargo test -p pokoin-commerce --test seller_api_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the test is skipped. With
//! `POKOIN_TEST_WEBHOOK_URL=https://…` it also posts the queued webhooks to
//! that public endpoint and prints what it answered.

use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::ServiceExt;

use pokoin_accounts::domain::cardrails::{new_seller_grant, CardRailsCodeStore, PostgresCardRailsCodeStore};
use pokoin_commerce::auth::{AuthError, Claims, TokenVerifier};
use pokoin_commerce::config::CommerceConfig;
use pokoin_commerce::state::DomainState;
use pokoin_commerce::{listing_sync, seller_api};

#[path = "support/seller_schema.rs"]
mod seller_schema;

const LISTINGS_SQL: &str = include_str!("sql/flow_listings.sql");

struct UidToken;
#[async_trait]
impl TokenVerifier for UidToken {
    /// The sign-in token is the uid; a `pkn_` grant is never a sign-in.
    async fn verify(&self, token: &str) -> Result<Claims, AuthError> {
        if token.is_empty() || token.starts_with("pkn_") {
            return Err(AuthError::Invalid("not a sign-in token".into()));
        }
        Ok(Claims { uid: token.into(), ..Default::default() })
    }
}

async fn run_sql(pool: &PgPool, sql: &str) {
    sqlx::raw_sql(sql).execute(pool).await.expect("schema");
}

async fn call(app: &Router, method: &str, path: &str, bearer: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {bearer}"))
        .header("content-type", "application/json")
        .body(if method == "GET" { Body::empty() } else { Body::from(body.to_string()) })
        .unwrap();
    let response = app.clone().oneshot(request).await.expect("router");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn connector(app: &Router, token: &str, body: Value) -> (StatusCode, Value) {
    call(app, "POST", "/api/cardrails/connector", token, body).await
}

async fn drain(state: &DomainState) {
    for _ in 0..50 {
        if !listing_sync::drain_once(state).await.expect("drain") {
            break;
        }
    }
}

async fn count(pool: &PgPool, sql: &str) -> i64 {
    sqlx::query_scalar(sql).fetch_one(pool).await.expect("count")
}

/// Wait until no transaction of this server could still hold the reader's horizon below the rows
/// this case wrote: `pg_snapshot_xmin` is a value of the whole cluster, so a transaction opened
/// beside this test — another case, an autovacuum — hides committed events for a moment.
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
    panic!("the horizon stayed at or under {ours} for 20 s, so these events are held back");
}

async fn shelf_text(pool: &PgPool, sql: &str) -> String {
    sqlx::query_scalar(sql).fetch_one(pool).await.expect("text")
}

/// Why one idempotency key row exists: `created` by the connector, or `matched`
/// onto a listing that was already on the shelf (166).
async fn key_binding(pool: &PgPool, grant: &str, key: &str) -> String {
    shelf_text(
        pool,
        &format!(
            "select binding from public.seller_api_listing_keys \
             where grant_id = '{grant}' and idempotency_key = '{key}'"
        ),
    )
    .await
}

/// The seller's `Accedi con Pokoin` sign-in grant, live or revoked.
async fn sign_in_grant(pool: &PgPool, revoked: bool) -> String {
    let (state, newest) = if revoked {
        ("is not null", "order by revoked_at desc limit 1")
    } else {
        ("is null", "")
    };
    shelf_text(
        pool,
        &format!(
            "select id::text from public.seller_api_grants where seller_uid = 'seller-1' \
             and label = 'Accedi con Pokoin' and revoked_at {state} {newest}"
        ),
    )
    .await
}

/// The shelf rows this token created, as `GET /api/seller-api-grants` counts them.
async fn created_count(pool: &PgPool, grant: &str) -> i64 {
    count(
        pool,
        &format!(
            "select count(*) from public.marketplace_user_listings l \
             where l.seller_uid = 'seller-1' and l.source = 'pokoin_user_listing' \
               and coalesce(l.source_listing_id, '') = '' and l.status in ('active', 'paused') \
               and exists (select 1 from public.seller_api_listing_keys k \
                            where k.grant_id = '{grant}' and k.listing_id = l.id and k.binding = 'created')"
        ),
    )
    .await
}

/// `status|quantity_available` of one shelf row.
async fn shelf_state(pool: &PgPool, id: uuid::Uuid) -> String {
    shelf_text(
        pool,
        &format!(
            "select status || '|' || quantity_available::text from public.marketplace_user_listings where id = '{id}'"
        ),
    )
    .await
}

#[tokio::test]
async fn a_grant_connects_sets_stock_lists_and_hears_every_event() {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    // No background workers: the test drains the outbox itself and never
    // posts a webhook to the network.
    std::env::set_var("POKOIN_LISTING_SYNC_WORKER", "0");
    std::env::set_var("POKOIN_SELLER_WEBHOOK_WORKER", "0");
    std::env::set_var("POKOIN_SELLER_BOOK_WORKER", "0");
    std::env::set_var("POKOIN_READ_CACHE", "0");
    std::env::set_var("CARDTRADER_TOKEN_ENCRYPTION_KEY", "11".repeat(32));

    let pool = PgPoolOptions::new().max_connections(4).connect(&url).await.expect("test database");
    run_sql(&pool, LISTINGS_SQL).await;
    // The owner's book (`read_sql` through `card_ids_in_catalog`) keeps only rows whose
    // card the game catalog holds, so these cards must be in it. Recreated rather than left
    // to whatever an earlier flow test built in the same database: that catalog answers for
    // its own cards and empties the book.
    run_sql(&pool, "drop table if exists public.marketplace_search_candidates cascade;
        create table public.marketplace_search_candidates (card_id bigint primary key, name text, set_name text);
        insert into public.marketplace_search_candidates (card_id) values (220962), (555001), (741592);").await;
    run_sql(&pool, "drop table if exists public.scan_batches cascade;
        create table public.scan_batches (id uuid primary key default gen_random_uuid(), seller_uid text not null,
        defaults jsonb not null, status text not null default 'open', updated_at timestamptz not null default now());").await;
    sqlx::query("insert into public.scan_batches (seller_uid, defaults) values ($1, $2), ($3, $4)")
        .bind("seller-1")
        .bind(json!({"language":"IT", "condition":"Poor", "foilState":"reverse", "location":"BIN-07",
            "stackSize":100, "stack":3, "startPosition":42, "quantity":2, "firstEdition":true, "mergeRepeats":false}))
        .bind("seller-2").bind(json!({"language":"DE", "location":"PRIVATE-BOX"}))
        .execute(&pool).await.unwrap();
    run_sql(&pool, include_str!("../../../../scripts/sql/096_marketplace_outbox.sql")).await;
    run_sql(&pool, include_str!("../../../../scripts/sql/115_seller_api_grants.sql")).await;
    run_sql(&pool, include_str!("../../../../scripts/sql/166_seller_api_key_binding.sql")).await;
    // 171, in its place: the connector reads a listing's change number and answers with it, so without
    // the column every write of the flow below fails inside the store.
    run_sql(&pool, seller_schema::LISTING_REVISION_SQL).await;
    // The event position, before the application reads the log by it.
    run_sql(
        &pool,
        include_str!("../../../../scripts/sql/178_seller_event_position.sql"),
    )
    .await;
    // The batching state of 182, which the delivery worker's statements name. Only the columns
    // and the two indexes, not the file: 179's function is not installed here, because this case
    // drives the application's own log path (`LOG_SQL`) and not the trigger's.
    run_sql(
        &pool,
        "alter table public.seller_api_grants
           add column if not exists batch_delivery boolean not null default false,
           add column if not exists webhook_claimed_at timestamptz,
           add column if not exists webhook_retry_at timestamptz,
           add column if not exists webhook_failures smallint not null default 0;
         alter table public.seller_webhook_deliveries
           add column if not exists rank smallint not null default 0,
           add column if not exists delivered_via text not null default 'push';
         create index if not exists seller_webhook_deliveries_pending_grant_idx
           on public.seller_webhook_deliveries (grant_id, rank, available_at, id)
           where delivered_at is null and attempts < 8;
         create index if not exists seller_webhook_deliveries_grant_open_idx
           on public.seller_webhook_deliveries (grant_id, event_pk)
           where delivered_at is null;",
    )
    .await;
    // 199, last of the ones that name the grants table: `authenticate` asks every grant for its own
    // end date, so a schema without the column answers no token at all.
    run_sql(&pool, seller_schema::TOOL_SIGN_IN_SQL).await;
    run_sql(&pool, "drop table if exists public.seller_pricing_group_members, public.seller_pricing_groups cascade;").await;
    run_sql(&pool, include_str!("../../../../scripts/sql/138_seller_pricing_groups.sql")).await;
    let mine: uuid::Uuid = sqlx::query_scalar(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_name, seller_country, price_pkn, quantity_available, location, card_name) \
         values ('220962', 'seller-1', 'alice', 'IT', 400, 3, 'BIN-07', 'Espurr') returning id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let theirs: uuid::Uuid = sqlx::query_scalar(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_country, price_pkn, quantity_available, location) \
         values ('220962', 'seller-2', 'DE', 400, 5, 'OTHER-BOX') returning id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();

    let state = DomainState::with_pools(CommerceConfig::default(), pool.clone(), pool.clone(), None, Arc::new(UidToken), None);
    let app = pokoin_commerce::router(state.clone());

    // --- the seller creates a Card Rails token ------------------------------
    let (status, created) = call(&app, "POST", "/api/seller-api-grants", "seller-1", json!({"action":"create","client":"Card Rails"})).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let token = created["token"].as_str().unwrap().to_string();
    let secret = created["sharedSecret"].as_str().unwrap().to_string();
    let grant_id = created["grant"]["id"].as_str().unwrap().to_string();
    assert!(token.starts_with("pkn_"));
    assert_eq!(created["grant"]["scope"], "cardrails:stock");

    // Only the hash is stored, and the list never shows the token again.
    let stored: (String, Value) = sqlx::query_as("select token_hash, shared_secret from public.seller_api_grants").fetch_one(&pool).await.unwrap();
    assert_eq!(stored.0, seller_api::token_hash(&token));
    assert!(!stored.1.to_string().contains(&secret), "the shared secret is encrypted at rest");
    let (_, listed) = call(&app, "GET", "/api/seller-api-grants", "seller-1", Value::Null).await;
    assert_eq!(listed["grants"].as_array().unwrap().len(), 1);
    assert!(!listed.to_string().contains(&token) && !listed.to_string().contains(&secret));
    let (_, others) = call(&app, "GET", "/api/seller-api-grants", "seller-2", Value::Null).await;
    assert_eq!(others["grants"], json!([]));

    // --- the tool connects --------------------------------------------------
    let (status, _) = connector(&app, "pkn_not-a-real-token", json!({"action":"connect"})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // A sign-in token is not a grant, and a grant is not a sign-in.
    let (status, _) = connector(&app, "seller-1", json!({"action":"connect"})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call(&app, "GET", "/api/seller-api-grants", &token, Value::Null).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // The cm-undercut bulk read takes the same grant auth on both paths.
    let cm = json!({"action":"cm-undercut","listings":true});
    let (status, _) = connector(&app, "pkn_not-a-real-token", cm.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call(&app, "POST", "/api/seller-api/v1", "seller-1", cm.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, info) = connector(&app, &token, json!({"action":"connect"})).await;
    assert_eq!(status, StatusCode::OK, "{info}");
    assert_eq!(info["scope"], "cardrails:stock");
    assert_eq!(info["accountRef"], "seller-1");
    assert_eq!(info["accountName"], "alice");
    assert_eq!(info["cardmarketLinked"], false);
    assert_eq!(info["sharedSecret"], secret);
    assert_eq!(info["locations"], json!([{"label":"BIN-07"}]));
    let (status, settings) = connector(&app, &token, json!({"action":"scan-settings"})).await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(settings["scanSettings"]["language"], "IT");
    assert_eq!(settings["scanSettings"]["storageLabel"], "BIN-07");
    assert_eq!(settings["scanSettings"]["printing"], "Reverse Holo");
    assert_eq!(settings["scanSettings"]["condition"], "PO");
    assert_eq!(settings["scanSettings"]["stack"], 3);
    assert_eq!(settings["scanSettings"]["startPosition"], 42);
    assert_eq!(settings["scanSettings"]["quantity"], 2);
    assert_eq!(settings["scanSettings"]["firstEdition"], true);
    assert_eq!(settings["scanSettings"]["mergeRepeats"], false);
    let (_, refused_settings) = connector(&app, "pkn_not-a-real-token", json!({"action":"scan-settings"})).await;
    assert!(refused_settings.get("scanSettings").is_none());

    // A generic grant works on the generic path only.
    let (_, other) = call(&app, "POST", "/api/seller-api-grants", "seller-1", json!({"action":"create","client":"My Tool"})).await;
    let other_token = other["token"].as_str().unwrap().to_string();
    assert_eq!(other["grant"]["scope"], "seller:stock");
    let (status, refused) = connector(&app, &other_token, json!({"action":"connect"})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    let (status, _) = call(&app, "POST", "/api/seller-api/v1", &other_token, json!({"action":"connect"})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, refused) = connector(&app, &other_token, cm).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    // Past auth on the generic path, the call is validated: exactly one way to pick rows.
    let no_picker = json!({"action":"cm-undercut"});
    let (status, invalid) = call(&app, "POST", "/api/seller-api/v1", &other_token, no_picker).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");
    let two_pickers = json!({"action":"cm-undercut","listings":true,"items":[{}]});
    let (status, invalid) = connector(&app, &token, two_pickers).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid}");

    // --- webhook registration, like CardTrader's PATCH /app -----------------
    let (status, _) = connector(&app, &token, json!({"action":"webhook","url":"http://hooks.example.com/x"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = connector(&app, &token, json!({"action":"webhook","url":"https://127.0.0.1/x"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, hook) = connector(&app, &token, json!({"action":"webhook","url":"https://hooks.example.com/x?workspace=w1"})).await;
    assert_eq!(status, StatusCode::OK, "{hook}");
    assert_eq!(hook["webhookUrl"], "https://hooks.example.com/x?workspace=w1");
    assert_eq!(hook["sharedSecret"], secret);

    // --- listings and stock -------------------------------------------------
    let (_, page) = connector(&app, &token, json!({"action":"listings"})).await;
    assert_eq!(page["listings"].as_array().unwrap().len(), 1, "{page}");
    assert_eq!(page["listings"][0]["listingId"], mine.to_string());
    assert_eq!(page["listings"][0]["quantity"], 3);
    assert_eq!(page["listings"][0]["priceEurCents"], 200);

    let stock = |quantity: i64, id: uuid::Uuid| json!({"action":"stock","channel":"pokoin","listingId":id.to_string(),"targetQuantity":quantity,"idempotencyKey":"k"});
    let (status, set) = connector(&app, &token, stock(1, mine)).await;
    assert_eq!(status, StatusCode::OK, "{set}");
    assert_eq!((set["confirmed"].clone(), set["quantity"].clone(), set["changed"].clone()), (json!(true), json!(1), json!(true)));
    let (_, again) = connector(&app, &token, stock(1, mine)).await;
    assert_eq!((again["confirmed"].clone(), again["quantity"].clone(), again["changed"].clone()), (json!(true), json!(1), json!(false)));
    // Another seller's listing does not exist for this grant.
    let (status, _) = connector(&app, &token, stock(1, theirs)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(count(&pool, "select quantity_available::bigint from public.marketplace_user_listings where seller_uid = 'seller-2'").await, 5);
    let (status, _) = connector(&app, &token, stock(100, mine)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, _) = connector(&app, &token, json!({"action":"stock","channel":"cardmarket","listingId":mine.to_string(),"targetQuantity":1})).await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Out of stock pauses the listing; stock coming back puts it on sale.
    let (_, empty) = connector(&app, &token, stock(0, mine)).await;
    assert_eq!((empty["quantity"].clone(), empty["status"].clone()), (json!(0), json!("paused")), "{empty}");
    let (_, back) = connector(&app, &token, stock(2, mine)).await;
    assert_eq!((back["quantity"].clone(), back["status"].clone()), (json!(2), json!("active")), "{back}");

    // --- every change is an event, queued once per grant with a webhook -----
    drain(&state).await;
    settled(&pool).await;
    let (_, log) = call(&app, "POST", "/api/seller-api/v1", &token, json!({"action":"events"})).await;
    let events = log["events"].as_array().unwrap();
    assert_eq!(events.len(), 3, "{log}");
    assert!(events.iter().all(|event| event["cause"] == "listing.update" && event["object_id"] == mine.to_string()));
    assert_eq!(events.iter().map(|event| event["data"]["quantity"].clone()).collect::<Vec<_>>(), vec![json!(1), json!(0), json!(2)]);
    // Only the Card Rails grant has a webhook URL.
    assert_eq!(count(&pool, "select count(*) from public.seller_webhook_deliveries").await, 3);
    assert_eq!(
        count(&pool, &format!("select count(*) from public.seller_webhook_deliveries where grant_id = '{grant_id}' and delivered_at is null")).await,
        3
    );
    // The body that will be posted verifies with the secret the tool read.
    let body: String = sqlx::query_scalar("select body from public.seller_api_events order by id limit 1").fetch_one(&pool).await.unwrap();
    let signature = seller_api::sign(body.as_bytes(), &secret);
    assert!(pokoin_external::crypto::verify_webhook_signature(body.as_bytes(), &signature, &secret));
    // Reading past the cursor returns nothing new. The cursor is the pair of halves (3.3), a read
    // from the beginning of a log that holds rows is told so, and the end of the log is named.
    let (_, rest) = call(&app, "POST", "/api/seller-api/v1", &token, json!({"action":"events","cursor":log["cursor"]})).await;
    assert_eq!(rest["events"], json!([]));
    // A read that came back is an acceptance for this grant (3.3): the rows it passed are closed
    // as delivered by read, so the worker is left with nothing it would push twice. The first read
    // above, from the beginning of the log, closed none of them: it promised no row.
    let open = "select count(*) from public.seller_webhook_deliveries where delivered_at is null";
    let by_read =
        "select count(*) from public.seller_webhook_deliveries where delivered_via = 'read'";
    assert_eq!(count(&pool, open).await, 0);
    assert_eq!(count(&pool, by_read).await, 3);
    assert!(
        log["cursor"]
            .as_array()
            .is_some_and(|pair| pair.len() == 2 && pair.iter().all(Value::is_string)),
        "both halves of the cursor travel as text: {log}"
    );
    assert_eq!(
        (log["truncated"].clone(), log["more"].clone()),
        (json!(true), json!(false))
    );
    assert!(
        log["oldest"].as_array().is_some_and(|pair| pair.len() == 2),
        "{log}"
    );
    assert_eq!(log["eventsBeforeGrant"], json!(true));
    assert_eq!(
        (rest["truncated"].clone(), rest["more"].clone()),
        (json!(false), json!(false))
    );
    // A pair that is no pair is a 400 and never reaches the database: two parts, the first digits
    // that fit an unsigned 64-bit number, the second a whole number of 0 or more.
    for bad in [
        json!(["1"]),
        json!(["1", "2", "3"]),
        json!([]),
        json!(["1", -2]),
        json!(["1", 2.5]),
        json!(["1", "two"]),
        json!(["1", null]),
        json!(["ffff", "2"]),
        json!(["18446744073709551616", "2"]),
    ] {
        let body = json!({"action": "events", "cursor": bad.clone()});
        let (status, said) = call(&app, "POST", "/api/seller-api/v1", &token, body).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{bad} is no cursor: {said}"
        );
    }

    // --- a cursor of another database is sent to the beginning ----------------
    // The largest transaction id there is stands above every row of this log and above the first id
    // this server can still be handed out, which is where the last cursor of a restored database
    // stands too: it read rows this log never held. Such a read hands over nothing and answers with
    // the cursor of the beginning, so the read after it is the first read of this log. `more` is the
    // word that this log has rows waiting there.
    let far = "18446744073709551615";
    let (status, elsewhere) = call(
        &app,
        "POST",
        "/api/seller-api/v1",
        &token,
        json!({"action": "events", "cursor": [far, "900"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{elsewhere}");
    assert_eq!(
        elsewhere["events"],
        json!([]),
        "a cursor of another cluster is given no row of this one: {elsewhere}"
    );
    assert_eq!(
        elsewhere["cursor"],
        json!(["0", "0"]),
        "and it is sent to the beginning here"
    );
    assert_eq!(
        (elsewhere["truncated"].clone(), elsewhere["more"].clone()),
        (json!(true), json!(true)),
        "the history it reads is gone, and rows of this log stand at the beginning"
    );
    assert!(
        elsewhere["oldest"]
            .as_array()
            .is_some_and(|pair| pair.len() == 2),
        "the oldest row here is still named: {elsewhere}"
    );
    settled(&pool).await;
    let (status, fresh) = call(
        &app,
        "POST",
        "/api/seller-api/v1",
        &token,
        json!({"action": "events", "cursor": elsewhere["cursor"].clone()}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{fresh}");
    assert_eq!(
        fresh["events"].as_array().unwrap().len(),
        3,
        "the read it was sent to brings this log, whole: {fresh}"
    );
    assert_eq!(fresh["more"], json!(false), "{fresh}");

    // The same cursor over a log that holds nothing: a restore can come with no rows at all, and the
    // cursor is foreign whether or not anything was lost. `more` is `false`, because there is no
    // beginning here with rows waiting.
    let (status, spare) = call(
        &app,
        "POST",
        "/api/seller-api-grants",
        "seller-9",
        json!({"action": "create", "client": "Card Rails"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{spare}");
    let spare_token = spare["token"].as_str().unwrap().to_string();
    let (status, nothing) = call(
        &app,
        "POST",
        "/api/seller-api/v1",
        &spare_token,
        json!({"action": "events", "cursor": [far, "900"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{nothing}");
    assert_eq!(nothing["events"], json!([]), "{nothing}");
    assert_eq!(
        nothing["cursor"],
        json!(["0", "0"]),
        "the beginning, which is where it is sent"
    );
    assert_eq!(nothing["oldest"], Value::Null, "no row to name");
    assert_eq!(
        (nothing["truncated"].clone(), nothing["more"].clone()),
        (json!(true), json!(false)),
        "foreign still, and nothing stands at the beginning"
    );
    let (status, empty) = call(
        &app,
        "POST",
        "/api/seller-api/v1",
        &spare_token,
        json!({"action": "events", "cursor": nothing["cursor"].clone()}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{empty}");
    assert_eq!(
        (
            empty["events"].clone(),
            empty["more"].clone(),
            empty["truncated"].clone()
        ),
        (json!([]), json!(false), json!(false)),
        "and the read from the beginning of an empty log is the whole of it"
    );

    // --- an unreadable body is passed, never stood on -------------------------
    // A row whose json cannot be parsed is not skipped backwards: the cursor moves past it, the row
    // is not emitted, and the answer says `truncated`, which is what tells the tool to read
    // `listings` in full. Held at such a row a reader is handed the same row on every read and never
    // sees what stands behind it. `more` says rows past this page and nothing else.
    // `e.transaction`, not a bare `transaction`: the select list makes the text of the position an
    // output column of that name, and a bare name in `order by` is the output column first — ordered as
    // text this list is 9, 99, 100, and the row picked out of the middle of it is not the middle event.
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "select e.id, e.transaction::text from public.seller_api_events e \
         order by e.transaction, e.id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 3, "{rows:?}");
    sqlx::query("update public.seller_api_events set body = 'not json' where id = $1")
        .bind(rows[1].0)
        .execute(&pool)
        .await
        .unwrap();
    settled(&pool).await;
    let (status, broken) = call(
        &app,
        "POST",
        "/api/seller-api/v1",
        &token,
        json!({"action": "events"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{broken}");
    let kept = broken["events"].as_array().unwrap();
    assert_eq!(
        kept.len(),
        2,
        "the row between the good ones is missing: {broken}"
    );
    assert_eq!(
        kept.iter()
            .map(|event| event["data"]["quantity"].clone())
            .collect::<Vec<_>>(),
        vec![json!(1), json!(2)],
        "the two good rows come back, in order"
    );
    assert_eq!(
        (broken["truncated"].clone(), broken["more"].clone()),
        (json!(true), json!(false)),
        "a row passed is a row not delivered, which is what `truncated` says"
    );
    assert_eq!(
        broken["cursor"],
        json!([rows[2].1.clone(), rows[2].0.to_string()]),
        "the cursor stands past all three rows, the unreadable one included"
    );
    // The same log read from a cursor that stands inside it. A first read is `truncated` whatever
    // its rows are, because the cursor is below the oldest row; a cursor at that oldest row is not
    // below anything, so the flag on this answer can only come from the body this read passed.
    let (status, middle) = call(
        &app,
        "POST",
        "/api/seller-api/v1",
        &token,
        json!({"action": "events", "cursor": [rows[0].1.clone(), rows[0].0.to_string()]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{middle}");
    assert_eq!(
        middle["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|event| event["data"]["quantity"].clone())
            .collect::<Vec<_>>(),
        vec![json!(2)],
        "the row behind the unreadable one comes back, and that row is not emitted: {middle}"
    );
    assert_eq!(
        (middle["truncated"].clone(), middle["more"].clone()),
        (json!(true), json!(false)),
        "nothing else sets `truncated` here: the passed body alone says it"
    );
    assert_eq!(
        middle["cursor"],
        json!([rows[2].1.clone(), rows[2].0.to_string()]),
        "and its cursor stands past all three rows as well"
    );
    let (status, after) = call(
        &app,
        "POST",
        "/api/seller-api/v1",
        &token,
        json!({"action": "events", "cursor": broken["cursor"].clone()}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{after}");
    assert_eq!(after["events"], json!([]), "nothing is repeated");
    assert_eq!(
        (after["truncated"].clone(), after["more"].clone()),
        (json!(false), json!(false)),
        "from there the log is at its end again"
    );

    // --- list a card, at most once per key ----------------------------------
    let item = json!({"id":"cr_1","identity":{"game":"pokemon","name":"Sylveon","setName":"Verified expansion","number":"017/100","art":"https://cdn.pokoin.com/verified.jpg","publicId":"555001"},"language":"EN","condition":"NM","finish":"standard","quantity":2,"price":3.5,"currency":"EUR","location":"BIN-09"});
    let (status, listed) = connector(&app, &token, json!({"action":"list","channel":"pokoin","item":item.clone(),"idempotencyKey":"list:cr_1"})).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!((listed["confirmed"].clone(), listed["created"].clone(), listed["stockMode"].clone()), (json!(true), json!(true), json!("absolute")));
    let (_, relisted) = connector(&app, &token, json!({"action":"list","channel":"pokoin","item":item.clone(),"idempotencyKey":"list:cr_1"})).await;
    assert_eq!((relisted["listingId"].clone(), relisted["created"].clone()), (listed["listingId"].clone(), json!(false)));
    assert_eq!(count(&pool, "select count(*) from public.marketplace_user_listings where seller_uid = 'seller-1'").await, 2);
    let row: (String, i32, String, String, f64) = sqlx::query_as(
        "select card_id, quantity_available, seller_country, location, price_pkn::float8 from public.marketplace_user_listings where card_id = '555001'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row, ("555001".into(), 2, "IT".into(), "BIN-09".into(), 700.0));
    let metadata: (String, String, String, String) = sqlx::query_as("select card_name,set_name,collector_number,card_image_url from marketplace_user_listings where card_id='555001'").fetch_one(&pool).await.unwrap();
    assert_eq!(metadata,("Sylveon".into(),"Verified expansion".into(),"017/100".into(),"https://cdn.pokoin.com/verified.jpg".into()));
    // An item with no Pokoin card id is refused and its key stays free.
    let (status, unmapped) = connector(&app, &token, json!({"action":"list","item":{"identity":{"name":"?"},"quantity":1,"price":1},"idempotencyKey":"list:cr_2"})).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{unmapped}");
    assert_eq!(count(&pool, "select count(*) from public.seller_api_listing_keys").await, 1);

    // --- sales --------------------------------------------------------------
    let sale = json!({"orderId":"o1","listingId":mine.to_string(),"cardId":"220962","cardName":"Espurr","sellerUid":"seller-1","quantity":1,"unitPricePkn":400,"currency":"PKN","condition":"NM","language":"EN"});
    let foreign = json!({"orderId":"o1","listingId":theirs.to_string(),"cardId":"220962","sellerUid":"seller-2","quantity":4,"unitPricePkn":400,"currency":"PKN"});
    seller_api::log_order_paid(&state, "o1", &[sale.clone(), foreign.clone()]).await;
    // A retried fulfilment logs the order once.
    seller_api::log_order_paid(&state, "o1", &[sale, foreign]).await;
    settled(&pool).await;
    let (_, sales) = connector(&app, &token, json!({"action":"sales"})).await;
    let orders = sales["orders"].as_array().unwrap();
    assert_eq!(orders.len(), 1, "{sales}");
    assert_eq!(
        (
            orders[0]["code"].clone(),
            orders[0]["state"].clone(),
            orders[0]["cancelled"].clone()
        ),
        (json!("o1"), json!("paid"), json!(false))
    );
    // Only this seller's lines, and never the buyer.
    assert_eq!(orders[0]["order_items"].as_array().unwrap().len(), 1);
    assert_eq!(orders[0]["order_items"][0]["listing_id"], mine.to_string());
    assert_eq!(orders[0]["order_items"][0]["quantity"], 1);
    assert!(!sales.to_string().contains("buyer"));
    // The same sale as the flat line Card Rails records.
    assert_eq!(
        sales["sales"],
        json!([{"channel":"pokoin","externalId":mine.to_string(),"quantity":1,"orderRef":"o1","lineId":format!("o1:{mine}:0"),"occurredAt":orders[0]["paid_at"]}])
    );
    seller_api::log_order_cancelled(&state, "o1", "seller-1").await;
    settled(&pool).await;
    let (_, after) = connector(&app, &token, json!({"action":"sales","cursor":sales["cursor"]})).await;
    assert_eq!(after["orders"].as_array().unwrap().len(), 1);
    assert_eq!(after["orders"][0]["cancelled"], true);
    assert_eq!(after["sales"], json!([]), "a cancelled order is not a sale line");
    // seller-2 has no grant: nothing was logged for them.
    assert_eq!(count(&pool, "select count(*) from public.seller_api_events where seller_uid = 'seller-2'").await, 0);

    // --- delivery (opt-in: it posts to the network) --------------------------
    if let Ok(target) = std::env::var("POKOIN_TEST_WEBHOOK_URL") {
        // Every read above has accepted what it passed, so the queue holds closed rows by now. One
        // event of its own, written the way the application writes one, is what the worker takes:
        // a row a cursor read accepted is never pushed again (3.3).
        seller_api::log_event(
            &pool,
            "seller-1",
            "listing:delivery-probe:1",
            "listing.update",
            "Listing",
            "delivery-probe",
            json!({"revision": 1, "quantity": 3}),
            chrono::Utc::now().timestamp_millis(),
        )
        .await
        .unwrap();
        sqlx::query("update public.seller_api_grants set webhook_url = $1 where webhook_url <> ''").bind(&target).execute(&pool).await.unwrap();
        // The grant's own wait stands a grant down after a failed push (2.5). It is cleared between
        // the attempts below, so what this counts is each row attempted once, whatever the
        // receiver answers, and not the waits of one endpoint that will not reply.
        let reset =
            "update public.seller_api_grants set webhook_retry_at = null, webhook_failures = 0";
        // What the worker was left to push: a row a cursor read closed has no answer of the
        // receiver to check, and none was ever owed (3.3).
        let pushed = "select delivered_via, last_status, last_error, delivered_at is not null \
                      from public.seller_webhook_deliveries \
                      where delivered_via = 'push' or delivered_at is null order by id";
        let pending = count(&pool, open).await;
        assert!(pending > 0, "the new event is queued for the grant");
        let mut claimed = 0;
        loop {
            sqlx::query(reset).execute(&pool).await.unwrap();
            if !seller_api::deliver_once(&state).await.expect("deliver") {
                break;
            }
            claimed += 1;
        }
        assert_eq!(claimed, pending, "every due webhook is attempted once");
        let rows: Vec<(String, Option<i32>, Option<String>, bool)> =
            sqlx::query_as(pushed).fetch_all(&pool).await.unwrap();
        for (via, status, error, delivered) in &rows {
            eprintln!("webhook {via} {target}: {status:?} delivered {delivered} {error:?}");
            assert!(status.is_some(), "the receiver answered: {error:?}");
            assert_eq!(*delivered, (200..300).contains(&status.unwrap()));
        }
        // A row that was not accepted is due again later and not now, with the grant's wait
        // cleared: the backoff that holds it is the row's own (2.3).
        sqlx::query(reset).execute(&pool).await.unwrap();
        assert!(!seller_api::deliver_once(&state).await.unwrap());
        sqlx::query("update public.seller_api_grants set webhook_url = 'https://hooks.example.com/x?workspace=w1' where webhook_url <> ''").execute(&pool).await.unwrap();
    }

    // New scans get the same exact-facet sold minimum, otherwise the CardTrader tile minimum.
    run_sql(&pool,"DROP TABLE IF EXISTS cardtrader_sold_daily; CREATE TABLE cardtrader_sold_daily(blueprint_id bigint,condition text,language text,reverse bool,first_edition bool,graded bool,sold_qty int,min_pkn numeric,observed_day date); INSERT INTO cardtrader_sold_daily VALUES(370796,'NM','IT',false,false,false,1,38,current_date);").await;
    run_sql(&pool,"CREATE OR REPLACE VIEW cheapest_homepage_cache_blueprint AS SELECT 370796::bigint AS blueprint_id,'cardtrader'::text AS provider,44::numeric AS cheapest_price_pkn;").await;
    let (_, quotes)=connector(&app,&token,json!({"action":"sold-prices","items":[
      {"id":"it","identity":{"publicId":"741592"},"condition":"NM","language":"IT"},
      {"id":"en","identity":{"publicId":"741592"},"condition":"NM","language":"EN"},
      {"id":"absent","identity":{"publicId":"2"},"condition":"NM","language":"IT"}]})).await;
    // Net of CardTrader's commission: €0.19 sold nets €0.1778, €0.22 tile nets €0.2066.
    assert_eq!(quotes["prices"][0]["minEurCents"],18);assert_eq!(quotes["prices"][0]["priceSource"],"sold_exact_30d");
    assert_eq!(quotes["prices"][1]["minEurCents"],21);assert_eq!(quotes["prices"][1]["priceSource"],"cardtrader_tile_minimum");
    assert_eq!(quotes["prices"][2]["minEurCents"],Value::Null);

    // Unpriced stock is inventory, never a free public sale; retries and restocks preserve it.
    run_sql(&pool, include_str!("../../../../scripts/sql/118_unpriced_paused_inventory.sql")).await;
    let body=json!({"action":"list","idempotencyKey":"unpriced-copy","item":{
      "identity":{"publicId":"741592","game":"pokemon"},"quantity":2,"priceEurCents":0,
      "status":"paused","condition":"NM","language":"IT","printing":"Reverse Holo",
      "firstEdition":true,"location":"box·2·42"}});
    let (status, saved)=connector(&app,&token,body.clone()).await;
    assert_eq!(status,StatusCode::OK,"{saved}");let id=saved["listingId"].as_str().unwrap();
    let (_,again)=connector(&app,&token,body).await;assert_eq!(again["listingId"],id);assert_eq!(again["created"],false);
    let row:Value=sqlx::query_scalar("SELECT to_jsonb(l) FROM marketplace_user_listings l WHERE id=$1").bind(uuid::Uuid::parse_str(id).unwrap()).fetch_one(&pool).await.unwrap();
    assert_eq!(row["status"],"paused");assert_eq!(row["price_pkn"],0);assert_eq!(row["reverse"],true);
    assert_eq!(row["first_edition"],true);assert_eq!(row["location"],"box·2·42");
    let (_,empty)=connector(&app,&token,json!({"action":"stock","listingId":id,"targetQuantity":0})).await;
    assert_eq!(empty["quantity"],0);
    let (status,restock)=connector(&app,&token,json!({"action":"stock","listingId":id,"targetQuantity":2})).await;
    assert_eq!(status,StatusCode::OK,"{restock}");assert_eq!(restock["status"],"paused");
    assert!(sqlx::query("UPDATE marketplace_user_listings SET status='active' WHERE id=$1").bind(uuid::Uuid::parse_str(id).unwrap()).execute(&pool).await.is_err());
    // Pricing it puts it on sale: it was paused only for want of a price
    // (the 2026-10-20 Card Rails Riftbound rows). Repeating it changes nothing.
    let price_it = json!({"action":"update","listingId":id,"item":{"priceEurCents":120}});
    let (status, priced) = connector(&app, &token, price_it.clone()).await;
    assert_eq!(status, StatusCode::OK, "{priced}");
    assert_eq!((priced["changed"].clone(), priced["listing"]["status"].clone()), (json!(true), json!("active")), "{priced}");
    let (_, repeat) = connector(&app, &token, price_it).await;
    assert_eq!(repeat["changed"], false, "{repeat}");
    // A listing the seller paused with a price on it stays paused when repriced.
    sqlx::query("UPDATE marketplace_user_listings SET status='paused' WHERE id=$1").bind(uuid::Uuid::parse_str(id).unwrap()).execute(&pool).await.unwrap();
    let (_, held) = connector(&app, &token, json!({"action":"update","listingId":id,"item":{"priceEurCents":130}})).await;
    assert_eq!(held["listing"]["status"], "paused", "{held}");

    // --- list idempotency: a crash after the claim, and two attempts at once --
    // A claimed key with no row (the process died before the insert) is
    // created by the next attempt, not answered "in doubt" for ever.
    let grant_uuid = uuid::Uuid::parse_str(&grant_id).unwrap();
    sqlx::query("insert into public.seller_api_listing_keys (grant_id, idempotency_key) values ($1, 'crashed-claim')")
        .bind(grant_uuid).execute(&pool).await.unwrap();
    let copy = |key: &str, cents: i64| json!({"action":"list","idempotencyKey":key,"item":{
        "identity":{"publicId":"741592","game":"pokemon"},"quantity":1,"priceEurCents":cents,"condition":"NM","language":"IT"}});
    let (status, recovered) = connector(&app, &token, copy("crashed-claim", 150)).await;
    assert_eq!((status, recovered["created"].clone()), (StatusCode::OK, json!(true)), "{recovered}");
    let (_, replay) = connector(&app, &token, copy("crashed-claim", 150)).await;
    assert_eq!((replay["listingId"].clone(), replay["created"].clone()), (recovered["listingId"].clone(), json!(false)));
    // Two attempts with one key at once: one row, both answer it.
    let (first, second) = tokio::join!(connector(&app, &token, copy("race-1", 160)), connector(&app, &token, copy("race-1", 160)));
    assert_eq!(first.0, StatusCode::OK, "{}", first.1);
    assert_eq!(second.0, StatusCode::OK, "{}", second.1);
    assert_eq!(first.1["listingId"], second.1["listingId"]);
    assert_eq!(count(&pool, "select count(*) from public.marketplace_user_listings where card_id = '741592' and price_pkn = 320").await, 1);
    assert_eq!(count(&pool, "select count(*) from public.marketplace_user_listings where card_id = '741592' and price_pkn = 300").await, 1);
    assert_eq!(count(&pool, "select count(*) from public.seller_api_listing_keys where listing_id is null").await, 0);

    // --- update changes only what it carries; repeats change nothing --------
    let update = |item: Value, listing: &uuid::Uuid| {
        json!({"action":"update","channel":"pokoin","listingId":listing.to_string(),"item":item})
    };
    let change = json!({"priceEurCents":250,"condition":"sp","language":"it","printing":"Reverse Holo","signed":true,"location":"BOX-9"});
    let (status, upd) = connector(&app, &token, update(change.clone(), &mine)).await;
    assert_eq!(status, StatusCode::OK, "{upd}");
    assert_eq!((upd["confirmed"].clone(), upd["changed"].clone(), upd["listingId"].clone()), (json!(true), json!(true), json!(mine.to_string())));
    assert_eq!(upd["listing"]["priceEurCents"], 250);
    assert_eq!(upd["listing"]["condition"], "SP");
    assert_eq!(upd["listing"]["language"], "IT");
    assert_eq!(upd["listing"]["reverse"], true);
    assert_eq!(upd["listing"]["signed"], true);
    assert_eq!(upd["listing"]["altered"], false);
    assert_eq!(upd["listing"]["location"], "BOX-9");
    assert_eq!(upd["listing"]["status"], "active");
    let row: (f64, String, bool) = sqlx::query_as(
        "select price_pkn::float8, condition, reverse from public.marketplace_user_listings where id = $1",
    )
    .bind(mine)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(row, (500.0, "SP".into(), true));
    // The same update again: the listing already looks like that.
    let (_, again) = connector(&app, &token, update(change, &mine)).await;
    assert_eq!(again["changed"], false, "{again}");
    assert_eq!(again["listing"]["priceEurCents"], 250);
    // priceEurCents 0 is unpriced inventory: pause it, never touch the price.
    let (_, unpriced) = connector(&app, &token, update(json!({"priceEurCents":0}), &mine)).await;
    assert_eq!(unpriced["changed"], true, "{unpriced}");
    assert_eq!(unpriced["listing"]["status"], "paused");
    assert_eq!(unpriced["listing"]["priceEurCents"], 250);
    let price: f64 = sqlx::query_scalar("select price_pkn::float8 from public.marketplace_user_listings where id = $1")
        .bind(mine)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(price, 500.0);
    // Unknown and foreign listings do not exist for this grant.
    let (status, missing) = connector(&app, &token, update(json!({"location":"X"}), &uuid::Uuid::new_v4())).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{missing}");
    assert_eq!(missing["code"], "listing_not_found");
    let (status, _) = connector(&app, &token, update(json!({"location":"X"}), &theirs)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    // A removed listing answers listing_removed.
    let gone: uuid::Uuid = sqlx::query_scalar(
        "insert into public.marketplace_user_listings (card_id, seller_uid, price_pkn, quantity_available, status) \
         values ('220962', 'seller-1', 400, 0, 'inactive') returning id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let (status, removed) = connector(&app, &token, update(json!({"location":"X"}), &gone)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{removed}");
    assert_eq!(removed["code"], "listing_removed");

    // --- unlist is the seller UI's delete: inactive, quantity 0, idempotent -
    let (_, unlisted) = connector(&app, &token, json!({"action":"unlist","listingId":mine.to_string()})).await;
    assert_eq!((unlisted["confirmed"].clone(), unlisted["changed"].clone()), (json!(true), json!(true)), "{unlisted}");
    let row: (String, i32) = sqlx::query_as("select status, quantity_available from public.marketplace_user_listings where id = $1")
        .bind(mine)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(row, ("inactive".into(), 0));
    let (_, again) = connector(&app, &token, json!({"action":"unlist","listingId":mine.to_string()})).await;
    assert_eq!((again["confirmed"].clone(), again["changed"].clone()), (json!(true), json!(false)));
    // Updating it now answers listing_removed, like any other removed listing.
    let (status, removed) = connector(&app, &token, update(json!({"location":"X"}), &mine)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{removed}");
    assert_eq!(removed["code"], "listing_removed");
    let (status, _) = connector(&app, &token, json!({"action":"unlist","listingId":theirs.to_string()})).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // --- every listing names its tool item ----------------------------------
    // This section lists its own item so it does not depend on what the
    // earlier steps left visible: a bare `listings` call answers one page
    // (a missing limit reads as 1 today), so the page is read with an
    // explicit limit and a real tool walks the cursor.
    let ext = json!({"action":"list","channel":"pokoin","item":item.clone(),"idempotencyKey":"cardrails:cr_ext"});
    let (status, saved) = connector(&app, &token, ext).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["created"], json!(true));
    let (_, page) = connector(&app, &token, json!({"action":"listings","limit":500})).await;
    let entries = page["listings"].as_array().unwrap();
    let relisted = entries.iter().find(|l| l["listingId"] == saved["listingId"]).expect("the listed card");
    assert_eq!(relisted["externalKey"], "cardrails:cr_ext");
    assert_eq!(relisted["signed"], false);
    assert_eq!(relisted["altered"], false);
    // The update response carries the same external key and the flags.
    let cr_id = uuid::Uuid::parse_str(relisted["listingId"].as_str().unwrap()).unwrap();
    let (_, moved) = connector(&app, &token, update(json!({"location":"BIN-12"}), &cr_id)).await;
    assert_eq!(moved["changed"], true, "{moved}");
    assert_eq!(moved["listing"]["externalKey"], "cardrails:cr_ext");
    assert!(moved["listing"]["signed"].is_boolean() && moved["listing"]["altered"].is_boolean());

    // --- the owner's book names each row's origin ---------------------------
    // A `created` key on a cardrails grant marks a connector row, whatever the
    // idempotency key reads like (docs/INVENTORY_ORIGIN.md); the hand-made row
    // stays Pokoin.
    run_sql(&pool, include_str!("../../../../scripts/sql/137_seller_api_listing_keys_listing_idx.sql")).await;
    let (status, book) = call(&app, "GET", "/api/marketplace-listings?sellerUid=seller-1&nativeOnly=1&limit=500", "seller-1", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{book}");
    let origin_of = |id: &Value| book["listings"].as_array().unwrap().iter().find(|l| &l["id"] == id).map(|l| l["origin"].clone());
    assert_eq!(origin_of(&saved["listingId"]), Some(json!("cardrails")), "{book}");
    assert_eq!(origin_of(&listed["listingId"]), Some(json!("cardrails")), "{book}");
    assert_eq!(origin_of(&json!(mine.to_string())), Some(json!("pokoin")));
    assert!(!book.to_string().contains("cardrails_key"));

    // The pricing-group rules (one pricer) are price_ownership_flow.rs.

    // --- a copy of CardTrader stock the shelf already has ------------------
    // The CardTrader import listed product 456705610; a tool holding the same
    // CardTrader stock lists its copy of it. Pokoin answers the imported
    // listing instead of creating a second one (the 2026-10-22 duplicates).
    let imported: uuid::Uuid = sqlx::query_scalar(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_country, price_pkn, quantity_available, language, \
           source, source_listing_id, location) \
         values ('806382', 'seller-1', 'IT', 8767, 1, 'JP', 'cardtrader_seller_import', 'ct:456705610', 'HYPERBEAM BINDER·1') returning id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let pushed: uuid::Uuid = sqlx::query_scalar(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_country, price_pkn, quantity_available) \
         values ('806384', 'seller-1', 'IT', 900, 1) returning id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    // A product the seller pushed to CardTrader: linked, with no import id.
    sqlx::query("insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, listing_id, origin) values ('seller-1', '777', $1, 'push')")
        .bind(pushed).execute(&pool).await.unwrap();
    let ct_copy = |key: &str, product: Value| {
        json!({"action":"list","channel":"pokoin","idempotencyKey":key,"item":{
        "identity":{"publicId":"806382","game":"pokemon"},"quantity":1,"priceEurCents":4793,"condition":"NM","language":"JP",
        "ctProductId":product}})
    };
    let (status, matched) =
        connector(&app, &token, ct_copy("cardrails:cr_ct1", json!(456705610))).await;
    assert_eq!(status, StatusCode::OK, "{matched}");
    assert_eq!(
        (
            matched["listingId"].clone(),
            matched["created"].clone(),
            matched["matched"].clone()
        ),
        (
            json!(imported.to_string()),
            json!(false),
            json!("cardtrader_product")
        ),
    );
    // The retry answers the same listing through its now-bound key.
    let (_, again) = connector(
        &app,
        &token,
        ct_copy("cardrails:cr_ct1", json!("456705610")),
    )
    .await;
    assert_eq!(
        (again["listingId"].clone(), again["created"].clone()),
        (json!(imported.to_string()), json!(false))
    );
    // A product linked by a push (no import id) matches too.
    let (_, linked) = connector(&app, &token, ct_copy("cardrails:cr_ct2", json!("777"))).await;
    assert_eq!(linked["listingId"], pushed.to_string(), "{linked}");
    // No price, quantity or location was overwritten, and nothing new exists.
    assert_eq!(
        count(
            &pool,
            "select count(*) from public.marketplace_user_listings where card_id = '806382'"
        )
        .await,
        1
    );
    assert_eq!(count(&pool, "select price_pkn::bigint from public.marketplace_user_listings where card_id = '806382'").await, 8767);
    // The match writes nothing the item carried either: the import's own
    // quantity and location still stand, so a tool that sends its whole item
    // on every sync cannot quietly restock or move a shelf listing.
    assert_eq!(
        count(
            &pool,
            "select quantity_available::bigint from public.marketplace_user_listings where card_id = '806382'"
        )
        .await,
        1
    );
    assert_eq!(
        shelf_text(
            &pool,
            "select location from public.marketplace_user_listings where card_id = '806382'"
        )
        .await,
        "HYPERBEAM BINDER·1"
    );
    let untouched: uuid::Uuid = sqlx::query_scalar(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_country, price_pkn, quantity_available, location, \
           source, source_listing_id) \
         values ('806390', 'seller-1', 'IT', 4321, 7, 'TIN·9', 'cardtrader_seller_import', 'ct:2600000001') returning id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let (status, quiet) = connector(
        &app,
        &token,
        json!({"action":"list","channel":"pokoin","idempotencyKey":"cardrails:cr_ct6","item":{
        "identity":{"publicId":"806390","game":"pokemon"},"quantity":2,"priceEurCents":10000,
        "condition":"EX","language":"EN","location":"BIN-7","ctProductId":"2600000001"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{quiet}");
    assert_eq!(
        (
            quiet["listingId"].clone(),
            quiet["created"].clone(),
            quiet["matched"].clone()
        ),
        (
            json!(untouched.to_string()),
            json!(false),
            json!("cardtrader_product")
        )
    );
    assert_eq!(
        count(
            &pool,
            "select count(*) from public.marketplace_user_listings where card_id = '806390'"
        )
        .await,
        1
    );
    assert_eq!(
        shelf_text(
            &pool,
            "select quantity_available::text || '|' || location || '|' || condition || '|' || price_pkn::text \
               from public.marketplace_user_listings where source_listing_id = 'ct:2600000001'"
        )
        .await,
        "7|TIN·9|NM|4321"
    );
    // A matched item never reaches the pricing checks: the unknown group a
    // new listing cannot name asks nothing of the shelf listing, and the
    // answer carries no pricing field at all.
    let other_product: uuid::Uuid = sqlx::query_scalar(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_country, price_pkn, \
           source, source_listing_id) \
         values ('806392', 'seller-1', 'IT', 1500, 'cardtrader_seller_import', 'ct:2600000002') returning id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let unknown_group = "22222222-2222-2222-2222-222222222222";
    let (status, skipped) = connector(
        &app,
        &token,
        json!({"action":"list","channel":"pokoin","idempotencyKey":"cardrails:cr_ct7","pricingGroupId":unknown_group,
        "item":{"identity":{"publicId":"806392","game":"pokemon"},"quantity":1,"priceEurCents":4793,
        "ctProductId":"2600000002"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{skipped}");
    assert_eq!(
        (
            skipped["listingId"].clone(),
            skipped["created"].clone(),
            skipped["matched"].clone()
        ),
        (
            json!(other_product.to_string()),
            json!(false),
            json!("cardtrader_product")
        )
    );
    assert!(
        !skipped.to_string().contains("pricing") && skipped["priced"].is_null(),
        "{skipped}"
    );
    // The same unknown group is refused for an item that is not a copy of a
    // product on the shelf, and claims no key.
    let (status, refused) = connector(
        &app,
        &token,
        json!({"action":"list","channel":"pokoin","idempotencyKey":"cardrails:cr_ct8","pricingGroupId":unknown_group,
        "item":{"identity":{"publicId":"806396","game":"pokemon"},"quantity":1,"priceEurCents":4793}}),
    )
    .await;
    assert_eq!(
        (status, refused["code"].clone()),
        (StatusCode::BAD_REQUEST, json!("pricing_group_unknown")),
        "{refused}"
    );
    // Another seller's import of that product is not this seller's shelf.
    sqlx::query(
        "update public.marketplace_user_listings set seller_uid = 'seller-2' where id = $1",
    )
    .bind(imported)
    .execute(&pool)
    .await
    .unwrap();
    let (_, own) = connector(&app, &token, ct_copy("cardrails:cr_ct3", json!(456705610))).await;
    assert_eq!(own["created"], true, "{own}");
    assert_ne!(own["listingId"], imported.to_string());
    sqlx::query(
        "update public.marketplace_user_listings set seller_uid = 'seller-1' where id = $1",
    )
    .bind(imported)
    .execute(&pool)
    .await
    .unwrap();
    // A copy of a product the shelf does not have yet carries the product's
    // id, so the CardTrader import adopts it instead of adding a second one.
    let (_, fresh) = connector(&app, &token, ct_copy("cardrails:cr_ct4", json!("888"))).await;
    assert_eq!(fresh["created"], true, "{fresh}");
    let fresh_id = uuid::Uuid::parse_str(fresh["listingId"].as_str().unwrap()).unwrap();
    let source: String = sqlx::query_scalar(
        "select source_listing_id from public.marketplace_user_listings where id = $1",
    )
    .bind(fresh_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(source, "ct:888");
    // 144: the database refuses a second shape of one product, whatever writes it.
    run_sql(
        &pool,
        include_str!("../../../../scripts/sql/144_listing_external_identity.sql"),
    )
    .await;
    let import_too = sqlx::query(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_country, price_pkn, source, source_listing_id) \
         values ('806382', 'seller-1', 'IT', 100, 'cardtrader_seller_import', 'ct:888')",
    )
    .execute(&pool)
    .await;
    assert!(import_too
        .unwrap_err()
        .to_string()
        .contains("listing_ct_identity_taken"));
    let second_import = sqlx::query(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_country, price_pkn, source, source_listing_id) \
         values ('806382', 'seller-1', 'IT', 100, 'cardtrader_seller_import', 'ct:456705610')",
    )
    .execute(&pool)
    .await;
    assert!(second_import.is_err(), "one live import per product");
    // Rule 1 by itself: for a product this seller has no listing of at all,
    // the trigger lets both imports through (they are the same kind of row),
    // so the partial unique index is what refuses the second one.
    let import_ct = "insert into public.marketplace_user_listings (card_id, seller_uid, seller_country, price_pkn, source, source_listing_id) \
                     values ('806394', $1, 'IT', 100, 'cardtrader_seller_import', 'ct:2600000003')";
    let first_import = sqlx::query(import_ct).bind("seller-1").execute(&pool).await;
    assert!(
        first_import.is_ok(),
        "a seller's first live import of a free product: {first_import:?}"
    );
    let second_of_one_product = sqlx::query(import_ct).bind("seller-1").execute(&pool).await;
    let index_error = second_of_one_product.unwrap_err().to_string();
    assert!(
        index_error.contains("marketplace_user_listings_ct_import_uidx"),
        "rule 1 is the index, not the trigger: {index_error}"
    );
    // Another seller's import of the same CardTrader product is its own row.
    let other_seller_import = sqlx::query(import_ct).bind("seller-2").execute(&pool).await;
    assert!(
        other_seller_import.is_ok(),
        "the index is per seller: {other_seller_import:?}"
    );
    assert_eq!(
        count(
            &pool,
            "select count(*) from public.marketplace_user_listings \
             where source_listing_id = 'ct:2600000003' and status = 'active'"
        )
        .await,
        2
    );
    let native_too = sqlx::query(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_country, price_pkn, source_listing_id) \
         values ('806382', 'seller-1', 'IT', 100, 'ct:456705610')",
    )
    .execute(&pool)
    .await;
    assert!(native_too
        .unwrap_err()
        .to_string()
        .contains("listing_ct_identity_taken"));
    // Grouped Pokoin copies may still share their product (133).
    sqlx::query(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_country, price_pkn, source_listing_id) \
         values ('806382', 'seller-1', 'IT', 100, 'ct:888')",
    )
    .execute(&pool)
    .await
    .expect("a second grouped copy");
    // Another key of this grant cannot become the same listing.
    let (status, taken) =
        connector(&app, &token, ct_copy("cardrails:cr_ct5", json!(456705610))).await;
    assert_eq!(
        (status, taken["code"].clone()),
        (StatusCode::CONFLICT, json!("ct_product_listed")),
        "{taken}"
    );

    // `listings` names each listing's CardTrader product, so the tool can
    // pair its copies with them before it lists anything.
    let (_, page) = connector(&app, &token, json!({"action":"listings","limit":500})).await;
    let entries = page["listings"].as_array().unwrap();
    let product_of = |id: &uuid::Uuid| {
        entries
            .iter()
            .find(|l| l["listingId"] == id.to_string())
            .map(|l| l["ctProductId"].clone())
    };
    assert_eq!(product_of(&imported), Some(json!("456705610")));
    assert_eq!(product_of(&pushed), Some(json!("777")));
    let plain = entries
        .iter()
        .find(|l| l["externalKey"] == "list:cr_1")
        .expect("the first listed card");
    assert_eq!(plain["ctProductId"], Value::Null);

    // --- a match is not a creation -------------------------------------------
    // A Scan Desk copy the seller also pushed to CardTrader. The call points at
    // a row that was already on the shelf, so it binds a `matched` key: the row
    // keeps the channel that brought it (docs/INVENTORY_ORIGIN.md), the product
    // stays linked as a match (089), and the seller's own book says so.
    run_sql(
        &pool,
        "insert into public.marketplace_search_candidates (card_id) values (807777), (806390) on conflict do nothing",
    )
    .await;
    let scanned: uuid::Uuid = sqlx::query_scalar(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_country, price_pkn, quantity_available, \
           source, source_listing_id, location) \
         values ('807777', 'seller-1', 'IT', 1200, 1, 'pokoin_scan_batch', 'ct:2600000009', 'BIN-07') returning id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let (status, scan_matched) = connector(
        &app,
        &token,
        json!({"action":"list","channel":"pokoin","idempotencyKey":"cardrails:cr_ct9","item":{
            "identity":{"publicId":"807777","game":"pokemon"},"quantity":1,"priceEurCents":1200,
            "condition":"PO","language":"EN","ctProductId":"2600000009"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{scan_matched}");
    assert_eq!(
        (
            scan_matched["listingId"].clone(),
            scan_matched["created"].clone(),
            scan_matched["matched"].clone()
        ),
        (json!(scanned.to_string()), json!(false), json!("cardtrader_product")),
        "{scan_matched}"
    );
    assert_eq!(key_binding(&pool, &grant_id, "cardrails:cr_ct9").await, "matched");
    // The earlier match of an import (cr_ct6) reads as a match too, never as a
    // creation of the connector.
    assert_eq!(key_binding(&pool, &grant_id, "cardrails:cr_ct6").await, "matched");
    assert_eq!(
        shelf_text(
            &pool,
            "select origin from public.marketplace_cardtrader_product_links \
               where seller_uid = 'seller-1' and ct_product_id = '2600000009'"
        )
        .await,
        "match"
    );
    let (_, book) = call(&app, "GET", "/api/marketplace-listings?sellerUid=seller-1&nativeOnly=1&limit=500", "seller-1", Value::Null).await;
    let origin_in = |book: &Value, id: uuid::Uuid| {
        book["listings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id.to_string())
            .map(|row| row["origin"].clone())
    };
    assert_eq!(origin_in(&book, scanned), Some(json!("pokoin")), "{book}");
    assert_eq!(origin_in(&book, untouched), Some(json!("cardtrader")), "{book}");

    // --- a tool's condition aliases are stored canonically -------------------
    // Card Rails sends `PO`, `DMG`, `DAMAGED`; Pokoin's scale says `Poor`. The
    // seller's scan settings still answer `PO`, because that is what the Card
    // Rails validator expects.
    let (_, recond) = connector(&app, &token, update(json!({"condition":"DMG"}), &cr_id)).await;
    assert_eq!(recond["changed"], json!(true), "{recond}");
    assert_eq!(recond["listing"]["condition"], "Poor", "{recond}");
    let (status, settings) = connector(&app, &token, json!({"action":"scan-settings"})).await;
    assert_eq!(status, StatusCode::OK, "{settings}");
    assert_eq!(settings["scanSettings"]["condition"], "PO", "{settings}");

    // --- a revoked token still says which rows it created --------------------
    let (status, third) = call(&app, "POST", "/api/seller-api-grants", "seller-1", json!({"action":"create","client":"Card Rails"})).await;
    assert_eq!(status, StatusCode::OK, "{third}");
    let third_token = third["token"].as_str().unwrap().to_string();
    let third_grant = third["grant"]["id"].as_str().unwrap().to_string();
    let (status, made) = connector(
        &app,
        &third_token,
        json!({"action":"list","channel":"pokoin","idempotencyKey":"cardrails:cr_rev","item":{
            "identity":{"publicId":"555001","game":"pokemon"},"quantity":1,"priceEurCents":500,
            "condition":"PO","language":"EN"}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let made_id = uuid::Uuid::parse_str(made["listingId"].as_str().unwrap()).unwrap();
    assert_eq!(key_binding(&pool, &third_grant, "cardrails:cr_rev").await, "created");
    // `PO` on the way in is `Poor` on the shelf.
    assert_eq!(
        shelf_text(&pool, &format!("select condition from public.marketplace_user_listings where id = '{made_id}'")).await,
        "Poor"
    );
    let (status, _) = call(&app, "POST", "/api/seller-api-grants", "seller-1", json!({"action":"revoke","id":third_grant})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = connector(&app, &third_token, json!({"action":"connect"})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (_, book) = call(&app, "GET", "/api/marketplace-listings?sellerUid=seller-1&nativeOnly=1&limit=500", "seller-1", Value::Null).await;
    assert_eq!(origin_in(&book, made_id), Some(json!("cardrails")), "{book}");

    // --- a re-sign-in moves the connector's keys -----------------------------
    // Card Rails signs in again and gets a new token. The keys it claimed die
    // with the old grant unless they move, and without them it re-lists every
    // card it already listed and forgets the external id it reads back.
    let sign_in_store = PostgresCardRailsCodeStore::new(pokoin_accounts::sql::MarketplaceDb::from_pool(pool.clone()));
    let encryption_key = "11".repeat(32);
    let (old_token, first_grant) = new_seller_grant(&encryption_key).expect("sign-in grant");
    assert!(sign_in_store.replace_sign_in_grant("seller-1", first_grant).await.unwrap());
    let rotated_item = json!({"action":"list","channel":"pokoin","idempotencyKey":"cardrails:rot1","item":{
        "identity":{"publicId":"555001","game":"pokemon"},"quantity":1,"priceEurCents":900,"condition":"NM","language":"EN"}});
    let (status, signed) = connector(&app, &old_token, rotated_item.clone()).await;
    assert_eq!(status, StatusCode::OK, "{signed}");
    let signed_id = uuid::Uuid::parse_str(signed["listingId"].as_str().unwrap()).unwrap();
    let (status, page) = connector(&app, &old_token, json!({"action":"listings","limit":500})).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let key_of = |page: &Value, id: uuid::Uuid| {
        page["listings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["listingId"] == id.to_string())
            .map(|row| row["externalKey"].clone())
    };
    assert_eq!(key_of(&page, signed_id), Some(json!("cardrails:rot1")), "{page}");
    // Signing in again: the previous grant dies and its keys move with it.
    let (new_token, next_grant) = new_seller_grant(&encryption_key).expect("sign-in grant");
    assert!(sign_in_store.replace_sign_in_grant("seller-1", next_grant).await.unwrap());
    let (status, _) = connector(&app, &old_token, json!({"action":"connect"})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "the rotated-away token is dead");
    let (status, _) = connector(&app, &new_token, json!({"action":"connect"})).await;
    assert_eq!(status, StatusCode::OK, "the new sign-in grant is a live cardrails grant");
    let old_sign_in = sign_in_grant(&pool, true).await;
    let live_sign_in = sign_in_grant(&pool, false).await;
    assert!(!old_sign_in.is_empty() && !live_sign_in.is_empty() && old_sign_in != live_sign_in);
    assert_eq!(
        count(&pool, &format!("select count(*) from public.seller_api_listing_keys where grant_id = '{old_sign_in}'")).await,
        0,
        "no key stays on the revoked sign-in grant"
    );
    assert_eq!(
        count(&pool, &format!("select count(*) from public.seller_api_listing_keys where grant_id = '{live_sign_in}'")).await,
        1
    );
    let (status, page) = connector(&app, &new_token, json!({"action":"listings","limit":500})).await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(key_of(&page, signed_id), Some(json!("cardrails:rot1")), "{page}");
    // The idempotency key survived too: the same call answers that listing.
    let (status, replay) = connector(&app, &new_token, rotated_item).await;
    assert_eq!(
        (status, replay["created"].clone(), replay["listingId"].clone()),
        (StatusCode::OK, json!(false), json!(signed_id.to_string())),
        "{replay}"
    );

    // --- removing what one token created -------------------------------------
    let expected = created_count(&pool, &grant_id).await;
    assert!(expected > 0, "the token created listings earlier in this flow");
    let (status, grants) = call(&app, "GET", "/api/seller-api-grants", "seller-1", Value::Null).await;
    assert_eq!(status, StatusCode::OK, "{grants}");
    assert_eq!(
        grants["grants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == grant_id)
            .map(|g| g["createdListingCount"].clone()),
        Some(json!(expected)),
        "{grants}"
    );
    let (status, _) = call(&app, "POST", "/api/seller-api-grants", "seller-2", json!({"action":"unlist-created","id":grant_id})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another seller cannot empty it");
    assert_eq!(created_count(&pool, &grant_id).await, expected);
    let (status, cleared) = call(&app, "POST", "/api/seller-api-grants", "seller-1", json!({"action":"unlist-created","id":grant_id})).await;
    assert_eq!(status, StatusCode::OK, "{cleared}");
    assert_eq!(cleared["unlisted"], json!(expected), "{cleared}");
    // Its own creations are off the shelf.
    for made in [
        uuid::Uuid::parse_str(listed["listingId"].as_str().unwrap()).unwrap(),
        cr_id,
    ] {
        assert_eq!(shelf_state(&pool, made).await, "inactive|0", "{made}");
    }
    // An import, a Scan Desk batch and a copy CardTrader knows are untouched.
    assert_eq!(shelf_state(&pool, imported).await, "active|1");
    assert_eq!(shelf_state(&pool, untouched).await, "active|7");
    assert_eq!(shelf_state(&pool, scanned).await, "active|1");
    assert_eq!(
        shelf_state(&pool, uuid::Uuid::parse_str(own["listingId"].as_str().unwrap()).unwrap()).await,
        "active|1"
    );
    assert_eq!(created_count(&pool, &grant_id).await, 0);
    let (_, again) = call(&app, "POST", "/api/seller-api-grants", "seller-1", json!({"action":"unlist-created","id":grant_id})).await;
    assert_eq!(again["unlisted"], json!(0), "{again}");

    // --- test webhook and revoke --------------------------------------------
    let (status, _) = call(&app, "POST", "/api/seller-api-grants", "seller-1", json!({"action":"test","id":other["grant"]["id"]})).await;
    assert_eq!(status, StatusCode::CONFLICT, "a grant with no webhook URL has nothing to test");
    let (status, _) = call(&app, "POST", "/api/seller-api-grants", "seller-1", json!({"action":"test","id":grant_id})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(&app, "POST", "/api/seller-api-grants", "seller-2", json!({"action":"revoke","id":grant_id})).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another seller cannot revoke it");
    let (status, _) = call(&app, "POST", "/api/seller-api-grants", "seller-1", json!({"action":"revoke","id":grant_id})).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = connector(&app, &token, json!({"action":"connect"})).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "a revoked token stops at once");
    assert_eq!(count(&pool, "select count(*) from public.seller_webhook_deliveries where delivered_at is null").await, 0);
    let (_, left) = call(&app, "GET", "/api/seller-api-grants", "seller-1", Value::Null).await;
    let live_grants: Vec<String> = left["grants"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        live_grants,
        vec![other["grant"]["id"].as_str().unwrap().to_string(), live_sign_in.clone()],
        "revoked tokens leave the list, in creation order: {left}"
    );
    assert_eq!(
        left["grants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["id"] == live_sign_in)
            .map(|g| g["createdListingCount"].clone()),
        Some(json!(1)),
        "the listing the rotated key created still belongs to the sign-in grant: {left}"
    );
}
