//! The version a connected tool writes against (spec 6.1 and 6.2 — step P6): the change number every
//! write reply carries, and the `ifRevision` that makes a write refuse to stand on an old copy.
//!
//! Needs a throwaway Postgres: 6.2's whole point is that the test and the write are one statement, so
//! it is the database that answers.
//!
//! ```text
//! docker run -d --rm --name pokoin-if-revision-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55532:5432 --tmpfs /var/lib/postgresql postgres:19-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55532/postgres \
//!   cargo test -p pokoin-commerce --test seller_if_revision_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` every case is skipped. Each case runs in a database of its own
//! (`flow_revision_<case>`), dropped first when an earlier run left one, so the cases run side by
//! side. The schema is `tests/sql/flow_listings.sql` and migrations 096, 115, 166, 138, 171, 178, 179
//! and 182 — the files themselves, in the order the operator runs them. CardTrader is the fake of
//! `listing_ct_facets_flow.rs` on a loopback port, recording every request it gets, because 6.2's
//! promise is not only that a refused write changes nothing but that it *asks nobody*.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use pokoin_commerce::auth::{AuthError, Claims, TokenVerifier};
use pokoin_commerce::config::CommerceConfig;
use pokoin_commerce::state::DomainState;
use pokoin_external::cardtrader::client::CardTraderClient;
use pokoin_external::cardtrader::integration;
use pokoin_external::crypto::encrypt_secret;
use pokoin_external::firebase::MemoryFirestore;

#[path = "support/seller_schema.rs"]
mod seller_schema;

const SELLER: &str = "seller-1";
const CARD: &str = "220962";
/// The CardTrader product a linked listing stands for (`ct:99`).
const PRODUCT: &str = "99";
const CT_KEY: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const CT_TOKEN: &str = "ct-token-0123456789abcdef";

struct UidToken;

#[async_trait]
impl TokenVerifier for UidToken {
    /// The sign-in token is the uid; a `pkn_` grant is never a sign-in.
    async fn verify(&self, token: &str) -> Result<Claims, AuthError> {
        if token.is_empty() || token.starts_with("pkn_") {
            return Err(AuthError::Invalid("not a sign-in token".into()));
        }
        Ok(Claims {
            uid: token.into(),
            ..Default::default()
        })
    }
}

/// One ask the fake took.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
}

/// A CardTrader of one's own on 127.0.0.1, recording every request and accepting it.
async fn fake_cardtrader() -> (String, Arc<Mutex<Vec<Seen>>>) {
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let app = Router::new().fallback(move |request: Request| {
        let log = log.clone();
        async move {
            let method = request.method().to_string();
            let path = request.uri().path().to_string();
            // The body is read and thrown away: a server that answers before the client finishes
            // writing makes the ask itself unpredictable.
            let _ = axum::body::to_bytes(request.into_body(), 1 << 20).await;
            log.lock().unwrap().push(Seen { method, path });
            // A write the real CardTrader takes; the log of asks is what the cases read.
            (StatusCode::OK, axum::Json(json!({ "id": 99 })))
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("fake CardTrader port");
    let address = listener.local_addr().expect("fake CardTrader address");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("fake CardTrader");
    });
    (format!("http://{address}"), seen)
}

/// A connected seller whose CardTrader stocks the products and takes Pokoin's edits.
fn integration_doc() -> Value {
    json!({
        "uid": SELLER,
        "enabled": true,
        "encryptedToken": encrypt_secret(CT_TOKEN, Some(CT_KEY)),
        "metadata": {},
        "inventorySync": { "direction": "pokoin_to_ct" },
    })
}

// --- the harness -------------------------------------------------------------

struct Env {
    pool: PgPool,
    app: Router,
    grant: String,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Env {
    async fn ask(&self, body: Value) -> (StatusCode, Value) {
        let request = Request::builder()
            .method("POST")
            .uri("/api/cardrails/connector")
            .header("authorization", format!("Bearer {}", self.grant))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.expect("router");
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// The answer of a call expected to succeed.
    async fn ok(&self, body: Value) -> Value {
        let (status, answer) = self.ask(body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn list(&self, key: &str, item: Value) -> (StatusCode, Value) {
        self.ask(
            json!({"action": "list", "channel": "pokoin", "item": item, "idempotencyKey": key}),
        )
        .await
    }

    /// 6.2's `stock`: `base` is the version the tool holds, and `None` is no `ifRevision` at all.
    async fn stock(&self, id: Uuid, target: i64, base: Option<i64>) -> (StatusCode, Value) {
        let mut body =
            json!({"action": "stock", "listingId": id.to_string(), "targetQuantity": target});
        if let Some(base) = base {
            body["ifRevision"] = json!(base);
        }
        self.ask(body).await
    }

    async fn update(&self, id: Uuid, item: Value, base: Option<i64>) -> (StatusCode, Value) {
        let mut body = json!({"action": "update", "channel": "pokoin", "listingId": id.to_string(), "item": item});
        if let Some(base) = base {
            body["ifRevision"] = json!(base);
        }
        self.ask(body).await
    }

    async fn unlist(&self, id: Uuid) -> (StatusCode, Value) {
        self.ask(json!({"action": "unlist", "listingId": id.to_string()}))
            .await
    }

    /// The whole row, as the database holds it — what every reply is compared against.
    async fn row(&self, id: Uuid) -> Value {
        sqlx::query_scalar::<_, Value>(
            "select to_jsonb(l) from public.marketplace_user_listings l where id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .expect("the row")
    }

    /// How many rows stand under this listing id: 0 once it is deleted.
    async fn row_of(&self, id: Uuid) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "select count(*) from public.marketplace_user_listings where id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .expect("the count of the row")
    }

    /// The event log, oldest first. `body` is stored as text, so it is cast on the way out.
    async fn events(&self) -> Vec<Value> {
        sqlx::query_scalar::<_, Value>(
            "select body::jsonb from public.seller_api_events order by id",
        )
        .fetch_all(&self.pool)
        .await
        .expect("the event log")
    }

    /// The queue the seller's pushes are read off, oldest first.
    async fn outbox(&self) -> Vec<Value> {
        sqlx::query_scalar::<_, Value>(
            "select payload::jsonb from public.marketplace_outbox order by id",
        )
        .fetch_all(&self.pool)
        .await
        .expect("the outbox")
    }

    /// How far the row, the event log and the queue have each come — the three a refused write may
    /// not have touched.
    async fn depth(&self, id: Uuid) -> (i64, usize, usize) {
        (
            env_revision(&self.row(id).await),
            self.events().await.len(),
            self.outbox().await.len(),
        )
    }

    /// Every ask the fake took, oldest first: a path a tool was refused must not have added one.
    fn calls(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    /// The change numbers this listing's events name, oldest first — 1.3's key makes one per number.
    async fn written(&self, id: Uuid) -> Vec<i64> {
        let rows = sqlx::query_as::<_, (String, String)>(
            "select event_id, body from public.seller_api_events order by id",
        )
        .fetch_all(&self.pool)
        .await
        .expect("the event log");
        let wanted = format!("listing:{id}:");
        rows.iter()
            .filter(|(key, _)| key.starts_with(&wanted))
            .filter_map(|(_, body)| {
                serde_json::from_str::<Value>(body).expect("the body of an event is json")["data"]
                    .get("revision")?
                    .as_i64()
            })
            .collect()
    }

    /// The change number the newest event of this listing names, `None` when the log names none of it.
    async fn event(&self, id: Uuid) -> Option<i64> {
        self.written(id).await.into_iter().next_back()
    }

    /// The newest event of this listing, whole: what the log says happened to it last.
    async fn newest_event(&self, id: Uuid) -> Value {
        let rows = sqlx::query_as::<_, (String, String)>(
            "select event_id, body from public.seller_api_events order by id",
        )
        .fetch_all(&self.pool)
        .await
        .expect("the event log");
        let wanted = format!("listing:{id}:");
        let body = rows
            .iter()
            .filter(|(key, _)| key.starts_with(&wanted))
            .map(|(_, body)| body)
            .next_back()
            .expect("this listing left an event");
        serde_json::from_str(body).expect("the body of an event is json")
    }

    /// An unlinked listing of this seller, on sale with 2 copies.
    async fn listing(&self) -> Uuid {
        self.shaped("pokoin_user_listing", "").await
    }

    /// A listing that stands for a CardTrader product: a write of its facets edits that product, so
    /// a path a tool is refused must not have asked it. The external id keeps the `ct:<product>` form
    /// the sync reads it in (`listing_sync::facets_to_push`), which is what makes the ask happen.
    async fn linked_listing(&self) -> Uuid {
        self.shaped("cardtrader", &format!("ct:{PRODUCT}")).await
    }

    async fn shaped(&self, source: &str, external: &str) -> Uuid {
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into public.marketplace_user_listings (id, card_id, seller_uid, seller_name, \
               seller_country, marketplace_game, source, source_listing_id, price_pkn, \
               quantity_available, condition, language, card_name, set_name, collector_number) \
             values ($1, $2, $3, 'alice', 'IT', 'pokemon', $4, $5, 400, 2, 'NM', 'EN', 'Espurr', \
               'Twilight Mask', '017/100')",
        )
        .bind(id)
        .bind(CARD)
        .bind(SELLER)
        .bind(source)
        .bind(external)
        .execute(&self.pool)
        .await
        .unwrap_or_else(|error| panic!("a listing: {error}"));
        id
    }
}

async fn apply(pool: &PgPool, sql: &str) {
    sqlx::raw_sql(sql)
        .execute(pool)
        .await
        .unwrap_or_else(|error| panic!("the sql file runs: {error}"));
}

/// The number a row holds, as the database has it.
fn env_revision(row: &Value) -> i64 {
    row["revision"]
        .as_i64()
        .expect("every row carries a change number")
}

/// 6.1: the reply names a whole number in a JSON string, it is the number the row holds after the
/// write, and the newest event of that listing names the same one. Returns the number it checked.
async fn check_revision(env: &Env, answer: &Value, id: Uuid, what: &str) -> i64 {
    let text = answer["revision"]
        .as_str()
        .unwrap_or_else(|| panic!("{what} answers a change number of text: {answer}"));
    let named: i64 = text
        .parse()
        .unwrap_or_else(|error| panic!("{what} names a whole number: {error}"));
    assert_eq!(
        env_revision(&env.row(id).await),
        named,
        "{what} names the number the row holds"
    );
    assert_eq!(
        env.event(id).await,
        Some(named),
        "{what} and its newest event name one number"
    );
    named
}

/// The seller's ship-from country, which a create asks for before it will list anything
/// (`handlers/seller_api.rs`, `seller_profile`): a profile document this harness does not have, so
/// the answer comes off the seller's newest listing, which is what `seller_api_flow.rs` seeds a
/// connector `list` with. Planted before the case's first create, and left alone after it.
async fn ships_from(env: &Env) {
    let seen: i64 = sqlx::query_scalar::<_, i64>(
        "select count(*) from public.marketplace_user_listings where seller_uid = $1 \
           and coalesce(seller_country, '') <> ''",
    )
    .bind(SELLER)
    .fetch_one(&env.pool)
    .await
    .expect("the seller's rows");
    if seen > 0 {
        return;
    }
    sqlx::query(
        "insert into public.marketplace_user_listings (card_id, seller_uid, seller_name, \
           seller_country, price_pkn, quantity_available, location) \
         values ($1, $2, 'alice', 'IT', 400, 1, 'BIN-07')",
    )
    .bind(CARD)
    .bind(SELLER)
    .execute(&env.pool)
    .await
    .unwrap_or_else(|error| panic!("a row that says where the seller ships from: {error}"));
}

/// A listing this seller made through the connector, with 6.1's number proven on the way: its id and
/// the number the create left on the row.
async fn created(env: &Env, key: &str) -> (Uuid, i64) {
    ships_from(env).await;
    let (status, answer) = env
        .list(
            key,
            json!({
                "identity": { "publicId": CARD },
                "pricePkn": 400,
                "quantity": 2,
                "condition": "NM",
                "language": "EN",
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let text = answer["listingId"]
        .as_str()
        .expect("the id of a listing is text");
    let id = Uuid::parse_str(text).expect("a listing id is a uuid");
    let named = check_revision(env, &answer, id, "list").await;
    (id, named)
}

/// The schema of one case: the files the operator runs, in the order they run them, and the catalog
/// row every listing here stands for — a create resolves `CARD` against it, a CSV import resolves a
/// name and a collector number against it.
async fn schema(pool: &PgPool) {
    for sql in [
        include_str!("sql/flow_listings.sql"),
        include_str!("../../../../scripts/sql/096_marketplace_outbox.sql"),
        include_str!("../../../../scripts/sql/115_seller_api_grants.sql"),
        include_str!("../../../../scripts/sql/166_seller_api_key_binding.sql"),
        include_str!("../../../../scripts/sql/138_seller_pricing_groups.sql"),
    ] {
        apply(pool, sql).await;
    }
    for sql in seller_schema::LATER {
        apply(pool, sql).await;
    }
    apply(
        pool,
        "create table public.marketplace_cards (card_id text primary key, name text not null, \
            set_name text not null default '', card_number text not null default '', \
            image_url text not null default '', cdn_image_url text not null default ''); \
         insert into public.marketplace_cards (card_id, name, set_name, card_number) \
           values ('220962', 'Pikachu', 'Base Set', '58/102')",
    )
    .await;
}

/// A throwaway database of this case's name: the seller-api schema, one live grant of `SELLER`, and a
/// router over it with the fake CardTrader behind it.
async fn database(case: &str) -> Option<Env> {
    let url = std::env::var("POKOIN_TEST_DATABASE_URL").ok()?;
    // No workers: the queue is read back by the cases that care about it, and nothing may post.
    std::env::set_var("POKOIN_LISTING_SYNC_WORKER", "0");
    std::env::set_var("POKOIN_SELLER_WEBHOOK_WORKER", "0");
    std::env::set_var("POKOIN_SELLER_BOOK_WORKER", "0");
    std::env::set_var("POKOIN_READ_CACHE", "0");
    std::env::set_var("CARDTRADER_TOKEN_ENCRYPTION_KEY", CT_KEY);

    let name = format!("flow_revision_{case}");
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

    // Six, for the row-lock race of `a_row_deleted_under_the_write_is_not_found`: it is the widest
    // thing here held open at once — the connection with the lock, the write waiting on it, a read of
    // that write's path beside it, and the query that reads the waiters off `pg_stat_activity`. A pool
    // below those four cannot ask who is waiting, and calls the race one that never happened.
    let pool = PgPoolOptions::new()
        .max_connections(6)
        .connect(&format!("{server}/{name}"))
        .await
        .unwrap_or_else(|error| panic!("connecting to {name}: {error}"));
    schema(&pool).await;

    let (base, seen) = fake_cardtrader().await;
    let firestore = MemoryFirestore::new();
    firestore
        .seed(
            integration::COLLECTION,
            &integration::integration_doc_id(SELLER),
            integration_doc(),
        )
        .await;
    let state = DomainState::with_pools(
        CommerceConfig::default(),
        pool.clone(),
        pool.clone(),
        None,
        Arc::new(UidToken),
        None,
    )
    .with_cardtrader_access(Arc::new(firestore), CardTraderClient::with_base(base));
    let app = pokoin_commerce::router(state.clone());
    let (status, created) = grant(&app, json!({"action": "create", "client": "Card Rails"})).await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let grant = created["token"]
        .as_str()
        .expect("a token of text")
        .to_string();
    Some(Env {
        pool,
        app,
        grant,
        seen,
    })
}

/// A seller making their own token: the only way to a grant with the scope the connector takes.
async fn grant(app: &Router, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/api/seller-api-grants")
        .header("authorization", format!("Bearer {SELLER}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.expect("router");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

// --- 6.1: the number every write reply carries ---------------------------------

/// Each of the four writes answers with the number the row holds afterwards, and the event it left
/// behind names that number. A write that changed nothing still names it: a tool that skipped the
/// event on `changed: false` would otherwise sit on a version two below the row it is reading.
#[tokio::test]
async fn every_write_reply_names_the_number_the_row_holds() {
    let Some(env) = database("reply").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let (id, opened) = created(&env, "key-reply").await;
    // The number of each write that changed the row, in the order they ran. Compared with each
    // other and with the log, never with a count: one sequence is shared by every listing of every
    // seller, so a row moves to a **higher** number and not to the next one (1.2, 6.1).
    let mut changed: Vec<i64> = vec![opened];
    // The same key again answers the listing it made the first time, with its number (6.1).
    let (status, replay) = env
        .list(
            "key-reply",
            json!({"identity": { "publicId": CARD }, "pricePkn": 400, "quantity": 2}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{replay}");
    assert_eq!(
        replay["listingId"],
        json!(id.to_string()),
        "a replay names the listing it made"
    );
    check_revision(&env, &replay, id, "list replay").await;
    // A change: 2 copies to 3.
    let (status, answer) = env.stock(id, 3, None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["changed"],
        json!(true),
        "2 copies to 3 changes the row"
    );
    changed.push(check_revision(&env, &answer, id, "stock").await);
    // The same call again changes nothing, and still names the row's number.
    let (status, answer) = env.stock(id, 3, None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["changed"],
        json!(false),
        "3 copies over 3 changes nothing"
    );
    let again = check_revision(&env, &answer, id, "stock again").await;
    assert_eq!(
        again,
        *changed.last().expect("the write before it"),
        "a write that changed nothing names the number the row already held"
    );
    // `update` carries the number twice: on the reply and inside the listing it reads back.
    let (status, answer) = env.update(id, json!({"condition": "MP"}), None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["revision"], answer["listing"]["revision"],
        "the listing an update reads back carries the same number"
    );
    changed.push(check_revision(&env, &answer, id, "update").await);
    let (status, answer) = env.unlist(id).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer["changed"],
        json!(true),
        "an active listing is not off the market yet"
    );
    changed.push(check_revision(&env, &answer, id, "unlist").await);

    for pair in changed.windows(2) {
        assert!(
            pair[1] > pair[0],
            "every write took a higher number than the row held: {changed:?}"
        );
    }
    // The events of this listing are exactly its writes that changed it, each naming the number the
    // reply named. The two calls that changed nothing left no event, so no number of theirs is here.
    assert_eq!(
        env.written(id).await,
        changed,
        "one event per write, each naming the number it wrote"
    );
}

// --- 6.1: a write that touches its row again before it commits ------------------

/// 180's floor, which 181 refuses to run without: a number raised by the link trigger stands above the
/// sequence, and the next ordinary change must not fall back below it.
const REVISION_FLOOR: &str = include_str!("../../../../scripts/sql/180_listing_revision_floor.sql");
/// 181: the product link that moves off a listing raises that listing's number a second time, inside the
/// transaction that moved it — the write that makes a reply name a number other than its own statement's.
const LINK_TRIGGER: &str = include_str!("../../../../scripts/sql/181_cardtrader_link_trigger.sql");

/// The product's link row, naming this listing: the hand-over of a leave has a row to hand over only
/// when the product carries one, and the copy that stays takes it.
async fn linked(env: &Env, listing: Uuid) {
    sqlx::query(
        "insert into public.marketplace_cardtrader_product_links \
           (seller_uid, ct_product_id, listing_id) values ($1, $2, $3) \
         on conflict (seller_uid, ct_product_id) \
           do update set listing_id = excluded.listing_id, updated_at = now()",
    )
    .bind(SELLER)
    .bind(PRODUCT)
    .bind(listing)
    .execute(&env.pool)
    .await
    .expect("the product's link row");
}

/// Who the product's single link row names now.
async fn link_names(env: &Env, listing: Uuid) {
    let owner = sqlx::query_scalar::<_, Uuid>(
        "select listing_id from public.marketplace_cardtrader_product_links \
           where seller_uid = $1 and ct_product_id = $2",
    )
    .bind(SELLER)
    .bind(PRODUCT)
    .fetch_one(&env.pool)
    .await
    .expect("the product's link row");
    assert_eq!(owner, listing, "the product passed to the copy named");
}

/// The copy back on the product, on sale with two copies, and its product's link row its own again: the
/// state the next leave starts from. No connector path brings a copy back once it left, so this is
/// planted by hand. The prefix goes back **before** the link row moves, so 181 reads a product the
/// listing names for itself and raises nothing here — and `created_at` is untouched, so the copy that
/// stays is still the oldest member and still the one the next leave hands the product to.
async fn regrouped(env: &Env, listing: Uuid) {
    sqlx::query(
        "update public.marketplace_user_listings set source_listing_id = $2, \
           quantity_available = 2, status = 'active' where id = $1",
    )
    .bind(listing)
    .bind(format!("ct:{PRODUCT}"))
    .execute(&env.pool)
    .await
    .expect("the copy back on its product");
    linked(env, listing).await;
}

/// What a write that took a copy off its product answers: the number the row stands at as **its own
/// transaction left it** — past the statement that set the body, past `LEAVE_GROUP_SQL` clearing the
/// prefix, past 181 raising the number for the link row that was handed over — with the row and the
/// newest event of the listing naming the same one (6.1). `held` is the number the row stood at before
/// the call: a reply naming its own statement's number sits one below the row, which `check_revision`
/// refuses, and the gap below is the same fact read as a count.
async fn left_the_group(env: &Env, answer: &Value, id: Uuid, held: i64, what: &str) -> i64 {
    let named = check_revision(env, answer, id, what).await;
    assert_eq!(
        env.row(id).await["source_listing_id"].as_str(),
        Some(""),
        "{what} took the copy off its product, so its row was written after the body statement"
    );
    assert!(
        named > held + 1,
        "{what} answers the last number its transaction took, not the first: {named} over {held}"
    );
    named
}

/// 6.2 on the number a reply named: a tool that comes back to the row with it is accepted. The call asks
/// for the quantity the row already holds, so it changes nothing and moves no number — only the version
/// named is under test.
async fn the_number_holds(env: &Env, id: Uuid, named: i64, what: &str) {
    let quantity = env.row(id).await["quantity_available"]
        .as_i64()
        .expect("a quantity of whole copies");
    let (status, answer) = env.stock(id, quantity, Some(named)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "{what} answered the version the row holds: {answer}"
    );
    assert_eq!(
        answer["changed"],
        json!(false),
        "{what} changed nothing: {answer}"
    );
    assert_eq!(
        answer["revision"],
        json!(named.to_string()),
        "and the row stands where that write left it: {answer}"
    );
}

/// Two active copies on one CardTrader product: the four writes a tool makes all take one of them off
/// the product, so every one of them writes the row twice over before it commits. Each reply names the
/// number the row keeps and its newest event names, and each number a reply names is the number the next
/// `ifRevision` stands on.
#[tokio::test]
async fn a_write_that_leaves_its_product_answers_the_number_the_row_keeps() {
    let Some(env) = database("leaving").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    apply(&env.pool, REVISION_FLOOR).await;
    apply(&env.pool, LINK_TRIGGER).await;
    let left = env.shaped("cardtrader", &format!("ct:{PRODUCT}")).await;
    let right = env.shaped("cardtrader", &format!("ct:{PRODUCT}")).await;
    linked(&env, left).await;

    let opened = env_revision(&env.row(left).await);
    let (status, answer) = env
        .update(left, json!({"pricePkn": 500}), Some(opened))
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a tool naming the row's version writes: {answer}"
    );
    let held = left_the_group(&env, &answer, left, opened, "update of the price").await;
    link_names(&env, right).await;
    the_number_holds(&env, left, held, "a reprice").await;

    regrouped(&env, left).await;
    let base = env_revision(&env.row(left).await);
    let (status, answer) = env
        .update(left, json!({"condition": "MP"}), Some(base))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let held = left_the_group(&env, &answer, left, base, "update of a facet").await;
    the_number_holds(&env, left, held, "a facet edit").await;
    assert_eq!(
        env.row(left).await["condition"].as_str(),
        Some("MP"),
        "and the facet the write set is on the row the reply described"
    );

    regrouped(&env, left).await;
    let base = env_revision(&env.row(left).await);
    let (status, answer) = env.stock(left, 0, Some(base)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let held = left_the_group(&env, &answer, left, base, "stock to 0").await;
    the_number_holds(&env, left, held, "a sell-out").await;

    regrouped(&env, left).await;
    let base = env_revision(&env.row(left).await);
    let (status, answer) = env.unlist(left).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let held = left_the_group(&env, &answer, left, base, "unlist").await;
    link_names(&env, right).await;
    // The last number `unlist` named, asked back: 6.2's test of the version runs before the row's state
    // is read, so a refusal that comes back naming the row's *state* is the answer only a number the row
    // holds can get. One below it and this is `revision_conflict`.
    let (status, answer) = env.stock(left, 0, Some(held)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(
        answer["code"],
        json!("listing_removed"),
        "the number held, the listing was gone: {answer}"
    );
}

/// 6.2: a version that does not hold changes nothing, writes no event and no queue row, and is
/// answered with the row as it now stands — with the number the row holds, never the one named.
#[tokio::test]
async fn a_refused_version_names_the_row_and_writes_nothing() {
    let Some(env) = database("refused").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let (id, opened) = created(&env, "key-refused").await;
    let (status, answer) = env.stock(id, 3, Some(opened)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the version the row stands at writes: {answer}"
    );
    let held = check_revision(&env, &answer, id, "stock on the right version").await;
    assert!(
        held > opened,
        "the create and the write leave the row above the number it was made at: {held} over {opened}"
    );
    let before = env.depth(id).await;
    // One behind: the tool holds a copy the row has since grown past.
    let (status, answer) = env.stock(id, 9, Some(held - 1)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["code"], json!("revision_conflict"), "{answer}");
    assert_eq!(
        answer["meta"]["listing"]["revision"],
        json!(held.to_string()),
        "the refusal names the number the row holds, not the one that was asked for: {answer}"
    );
    assert_eq!(
        answer["meta"]["listing"]["listingId"],
        json!(id.to_string()),
        "{answer}"
    );
    assert_eq!(
        answer["meta"]["listing"]["quantity"],
        json!(3),
        "the row stands as it was read"
    );
    assert_eq!(
        env.depth(id).await,
        before,
        "a version one behind wrote nothing anywhere"
    );
    // One ahead: a number the row has never stood at is refused the same way.
    let (status, answer) = env
        .update(id, json!({"condition": "LP"}), Some(held + 1))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["code"], json!("revision_conflict"), "{answer}");
    assert_eq!(
        env.depth(id).await,
        before,
        "a number ahead of the row wrote nothing"
    );
    assert_eq!(
        env.row(id).await["condition"].as_str(),
        Some("NM"),
        "the refused edit never reached the row"
    );
    // `unlist` guards the same row, and `stock` answers a removal the same way.
    let (status, answer) = env.stock(id, 0, Some(held + 5)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(
        env.depth(id).await,
        before,
        "no path writes on a version that does not hold"
    );
}

// --- 6.2: the version a write stands on ---------------------------------------

/// Two tools name the same version at the same moment. The row lock, not the read, decides: one
/// write stands, the other is refused, and the refusal names the number the winner wrote.
#[tokio::test]
async fn two_writers_on_one_version_leave_one_refused() {
    let Some(env) = database("race").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let id = env.listing().await;
    let base = env_revision(&env.row(id).await);
    let before = env.depth(id).await;
    let one = env.stock(id, 5, Some(base));
    let other = env.stock(id, 7, Some(base));
    let ((first, first_body), (second, second_body)) = tokio::join!(one, other);
    let both = [(first, first_body), (second, second_body)];
    let mut by_code: Vec<(u16, &Value)> = both
        .iter()
        .map(|(code, body)| (code.as_u16(), body))
        .collect();
    by_code.sort_by_key(|(code, _)| *code);
    assert_eq!(
        by_code[0].0,
        StatusCode::OK.as_u16(),
        "one of the two stands: {both:?}"
    );
    assert_eq!(
        by_code[1].0,
        StatusCode::CONFLICT.as_u16(),
        "the other is refused: {}",
        by_code[0].1
    );
    let won = by_code[0].1;
    let lost = by_code[1].1;
    let won_at: i64 = won["revision"]
        .as_str()
        .unwrap_or_default()
        .parse()
        .expect("the winner names a whole number as text");
    assert!(
        won_at > base,
        "the winner names the version it wrote, above the one both named: {won}"
    );
    assert_eq!(
        lost["code"],
        json!("revision_conflict"),
        "the loser is refused for its version: {lost}"
    );
    assert_eq!(
        lost["meta"]["listing"]["revision"],
        json!(won_at.to_string()),
        "the refusal names the version that beat it, never the one that was asked for: {lost}"
    );
    let row = env.row(id).await;
    assert_eq!(
        env_revision(&row),
        won_at,
        "one write of the two stands, and the row is at its number"
    );
    let quantity = row["quantity_available"].as_i64().unwrap_or_default();
    assert!(
        [5, 7].contains(&quantity),
        "the winner's copy of the shelf stands: {row}"
    );
    let after = env.depth(id).await;
    assert_eq!(after.1, before.1 + 1, "one write, so one event");
    assert_eq!(after.2, before.2 + 1, "one write, so one queue row");
    assert_eq!(
        env.event(id).await,
        Some(won_at),
        "the event names that version"
    );
}

/// A facet edit on a version that does not hold is refused before the path reaches anything that
/// could ask the seller's other tools: no CardTrader request, no event, no queue row, no change.
#[tokio::test]
async fn a_refused_facet_edit_changes_nothing_and_asks_nobody() {
    let Some(env) = database("asked").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let id = env.linked_listing().await;
    let base = env_revision(&env.row(id).await);
    // The edit this version holds goes out once: the row, the log, the queue and CardTrader.
    let (status, answer) = env.update(id, json!({"language": "IT"}), Some(base)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let written_at = check_revision(&env, &answer, id, "the facet edit that stood").await;
    assert!(
        written_at > base,
        "the row moved up from the version the edit stood on: {written_at}"
    );
    assert_eq!(
        env.calls().len(),
        1,
        "a facet edit reaches the seller's tools once: {:?}",
        env.calls()
    );
    let calls = env.calls();
    assert_eq!(
        (calls[0].method.as_str(), calls[0].path.as_str()),
        ("PUT", format!("/products/{PRODUCT}").as_str()),
        "the ask was the edit of the product the listing stands for"
    );
    let written = env.depth(id).await;
    // The same tool, still holding the version before that edit: refused, and nothing happens at
    // all — this is the path that would otherwise have rewritten the CardTrader product.
    let (status, answer) = env.update(id, json!({"language": "PT"}), Some(base)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["code"], json!("revision_conflict"), "{answer}");
    assert_eq!(
        env.calls().len(),
        1,
        "a refused edit asked the seller's tools nothing: {:?}",
        env.calls()
    );
    assert_eq!(
        env.depth(id).await,
        written,
        "a refused edit left no event and no queue row, and moved no number"
    );
    let row = env.row(id).await;
    assert_eq!(
        row["language"].as_str(),
        Some("IT"),
        "the row kept the edit that stood"
    );
    assert_eq!(
        answer["meta"]["listing"]["language"].as_str(),
        Some("IT"),
        "the refusal reads back the row as it stands: {answer}"
    );
    // `stock` and `unlist` guard the same row the same way.
    for (status, answer) in [
        env.stock(id, 1, Some(base)).await,
        env.update(id, json!({"condition": "LP"}), Some(base)).await,
    ] {
        assert_eq!(status, StatusCode::CONFLICT, "{answer}");
        assert_eq!(answer["code"], json!("revision_conflict"), "{answer}");
    }
    assert_eq!(
        env.calls().len(),
        1,
        "nor did they ask it: {:?}",
        env.calls()
    );
    assert_eq!(env.depth(id).await, written, "and wrote nothing");
}

/// The row lock, **taken before the write is on its way**: a connection of the case's own, a
/// transaction of the case's own, and the row locked `for update`. The order is the whole point — a
/// holder that still has to acquire a connection, `begin` and take the lock while the write runs loses
/// the race, and the write is through before the lock is on. Returns the connection, which the delete
/// of the next step runs on, with its backend id, which is what the waiters are read against. The
/// connector's first read of the listing is a plain read, so this lock does not stop it: the write
/// walks past that read and waits at `select … for update`.
async fn lock_the_row(env: &Env, id: Uuid) -> (sqlx::pool::PoolConnection<sqlx::Postgres>, i32) {
    let mut holder = env.pool.acquire().await.expect("a second connection");
    let pid: i32 = sqlx::query_scalar("select pg_backend_pid()")
        .fetch_one(&mut *holder)
        .await
        .expect("the id of the second connection");
    sqlx::raw_sql("begin")
        .execute(&mut *holder)
        .await
        .expect("a transaction");
    let held: Option<i64> = sqlx::query_scalar(
        "select revision from public.marketplace_user_listings where id = $1 for update",
    )
    .bind(id)
    .fetch_optional(&mut *holder)
    .await
    .expect("the row lock, held");
    assert!(
        held.is_some(),
        "the planted listing is there for the lock to fall on: {id}"
    );
    (holder, pid)
}

/// On the connection [`lock_the_row`] holds the row lock on: waits until somebody is blocked by it,
/// deletes the row and commits. The write therefore reaches `select … for update`, waits there, and on
/// the far side of the wait finds nothing, which is the moment 6.2 answers `404` rather than a version
/// conflict. Returns whether a waiting transaction was ever seen: a race that never raced says so
/// instead of passing.
async fn delete_under_the_lock(
    env: &Env,
    mut holder: sqlx::pool::PoolConnection<sqlx::Postgres>,
    pid: i32,
    id: Uuid,
) -> bool {
    // Someone waits on this holder. A backend blocked on a *row* waits on the holder's transaction
    // id, whose `pg_locks` row names no relation, so the lock table cannot answer this; the waiters
    // themselves can, through `pg_blocking_pids`. The ask needs a connection the holder and the write
    // it stops are not sitting on — see the size of the pool.
    let mut waited = false;
    for _ in 0..200 {
        let blocked: bool = sqlx::query_scalar(
            "select exists (select 1 from pg_stat_activity a \
               where a.datname = current_database() \
                 and $1 = any(pg_blocking_pids(a.pid)))",
        )
        .bind(pid)
        .fetch_one(&env.pool)
        .await
        .unwrap_or(false);
        if blocked {
            waited = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    if !waited {
        sqlx::raw_sql("rollback")
            .execute(&mut *holder)
            .await
            .expect("nothing waited, so nothing is changed");
        return false;
    }
    sqlx::query("delete from public.marketplace_user_listings where id = $1")
        .bind(id)
        .execute(&mut *holder)
        .await
        .expect("the listing goes while the write waits");
    sqlx::raw_sql("commit")
        .execute(&mut *holder)
        .await
        .expect("and the delete stands");
    // `holder` goes back to the pool here, its transaction and its lock long since committed.
    true
}

/// What a write that found no row left behind: **nothing of its own**. The listing's log holds exactly
/// one change past the seed's, and that one is its removal — a deleted listing takes a number of its own
/// (179), standing above the number the row last held. The queue is a different matter: a delete through
/// SQL writes the event log and the deliveries and never a row of `marketplace_outbox`, which only the
/// app's own paths fill, so nothing is owed for a listing removed that way either.
async fn check_only_the_removal_is_left(
    env: &Env,
    id: Uuid,
    seeded: &[i64],
    queued: usize,
    answer: &Value,
) {
    let left = env.written(id).await;
    assert_eq!(
        left.len(),
        seeded.len() + 1,
        "one event more than the seed, and none from the refused write: {left:?}"
    );
    let death = env.newest_event(id).await;
    assert_eq!(
        death["data"]["deleted"],
        json!(true),
        "the change this listing ends on is its own removal: {death}"
    );
    assert_eq!(
        death["cause"],
        json!("listing.destroy"),
        "and it is the row going, not a field of it: {death}"
    );
    let buried = death["data"]["revision"]
        .as_i64()
        .expect("the removal names a change number");
    assert!(
        buried > left[0],
        "the removal stands above the number the row was at: {death}"
    );
    assert_eq!(
        env.outbox().await.len(),
        queued,
        "nothing was queued for a listing that no longer exists: {answer}"
    );
}

/// A listing deleted between the connector's read and its write is **not found**, and not a version
/// the tool must rebase on: a `409` would answer with a listing the tool is told to read again, and
/// there is no row left to read. Named or not named, the path is the same. The log agrees: past the
/// seed's own change the listing leaves exactly one more, and it is the removal — a deleted listing
/// takes a number of its own — while the queue is untouched, because a delete through SQL never
/// writes it.
#[tokio::test]
async fn a_row_deleted_under_the_write_is_not_found() {
    let Some(env) = database("gone_under_write").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let events = env.events().await.len();
    let queued = env.outbox().await.len();
    for named in [true, false] {
        let id = env.listing().await;
        // Counted from here and for this listing alone: the second turn of the loop has the first
        // turn's changes in the log already, and they are not its business.
        let seeded = env.written(id).await;
        assert_eq!(
            seeded.len(),
            1,
            "the planted listing left one event: {seeded:?}"
        );
        let queued_now = env.outbox().await.len();
        let base = if named {
            Some(env_revision(&env.row(id).await))
        } else {
            None
        };
        // The lock first, and awaited on its own: `tokio::join!` of both from a standstill has the
        // write reach `select … for update` while the holder is still acquiring its connection.
        let (holder, pid) = lock_the_row(&env, id).await;
        let ((status, answer), waited) = tokio::join!(
            env.stock(id, 5, base),
            delete_under_the_lock(&env, holder, pid, id)
        );
        assert!(
            waited,
            "a write with a version named {base:?} that waits on the row lock: {answer}"
        );
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "the row was gone before the write reached it (version named: {named}): {answer}"
        );
        assert_ne!(
            answer["code"],
            json!("revision_conflict"),
            "a listing that is not there is never a version conflict: {answer}"
        );
        assert!(
            answer.get("meta").is_none() || answer["meta"]["listing"].is_null(),
            "and it carries no listing to rebase on: {answer}"
        );
        assert_eq!(
            env.row_of(id).await,
            0,
            "the delete stands, whatever the refused write did"
        );
        // A deleted listing takes a change number of its own, so the log does grow past the seed: by
        // exactly one event, and that one is the delete.
        check_only_the_removal_is_left(&env, id, &seeded, queued_now, &answer).await;
    }
    // The whole test, both turns: two births, two removals, and no trace of the two refused writes.
    assert_eq!(
        env.events().await.len(),
        events + 4,
        "four changes, none of them a write that found no row"
    );
    assert_eq!(env.outbox().await.len(), queued, "and no queue row at all");
}

/// 6.2's field is a whole number of 1 or more, sent as a JSON number or as its text. Everything
/// else is a 400 that writes nothing: a shape read as no test at all would let a stale tool
/// overwrite a copy it never held.
#[tokio::test]
async fn the_named_version_is_a_whole_number_of_one_or_more() {
    let Some(env) = database("shape").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let id = env.listing().await;
    let held = env_revision(&env.row(id).await);
    let (status, answer) = env.stock(id, 5, Some(held)).await;
    assert_eq!(status, StatusCode::OK, "a number names a version: {answer}");
    // The number the row stands at now, sent as its text: read off the row rather than counted,
    // since a write takes a higher number and not the next one (6.1).
    let moved = env_revision(&env.row(id).await);
    assert!(moved > held, "the write moved the row up: {moved}");
    let (status, answer) = env
        .ask(json!({
            "action": "stock",
            "listingId": id.to_string(),
            "targetQuantity": 7,
            "ifRevision": moved.to_string(),
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "and so does its text: {answer}");
    let stood = env.depth(id).await;
    for shape in [
        json!(0),
        json!(-1),
        json!("0"),
        json!("-4"),
        json!(1.5),
        json!("2.5"),
        json!(true),
        json!({ "revision": held }),
        json!([held]),
        json!(""),
        json!("two"),
    ] {
        let (status, answer) = env
            .ask(json!({
                "action": "stock",
                "listingId": id.to_string(),
                "targetQuantity": 1,
                "ifRevision": shape,
            }))
            .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{shape} is no version: {answer}"
        );
        assert!(
            answer["code"].is_null(),
            "a 400 for a bad shape names no code: {answer}"
        );
    }
    assert_eq!(
        env.depth(id).await,
        stood,
        "a bad shape never reached the row"
    );
}

/// A `null` is the field not being there, and a refusal answers with the listing in the shape a
/// `listings` read answers in, so a tool can point the copy it already keeps at the answer it gets.
#[tokio::test]
async fn a_refusal_answers_the_listing_in_its_read_shape() {
    let Some(env) = database("readshape").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let id = env.listing().await;
    let held = env_revision(&env.row(id).await);
    // A change of copies, with `ifRevision` sent as a null: the field not being there, so the write
    // runs as it always did and moves the row (2 copies is what the seed holds).
    let (status, answer) = env
        .ask(json!({
            "action": "stock",
            "listingId": id.to_string(),
            "targetQuantity": 5,
            "ifRevision": Value::Null,
        }))
        .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a null is the field not being there: {answer}"
    );
    assert_eq!(
        env_revision(&env.row(id).await),
        env.event(id).await.unwrap_or_default(),
        "and the write went through as it always did, leaving its number in the log"
    );
    let moved = env_revision(&env.row(id).await);
    assert!(
        moved > held,
        "the row stands above the version this copy holds: {moved}"
    );
    // The row has since moved past the version this copy of it stands on.
    let (status, answer) = env.stock(id, 9, Some(held)).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "the row moved past {held}: {answer}"
    );
    let read = env
        .ok(json!({"action": "listings", "ids": [id.to_string()]}))
        .await;
    let listed = &read["listings"][0];
    for key in [
        "listingId",
        "status",
        "quantity",
        "revision",
        "condition",
        "language",
        "game",
    ] {
        assert_eq!(
            answer["meta"]["listing"][key], listed[key],
            "the refusal is in the read shape at `{key}`: {answer} against {listed}"
        );
    }
}

/// 6.2 with the field left out is the write that always was: no version is tested, so a row another
/// tool moved still takes the change, and the answer is the old one with `revision` added.
#[tokio::test]
async fn a_write_without_a_version_writes_as_it_always_did() {
    let Some(env) = database("absent").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let id = env.listing().await;
    let made = env_revision(&env.row(id).await);
    let (status, answer) = env.stock(id, 5, None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let one = check_revision(&env, &answer, id, "the first write").await;
    let (status, answer) = env.stock(id, 6, None).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "the version the row stands at is never asked for: {answer}"
    );
    let two = check_revision(&env, &answer, id, "stock without a version").await;
    let row = env.row(id).await;
    assert_eq!(
        row["quantity_available"].as_i64(),
        Some(6),
        "the last write stands"
    );
    // The three changes of this row, in order, each above the last: compared rather than counted,
    // because one sequence is shared by every listing of every seller (6.1).
    assert!(
        one > made && two > one,
        "the row only moves up: {made}, {one}, {two}"
    );
    assert_eq!(
        env.written(id).await,
        vec![made, one, two],
        "the log names each of them once"
    );
    let mut keys: Vec<&str> = answer
        .as_object()
        .expect("an answer is an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "changed",
            "confirmed",
            "listingId",
            "quantity",
            "revision",
            "status"
        ],
        "the answer of `stock` is the one it always was, with `revision` added: {answer}"
    );
}

/// One CSV apply, as the seller's own shelf desk posts it.
async fn imported(env: &Env, csv: &str) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/api/marketplace-listings-csv")
        .header("authorization", format!("Bearer {SELLER}"))
        .header("content-type", "application/json")
        .body(Body::from(
            json!({ "csv": csv, "dryRun": false, "priceMode": "as_pkn" }).to_string(),
        ))
        .unwrap();
    let response = env.app.clone().oneshot(request).await.expect("router");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// How many listings this seller's shelf holds.
async fn shelf(env: &Env) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "select count(*) from public.marketplace_user_listings where seller_uid = $1",
    )
    .bind(SELLER)
    .fetch_one(&env.pool)
    .await
    .expect("the shelf")
}

/// The CSV import writes a listing and its queue row in one transaction, as every other writer of a
/// listing does: a queue that cannot take the row leaves no listing behind, so an import never
/// shelves a card that no connected channel was ever told about.
#[tokio::test]
async fn an_import_that_cannot_queue_leaves_no_listing() {
    let Some(env) = database("import").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let line = |number: i64| {
        format!(
            "cardmarketId,quantity,name,set,cn,condition,language,price,location\n\
                 {number},1,Pikachu,Base Set,58/102,NM,English,100,Crate {number}\n"
        )
    };
    // The plain run: the row it writes and the change it queues arrive in one commit.
    let (status, answer) = imported(&env, &line(1)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["counts"]["created"], json!(1), "{answer}");
    assert_eq!(shelf(&env).await, 1, "the import listed the card");
    assert_eq!(
        env.outbox().await.len(),
        1,
        "and queued the change of the row it wrote"
    );
    let listed = Uuid::parse_str(answer["created"][0]["id"].as_str().unwrap_or_default())
        .expect("a created id is a uuid");
    assert_eq!(
        env.event(listed).await,
        Some(env_revision(&env.row(listed).await)),
        "the import is a change, and its event names the number the row stands at"
    );
    // The queue refuses the row: the import reports the line as failed and stores nothing.
    apply(
        &env.pool,
        "create function public.pokoin_test_refuse_queue() returns trigger language plpgsql as $$ \
            begin raise exception 'the queue is closed'; end $$; \
         create trigger pokoin_test_refuse_queue before insert on public.marketplace_outbox \
            for each row execute function public.pokoin_test_refuse_queue()",
    )
    .await;
    let (status, answer) = imported(&env, &line(2)).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a refused line is reported, not thrown: {answer}"
    );
    assert_eq!(answer["counts"]["created"], json!(0), "{answer}");
    assert_eq!(answer["counts"]["failed"], json!(1), "{answer}");
    assert_eq!(shelf(&env).await, 1, "and left no listing behind");
    assert_eq!(env.events().await.len(), 1, "nor an event of its own");
    assert_eq!(env.outbox().await.len(), 1, "nor a queue row of its own");
    // The queue opens again and the same line is listed, once, with its change behind it.
    apply(
        &env.pool,
        "drop trigger pokoin_test_refuse_queue on public.marketplace_outbox",
    )
    .await;
    let (status, answer) = imported(&env, &line(2)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["counts"]["created"], json!(1), "{answer}");
    assert_eq!(shelf(&env).await, 2, "the retry lists it");
    assert_eq!(env.outbox().await.len(), 2, "and queues both changes");
}

/// What the answer says about a line the store refused: the store's own reason, naming the key that
/// refused it, with no wording of Pokoin's in front of it, and the line numbered as the file numbers it —
/// the seller is the one who has to find the row in their file. A cardtrader line is keyed on its product,
/// and 089 lets a seller hold one row per product, so a second line for a product the shelf already holds
/// is refused by that key and its reason names it.
fn the_store_said_so(answer: &Value) {
    let reason = answer["failed"][0]["error"].as_str().unwrap_or_default();
    assert!(
        reason.contains("duplicate key value violates unique constraint"),
        "the line carries the store's reason: {reason}"
    );
    assert!(
        reason.contains("marketplace_user_listings_ct_product_uidx"),
        "and names the key that refused it: {reason}"
    );
    assert!(
        !reason.contains("Commerce store failed."),
        "not the collapsed error of a store this file cannot read: {reason}"
    );
    assert_eq!(
        answer["failed"][0]["line"],
        json!(2),
        "the line is the one the file holds, its header being line 1: {answer}"
    );
}

/// The same text where a seller reads it back: the downloadable file that carries the refused line.
fn the_downloadable_file_said_so(answer: &Value) {
    let failed_csv = answer["failedCsv"].as_str().unwrap_or_default();
    assert!(
        failed_csv.contains("importError"),
        "the downloadable file names the column: {failed_csv}"
    );
    assert!(
        failed_csv.contains("marketplace_user_listings_ct_product_uidx"),
        "and repeats the reason there: {failed_csv}"
    );
    assert!(
        failed_csv.contains("Crate-1"),
        "beside the line it refused: {failed_csv}"
    );
}

#[tokio::test]
async fn a_refused_line_of_a_file_keeps_what_the_store_said() {
    let Some(env) = database("refused_line").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    // 089's key, which the trimmed schema of these cases does not carry: one `ct:` product per seller.
    apply(
        &env.pool,
        "create unique index marketplace_user_listings_ct_product_uidx \
           on public.marketplace_user_listings (seller_uid, source_listing_id) \
           where source_listing_id like 'ct:%' and source_listing_id <> ''",
    )
    .await;
    let line = "blueprint_id,quantity,price_cents,name,expansion,number,condition,language,foil,location\n\
                 100,1,250,Pikachu,Base Set,58/102,NM,English,standard,Crate-1\n";
    let (status, answer) = imported(&env, line).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["counts"]["created"], json!(1), "{answer}");
    let listed = Uuid::parse_str(answer["created"][0]["id"].as_str().unwrap_or_default())
        .expect("a created id is a uuid");
    let product = env.row(listed).await["source_listing_id"]
        .as_str()
        .expect("a cardtrader line keys its row on the product")
        .to_string();
    assert!(
        product.starts_with("ct:"),
        "the composite of the line: {product}"
    );
    // The row the line collides with, standing where the import's own check never looks: a file re-run
    // against a shelf the replica has not caught up with, or a product listed under another source.
    sqlx::query("update public.marketplace_user_listings set source = 'cardtrader' where id = $1")
        .bind(listed)
        .execute(&env.pool)
        .await
        .expect("the row under another source");
    let before = (
        shelf(&env).await,
        env.events().await.len(),
        env.outbox().await.len(),
    );

    let (status, answer) = imported(&env, line).await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a refused line is reported, not thrown: {answer}"
    );
    assert_eq!(answer["counts"]["created"], json!(0), "{answer}");
    assert_eq!(
        answer["counts"]["skipped"],
        json!(0),
        "the pre-check never saw the row it collides with: {answer}"
    );
    assert_eq!(answer["counts"]["failed"], json!(1), "{answer}");
    the_store_said_so(&answer);
    the_downloadable_file_said_so(&answer);
    assert_eq!(
        (
            shelf(&env).await,
            env.events().await.len(),
            env.outbox().await.len()
        ),
        before,
        "the refused line wrote no row, no event and no queue entry"
    );
}
