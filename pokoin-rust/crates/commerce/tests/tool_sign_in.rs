//! Connecting a command line tool to an account: `POST /api/tool-sign-in/{start,poll,look,answer,end}`, the token a
//! collected code hands out, and the rules that token lives by. `docs/TOOL_SIGN_IN.md`.
//!
//! The exchange runs on the in-memory store, so those cases need nothing but the router. What only Postgres can
//! prove — one token per code, the ten places, a token that ran out, the day of writes, and that a phone's code is no
//! code here — is one case against a real database, skipped without `POKOIN_TEST_DATABASE_URL`. It recreates the
//! tables it asks for, so point it at a throwaway one:
//!
//! ```text
//! docker run -d --rm --name pokoin-tool-sign-in-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55499:5432 --tmpfs /var/lib/postgresql/data postgres:17-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55499/postgres \
//!   cargo test -p pokoin-commerce --test tool_sign_in
//! ```

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use axum::Router;
use chrono::DateTime;
use http_body_util::BodyExt;
use serde_json::{json, Map, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::ServiceExt;

use pokoin_accounts::domain::cardrails::code_hash;
use pokoin_accounts::domain::device_sign_in::{
    new_device_sign_in, DevicePoll, DeviceSignInStore, PostgresDeviceSignInStore,
};
use pokoin_commerce::auth::{AuthError, Claims, TokenVerifier};
use pokoin_commerce::config::CommerceConfig;
use pokoin_commerce::handlers::seller_api::{
    ACTIONS, TOOL_NONE_ACTIONS, TOOL_READ_ACTIONS, TOOL_SELL_ACTIONS,
};
use pokoin_commerce::ports::SystemClock;
use pokoin_commerce::router;
use pokoin_commerce::seller_api as api;
use pokoin_commerce::state::DomainState;
use pokoin_commerce::tool_sign_in::{
    new_tool_sign_in, MemoryToolSignInStore, PostgresToolSignInStore, ToolPoll, ToolSignInStore,
};

#[path = "support/seller_schema.rs"]
mod seller_schema;

const LISTINGS_SQL: &str = include_str!("sql/flow_listings.sql");
const OUTBOX_SQL: &str = include_str!("../../../../scripts/sql/096_marketplace_outbox.sql");
const GRANTS_SQL: &str = include_str!("../../../../scripts/sql/115_seller_api_grants.sql");
const KEY_BINDING_SQL: &str =
    include_str!("../../../../scripts/sql/166_seller_api_key_binding.sql");
const TOOL_SQL: &str = include_str!("../../../../scripts/sql/199_tool_sign_ins.sql");
const PHONE_SQL: &str = include_str!("../../../../scripts/sql/195_device_sign_ins.sql");

const TERMINAL: &str = "pokoin-cli 1.4";
const COUNTRY: &str = "PT";

/// The bearer a route test signs with: the token is the uid, and a `pkn_` grant is never a sign-in.
struct UidToken;

#[async_trait]
impl TokenVerifier for UidToken {
    async fn verify(&self, token: &str) -> Result<Claims, AuthError> {
        if token.is_empty() || token.starts_with(api::TOKEN_PREFIX) {
            return Err(AuthError::Invalid("not a sign-in token".into()));
        }
        Ok(Claims {
            uid: token.into(),
            ..Default::default()
        })
    }
}

fn quiet() {
    // Nothing here starts a worker: the outbox, the pushes and the book belong to the tests that own them.
    for name in [
        "POKOIN_LISTING_SYNC_WORKER",
        "POKOIN_SELLER_WEBHOOK_WORKER",
        "POKOIN_SELLER_BOOK_WORKER",
        "POKOIN_READ_CACHE",
    ] {
        std::env::set_var(name, "0");
    }
}

/// What `start` handed the terminal: the two halves of a code, and the number the person is asked for.
struct Asked {
    code: String,
    secret: String,
    number: i64,
}

impl Asked {
    fn of(body: &Value) -> Self {
        Self {
            code: body["code"].as_str().unwrap_or_default().to_string(),
            secret: body["secret"].as_str().unwrap_or_default().to_string(),
            number: body["number"].as_i64().unwrap_or_default(),
        }
    }

    fn poll_body(&self) -> Value {
        json!({ "code": self.code, "secret": self.secret })
    }
}

/// An ask for a Linux terminal that may sell for a month, which is what the cases below start from.
fn ask() -> Value {
    json!({ "client": "pokoin-cli", "label": "Linux", "access": "sell", "days": 30 })
}

/// The same ask with other words on top of it.
fn asked_with(changes: Value) -> Value {
    let mut body = ask().as_object().cloned().unwrap_or_default();
    body.extend(changes.as_object().cloned().unwrap_or_default());
    Value::Object(body)
}

/// What the person's page sends: the code, the number they were shown, and whatever else they chose to say.
fn yes(asked: &Asked, said: Value) -> Value {
    let mut body = Map::new();
    body.insert("code".into(), json!(asked.code));
    body.insert("number".into(), json!(asked.number));
    body.extend(said.as_object().cloned().unwrap_or_default());
    Value::Object(body)
}

/// One of the numbers the person was shown that is not the right one.
fn nonsense(shown: &Value, right: i64) -> i64 {
    shown["numbers"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(Value::as_i64)
        .find(|number| *number != right)
        .unwrap_or(right + 1)
}

/// How long a token was said to live, in days. The in-memory clock starts at the epoch and a case moves it by
/// minutes, so the stamp an answer carries is its own length, and the length can be read out of the stamp rather than
/// measured against a wall clock.
fn days_until(stamp: &Value) -> i64 {
    DateTime::parse_from_rfc3339(stamp.as_str().unwrap_or_default())
        .map(|at| at.timestamp() / 86_400)
        .unwrap_or_default()
}

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    body: Value,
) -> (StatusCode, Value, HeaderMap) {
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::USER_AGENT, TERMINAL)
        .header("cf-ipcountry", COUNTRY);
    if let Some(bearer) = bearer {
        request = request.header(header::AUTHORIZATION, format!("Bearer {bearer}"));
    }
    let body = if method == "GET" {
        Body::empty()
    } else {
        Body::from(body.to_string())
    };
    let response = app
        .clone()
        .oneshot(request.body(body).unwrap())
        .await
        .expect("router");
    let (status, headers) = (response.status(), response.headers().clone());
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        headers,
    )
}

/// A step of this exchange. The two rules its answers carry — nothing may be cached, and nothing may be read
/// cross-origin — are asked of every step of every case, here once. A request that never gets as far as a step,
/// because it names no signed-in person, is the auth layer's to answer and is checked where it happens.
async fn tool(app: &Router, step: &str, bearer: Option<&str>, body: Value) -> (StatusCode, Value) {
    let (status, answer, headers) = call(
        app,
        "POST",
        &format!("/api/tool-sign-in/{step}"),
        bearer,
        body,
    )
    .await;
    assert_eq!(
        headers[header::CACHE_CONTROL],
        "no-store",
        "{step} {status}"
    );
    assert!(
        !headers.contains_key("access-control-allow-origin"),
        "{step} {status}"
    );
    (status, answer)
}

/// The exchange on the in-memory store. Each case names its own account, because the two person routes are counted
/// per account in a table the whole test binary shares.
struct Desk {
    app: Router,
    store: Arc<MemoryToolSignInStore>,
}

impl Desk {
    fn new() -> Self {
        quiet();
        let store = Arc::new(MemoryToolSignInStore::default());
        let state = DomainState::lazy(
            CommerceConfig::default(),
            "postgres://nobody@127.0.0.1:1/nobody",
            Arc::new(UidToken),
            Arc::new(SystemClock),
        )
        .with_tool_sign_in_store(store.clone());
        Self {
            app: router(state),
            store,
        }
    }

    async fn asked(&self, body: Value) -> Asked {
        let (status, answer) = tool(&self.app, "start", None, body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        Asked::of(&answer)
    }

    async fn poll(&self, asked: &Asked) -> Value {
        let (status, answer) = tool(&self.app, "poll", None, asked.poll_body()).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }

    async fn look(&self, uid: &str, code: &str) -> (StatusCode, Value) {
        tool(&self.app, "look", Some(uid), json!({ "code": code })).await
    }

    /// The person's page, sending `said` beside the number they were shown.
    async fn say(&self, uid: &str, asked: &Asked, said: Value) -> (StatusCode, Value) {
        tool(&self.app, "answer", Some(uid), yes(asked, said)).await
    }

    /// Asked, shown, answered with the number that was handed out: everything up to the token.
    async fn approve(&self, uid: &str, body: Value) -> Asked {
        let asked = self.asked(body).await;
        self.look(uid, &asked.code).await;
        assert_eq!(
            self.say(uid, &asked, Value::Null).await,
            (StatusCode::OK, json!({ "state": "approved" }))
        );
        asked
    }

    async fn end(&self, token: &str) -> StatusCode {
        tool(&self.app, "end", Some(token), Value::Null).await.0
    }
}

#[tokio::test]
async fn a_terminal_is_connected_for_one_token_and_never_for_two() {
    let desk = Desk::new();
    let (status, started) = tool(&desk.app, "start", None, ask()).await;
    let asked = Asked::of(&started);
    assert_eq!(
        (
            status,
            started["expiresInMs"].as_i64(),
            started["pollMs"].as_i64(),
            asked.code.len(),
            asked.secret.len(),
        ),
        (StatusCode::OK, Some(300_000), Some(2_000), 22, 43),
        "{started}"
    );
    assert_eq!(
        started["verifyUrl"],
        json!(format!("https://pokoin.com/app/connect#{}", asked.code))
    );
    assert_eq!(asked.number, desk.store.number(&asked.code));
    assert_eq!(desk.poll(&asked).await["state"], "pending");

    let (status, shown) = desk.look("seller-one", &asked.code).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(
        (
            &shown["client"],
            &shown["label"],
            &shown["country"],
            &shown["sameCountry"],
            &shown["access"],
            &shown["days"],
        ),
        (
            &json!("pokoin-cli"),
            &json!("Linux"),
            &json!("PT"),
            &json!(true),
            &json!("sell"),
            &json!(30)
        ),
        "{shown}"
    );
    assert!(
        shown.get("number").is_none(),
        "the page is never told which one is right"
    );
    assert_eq!(desk.poll(&asked).await["state"], "seen");

    assert_eq!(
        desk.say("seller-one", &asked, Value::Null).await,
        (StatusCode::OK, json!({ "state": "approved" }))
    );

    let got = desk.poll(&asked).await;
    assert_eq!(got["state"], "approved", "{got}");
    let token = got["token"].as_str().unwrap_or_default().to_string();
    assert!(token.starts_with(api::TOKEN_PREFIX), "{got}");
    assert_eq!(
        (
            &got["access"],
            &got["account"]["name"],
            &json!(days_until(&got["expiresAt"]))
        ),
        (&json!("sell"), &json!("Pokoin seller"), &json!(30)),
        "{got}"
    );
    assert_eq!(desk.store.live_tokens("seller-one"), 1);

    // The token is in that one answer and in no answer again.
    assert_eq!(desk.poll(&asked).await, json!({ "state": "expired" }));
    assert_eq!(
        desk.look("seller-one", &asked.code).await.0,
        StatusCode::GONE
    );

    assert_eq!(desk.end(&token).await, StatusCode::OK);
    assert!(desk.store.revoked(&token));
    assert_eq!(desk.store.live_tokens("seller-one"), 0);
    // A machine that is being wiped asks twice, and is not told it was late.
    assert_eq!(desk.end(&token).await, StatusCode::OK);
}

#[tokio::test]
async fn two_polls_at_once_get_one_token() {
    let desk = Desk::new();
    let asked = desk.approve("seller-race", ask()).await;
    let both = tokio::join!(desk.poll(&asked), desk.poll(&asked));
    let collected = [both.0, both.1]
        .iter()
        .filter(|answer| answer.get("token").is_some())
        .count();
    assert_eq!(collected, 1, "one code, one token");
    assert_eq!(desk.store.live_tokens("seller-race"), 1);
}

#[tokio::test]
async fn the_wrong_number_is_the_end_of_the_ask() {
    let desk = Desk::new();
    let asked = desk.asked(ask()).await;
    let (_, shown) = desk.look("seller-wrong", &asked.code).await;
    assert_eq!(
        desk.say(
            "seller-wrong",
            &asked,
            json!({ "number": nonsense(&shown, asked.number) })
        )
        .await,
        (StatusCode::OK, json!({ "state": "refused" }))
    );
    assert_eq!(desk.poll(&asked).await, json!({ "state": "refused" }));
    // The right number a moment later is too late: one answer ends the question.
    assert_eq!(
        desk.say("seller-wrong", &asked, Value::Null).await.0,
        StatusCode::GONE
    );
    assert_eq!(desk.store.live_tokens("seller-wrong"), 0);
}

#[tokio::test]
async fn nothing_but_the_right_number_approves() {
    // A number of the wrong type, a number missing, and a word these routes do not have: none of them is a yes, and
    // none of them is a hole either.
    for said in [
        json!({ "number": "47" }),
        json!({ "number": 4.7 }),
        json!({ "number": null }),
        json!({ "refuse": true }),
    ] {
        let desk = Desk::new();
        let asked = desk.asked(ask()).await;
        desk.look("seller-nonsense", &asked.code).await;
        assert_eq!(
            desk.say("seller-nonsense", &asked, said.clone()).await,
            (StatusCode::OK, json!({ "state": "refused" })),
            "{said}"
        );
        assert_eq!(
            desk.poll(&asked).await,
            json!({ "state": "refused" }),
            "{said}"
        );
    }
}

#[tokio::test]
async fn the_person_lowers_what_was_asked_and_cannot_raise_it() {
    for (asked_for, said, access, days) in [
        // Reading is what a sell ask is cut down to, and a shorter length is what a long one is cut to.
        (
            asked_with(json!({ "days": 180 })),
            json!({ "access": "read", "days": 30 }),
            "read",
            30,
        ),
        // `sell` beside a sell ask names no change, and a length that is not one of the three names none either:
        // neither is a raise, so neither is taken.
        (ask(), json!({ "access": "sell", "days": 180 }), "sell", 30),
        (
            asked_with(json!({ "days": 90 })),
            json!({ "days": 60 }),
            "sell",
            90,
        ),
        // What cannot be raised cannot be cut past what was asked for either.
        (
            asked_with(json!({ "access": "read" })),
            json!({ "days": 30 }),
            "read",
            30,
        ),
    ] {
        let desk = Desk::new();
        let asked = desk.asked(asked_for.clone()).await;
        desk.look("seller-lower", &asked.code).await;
        let (status, answer) = desk.say("seller-lower", &asked, said.clone()).await;
        assert_eq!(status, StatusCode::OK, "{asked_for} {said}: {answer}");
        assert_eq!(answer["state"], json!("approved"), "{asked_for} {said}");
        let got = desk.poll(&asked).await;
        assert_eq!(
            (&got["access"], &json!(days_until(&got["expiresAt"]))),
            (&json!(access), &json!(days)),
            "{asked_for} {said}: {got}"
        );
    }
}

#[tokio::test]
async fn a_second_account_neither_sees_nor_answers_it() {
    let desk = Desk::new();
    let asked = desk.asked(ask()).await;
    desk.look("seller-owner", &asked.code).await;
    assert_eq!(
        desk.look("seller-other", &asked.code).await,
        (StatusCode::GONE, json!({ "error": "expired" }))
    );
    for said in [json!({ "access": "read" }), json!({ "refuse": true })] {
        assert_eq!(
            desk.say("seller-other", &asked, said.clone()).await.0,
            StatusCode::GONE,
            "not theirs to answer: {said}"
        );
    }
    // None of it moved the ask of the account it belonged to.
    assert_eq!(desk.poll(&asked).await["state"], "seen");
    assert_eq!(
        desk.say("seller-owner", &asked, Value::Null).await,
        (StatusCode::OK, json!({ "state": "approved" }))
    );
}

#[tokio::test]
async fn four_faces_of_a_code_are_one_answer() {
    // Somebody else's, one nobody asked for, one that is nonsense and one that ran out: the person's two routes
    // answer 410 `expired` to all four, in one and the same words.
    let desk = Desk::new();
    let asked = desk.asked(ask()).await;
    desk.look("seller-faces", &asked.code).await;
    let aged = desk.asked(ask()).await;
    desk.store.advance(301);
    for (what, code, who) in [
        ("somebody else's", asked.code.clone(), "seller-other"),
        ("unknown", "z".repeat(22), "seller-faces"),
        ("nonsense", "not a code at all".to_string(), "seller-faces"),
        ("run out", aged.code.clone(), "seller-faces"),
    ] {
        assert_eq!(
            desk.look(who, &code).await,
            (StatusCode::GONE, json!({ "error": "expired" })),
            "{what}"
        );
        let brought = Asked {
            code,
            secret: String::new(),
            number: 7,
        };
        assert_eq!(
            desk.say(who, &brought, Value::Null).await,
            (StatusCode::GONE, json!({ "error": "expired" })),
            "{what}"
        );
    }

    // And the terminal is told the same thing, in its own one word, whatever it brings.
    for (what, code, secret) in [
        ("empty", String::new(), "x".repeat(43)),
        ("short", "abc".to_string(), "x".repeat(43)),
        ("a number", json!(7).to_string(), "x".repeat(43)),
        ("too long", "z".repeat(120), "x".repeat(43)),
        ("unknown", "z".repeat(22), "x".repeat(43)),
        ("crossed", asked.code.clone(), "x".repeat(43)),
    ] {
        let brought = Asked {
            code,
            secret,
            number: 0,
        };
        assert_eq!(
            desk.poll(&brought).await,
            json!({ "state": "expired" }),
            "{what}"
        );
    }
    assert_eq!(
        desk.store.live_tokens("seller-faces"),
        0,
        "and nothing was handed out"
    );
}

#[tokio::test]
async fn an_answer_needs_a_look_first_and_a_sign_in_always() {
    let desk = Desk::new();
    let asked = desk.asked(ask()).await;
    assert_eq!(
        desk.say("seller-early", &asked, Value::Null).await.0,
        StatusCode::GONE,
        "a look comes first"
    );
    for step in ["look", "answer"] {
        // A missing sign-in is refused before these routes are asked anything, so that one answer is the auth
        // layer's own. What no answer of these routes may do is open the exchange to another origin.
        let (status, answer, headers) = call(
            &desk.app,
            "POST",
            &format!("/api/tool-sign-in/{step}"),
            None,
            json!({ "code": asked.code, "number": asked.number }),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{step} {answer}");
        assert!(
            !headers.contains_key("access-control-allow-origin"),
            "{step} {answer}"
        );
    }
    assert_eq!(
        desk.poll(&asked).await["state"],
        "pending",
        "and none of it was kept"
    );
}

#[tokio::test]
async fn only_a_tool_pokoin_answers_for_and_the_person_sees_four_names() {
    let desk = Desk::new();
    for client in ["cardrails", "tcgplayer-sync-box", "everything", ""] {
        let (status, answer) = tool(
            &desk.app,
            "start",
            None,
            json!({ "client": client, "label": "Linux" }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{client}: {answer}");
        assert_eq!(answer["code"], json!("unknown_client"), "{client}");
    }
    // What the person is shown is one of four names, and never a word the terminal chose.
    for (label, shown) in [
        ("macOS", "macOS"),
        ("windows", "Windows"),
        ("Windows 11 Home", "Computer"),
        ("", "Computer"),
        ("<b>Linux</b>", "Computer"),
    ] {
        let asked = desk
            .asked(json!({ "client": "pokoin-cli", "label": label }))
            .await;
        assert_eq!(
            desk.look("seller-names", &asked.code).await.1["label"],
            json!(shown),
            "{label}"
        );
    }
    // An ask that names neither a right nor a length is the smallest one there is.
    let asked = desk.asked(json!({ "client": "pokoin-cli" })).await;
    let shown = desk.look("seller-names", &asked.code).await.1;
    assert_eq!(
        (&shown["access"], &shown["days"]),
        (&json!("read"), &json!(90)),
        "{shown}"
    );
}

#[tokio::test]
async fn a_collected_code_and_an_unknown_token_carry_no_answer() {
    let desk = Desk::new();
    let asked = desk.approve("seller-secret", ask()).await;
    let other = desk.asked(ask()).await;
    // The secret is what only the terminal has: the code of one ask with the secret of another collects nothing, and
    // leaves the ask it landed on waiting.
    let crossed = Asked {
        code: other.code.clone(),
        secret: asked.secret.clone(),
        number: 0,
    };
    assert_eq!(desk.poll(&crossed).await, json!({ "state": "expired" }));
    assert_eq!(desk.poll(&other).await["state"], "pending");
    let token = desk.poll(&asked).await["token"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // Ending a token Pokoin never handed out is refused, and ends nothing: only the holder of a `pkn_` token is
    // asked for here, and nobody else's sign-in is enough.
    assert_eq!(desk.end("not-a-real-token").await, StatusCode::UNAUTHORIZED);
    assert_eq!(
        tool(&desk.app, "end", None, Value::Null).await.0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(desk.store.live_tokens("seller-secret"), 1, "still there");
    assert_eq!(desk.end(&token).await, StatusCode::OK);
    assert_eq!(desk.store.live_tokens("seller-secret"), 0);
}

/// `tool_sign_ins` on a real database, answering the routes as the API process does. One case runs the whole of it:
/// these rules are about counts of one account's rows, and a case that counts has to be the only one writing then.
struct Shelf {
    pool: PgPool,
    app: Router,
    state: DomainState,
}

impl Shelf {
    async fn new() -> Option<Self> {
        let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
            eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
            return None;
        };
        quiet();
        // A tool grant is kept with no secret at all; a grant made by hand is sealed, so both need the key.
        std::env::set_var("CARDTRADER_TOKEN_ENCRYPTION_KEY", "11".repeat(32));
        let pool = PgPoolOptions::new()
            .max_connections(8)
            .acquire_timeout(Duration::from_secs(5))
            .connect(&url)
            .await
            .expect("test database");
        // The seller API's own tables, in the order they are applied, then the two of this exchange. Every one of
        // them is `if not exists`, so an earlier case's schema is kept rather than dropped.
        let later = seller_schema::columns_of_182();
        for sql in [
            LISTINGS_SQL,
            OUTBOX_SQL,
            GRANTS_SQL,
            KEY_BINDING_SQL,
            seller_schema::LISTING_REVISION_SQL,
            &later,
            TOOL_SQL,
        ] {
            sqlx::raw_sql(sql).execute(&pool).await.expect("schema");
        }
        let state = DomainState::with_pools(
            CommerceConfig::default(),
            pool.clone(),
            pool.clone(),
            None,
            Arc::new(UidToken),
            None,
        );
        // No store is given, so these routes ask Postgres.
        Some(Self {
            pool,
            app: router(state.clone()),
            state,
        })
    }

    async fn step(&self, step: &str, bearer: Option<&str>, body: Value) -> (StatusCode, Value) {
        tool(&self.app, step, bearer, body).await
    }

    async fn look(&self, uid: &str, code: &str) -> (StatusCode, Value) {
        self.step("look", Some(uid), json!({ "code": code })).await
    }

    async fn approve(&self, uid: &str, body: Value) -> Asked {
        let asked = self.asked(body).await;
        self.look(uid, &asked.code).await;
        assert_eq!(
            self.step("answer", Some(uid), yes(&asked, Value::Null))
                .await,
            (StatusCode::OK, json!({ "state": "approved" }))
        );
        asked
    }

    async fn asked(&self, body: Value) -> Asked {
        let (status, answer) = self.step("start", None, body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        Asked::of(&answer)
    }

    async fn poll(&self, asked: &Asked) -> (StatusCode, Value) {
        self.step("poll", None, asked.poll_body()).await
    }

    async fn call(&self, token: &str, body: Value) -> (StatusCode, Value) {
        let (status, answer, _) = self.calling(token, body).await;
        (status, answer)
    }

    async fn calling(&self, token: &str, body: Value) -> (StatusCode, Value, HeaderMap) {
        call(&self.app, "POST", "/api/seller-api/v1", Some(token), body).await
    }

    async fn end(&self, token: &str) -> StatusCode {
        self.step("end", Some(token), Value::Null).await.0
    }

    async fn count(&self, sql: &str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(&self.pool)
            .await
            .expect("count")
    }

    async fn run(&self, sql: &str) {
        sqlx::raw_sql(sql).execute(&self.pool).await.expect("sql");
    }

    /// A token made the way a collected code makes one, for a case that wants their count rather than a code.
    async fn tool_grant(&self, uid: &str, access: &str, days: i64) -> Option<String> {
        let mut tx = self.pool.begin().await.unwrap();
        let issued = api::issue_tool_grant(&mut tx, uid, "Linux", access, days)
            .await
            .unwrap();
        match issued {
            Some((token, _)) => {
                tx.commit().await.unwrap();
                Some(token)
            }
            None => {
                tx.rollback().await.unwrap();
                None
            }
        }
    }

    /// How many writes the day counted for this token.
    async fn writes(&self, token: &str) -> i64 {
        sqlx::query_scalar::<_, i32>(
            "select writes from public.seller_api_grants where token_hash = $1",
        )
        .bind(api::token_hash(token))
        .fetch_one(&self.pool)
        .await
        .unwrap_or_default() as i64
    }

    /// The count of a token's day, and the day it was counted in.
    async fn set_writes(&self, token: &str, writes: i64, day: &str) {
        sqlx::query(&format!(
            "update public.seller_api_grants set writes = $2, writes_on = {day} \
             where token_hash = $1"
        ))
        .bind(api::token_hash(token))
        .bind(writes as i32)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// The exchange up to the token, then what `connect` answers for it.
    async fn connected(&self, uid: &str, body: Value) -> (String, Value) {
        let asked = self.approve(uid, body).await;
        let (status, got) = self.poll(&asked).await;
        assert_eq!(
            (status, got["state"].clone()),
            (StatusCode::OK, json!("approved")),
            "{got}"
        );
        let token = got["token"].as_str().unwrap_or_default().to_string();
        let (status, answer) = self.call(&token, json!({ "action": "connect" })).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        (token, answer)
    }
}

/// One code, one token, and no word of it kept in the clear.
async fn one_token_per_collected_code(shelf: &Shelf) {
    let uid = "tool-collected";
    let asked = shelf.approve(uid, ask()).await;
    let (status, got) = shelf.poll(&asked).await;
    assert_eq!(
        (status, got["state"].clone()),
        (StatusCode::OK, json!("approved")),
        "{got}"
    );
    assert_eq!(got["access"], json!("sell"), "{got}");
    assert!(got["expiresAt"].is_string(), "{got}");
    assert_eq!(got["account"]["name"], json!("Pokoin seller"), "{got}");
    let token = got["token"].as_str().unwrap_or_default().to_string();

    // The row of the grant keeps a hash, and the row of the ask keeps two hashes and the account: never the code,
    // never the secret, never the token.
    let kept = sqlx::query_scalar::<_, String>(
        "select token_hash from public.seller_api_grants where seller_uid = $1",
    )
    .bind(uid)
    .fetch_one(&shelf.pool)
    .await
    .unwrap();
    assert_eq!(kept, api::token_hash(&token), "the grant holds its hash");
    assert!(!kept.contains(&token), "and never the token");
    assert_eq!(
        shelf
            .count(&format!(
                "select count(*) from public.seller_api_grants where seller_uid = '{uid}' \
                 and scope = 'tool:sell' and shared_secret = 'null'::jsonb and webhook_url = '' \
                 and expires_at > now() and writes = 0"
            ))
            .await,
        1,
        "no sealed secret, no webhook, and a day it stops on"
    );
    assert_eq!(
        shelf
            .count(&format!(
                "select count(*) from public.tool_sign_ins where firebase_uid = '{uid}' \
                 and state = 'used' and client = 'pokoin-cli' and label = 'Linux' \
                 and access = 'sell' and days = 30 and country = 'PT' \
                 and code_hash = '{}' and secret_hash = '{}' and number = {}",
                code_hash(&asked.code),
                code_hash(&asked.secret),
                asked.number
            ))
            .await,
        1,
        "the row is followed by its hashes, and spent by the poll"
    );
    assert_eq!(
        shelf
            .count("select count(*) from public.tool_sign_ins where state = 'pending' and firebase_uid is not null")
            .await,
        0
    );

    let (status, answer) = shelf.call(&token, json!({ "action": "connect" })).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["scope"], json!("tool:sell"), "{answer}");
    assert_eq!(answer["access"], json!("sell"), "{answer}");
    assert!(answer["expiresAt"].is_string(), "{answer}");
    assert!(
        answer.get("sharedSecret").is_none() && answer.get("webhookUrl").is_none(),
        "a tool registers nothing and signs nothing: {answer}"
    );

    // The code cannot be asked again, and the token can be ended twice.
    assert_eq!(
        shelf.poll(&asked).await.1,
        json!({ "state": "expired" }),
        "one token per code"
    );
    assert_eq!(shelf.end(&token).await, StatusCode::OK);
    assert_eq!(shelf.end(&token).await, StatusCode::OK, "wiped twice");
    let (status, answer) = shelf.call(&token, json!({ "action": "connect" })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
    assert_eq!(answer["code"], json!("seller_api/invalid-token"));
    assert_eq!(
        shelf
            .count(&format!(
                "select count(*) from public.seller_api_grants where seller_uid = '{uid}' \
                 and revoked_at is null"
            ))
            .await,
        0
    );
}

/// Eight polls at one approved code: Postgres hands the token once, because the statement that reads the row is the
/// one that spends it.
async fn concurrent_polls_hand_out_one_token(shelf: &Shelf) {
    let uid = "tool-concurrent";
    let asked = shelf.approve(uid, ask()).await;
    let mut polls = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let (pool, code, secret) = (
            shelf.pool.clone(),
            code_hash(&asked.code),
            code_hash(&asked.secret),
        );
        polls.spawn(async move {
            PostgresToolSignInStore::new(pool)
                .poll(&code, &secret)
                .await
                .unwrap()
        });
    }
    let collected = polls
        .join_all()
        .await
        .iter()
        .filter(|told| matches!(told, ToolPoll::Approved { .. }))
        .count();
    assert_eq!(collected, 1, "eight polls at one code, one token");
    assert_eq!(
        shelf
            .count(&format!(
                "select count(*) from public.seller_api_grants where seller_uid = '{uid}'"
            ))
            .await,
        1
    );
}

/// The two flows share the drawing of a code and none of its keeping: a phone's code is no code on these routes, and
/// a tool's code is no code on the phone's store.
async fn a_phone_code_is_no_tool_code(shelf: &Shelf) {
    // The phone's own migration, twice, because it is one a rerun has to survive.
    shelf
        .run("drop table if exists public.device_sign_ins")
        .await;
    for _ in 0..2 {
        sqlx::raw_sql(PHONE_SQL)
            .execute(&shelf.pool)
            .await
            .expect("the phone's table");
    }
    let uid = "tool-cross";
    let phone = new_device_sign_in(TERMINAL, COUNTRY);
    let device = PostgresDeviceSignInStore::new(pokoin_accounts::sql::MarketplaceDb::from_pool(
        shelf.pool.clone(),
    ));
    device.start(phone.row.clone()).await.unwrap();

    assert_eq!(
        shelf.look(uid, &phone.code).await,
        (StatusCode::GONE, json!({ "error": "expired" }))
    );
    assert_eq!(
        shelf
            .step(
                "answer",
                Some(uid),
                json!({ "code": phone.code, "number": phone.row.number })
            )
            .await,
        (StatusCode::GONE, json!({ "error": "expired" }))
    );
    assert_eq!(
        shelf
            .step(
                "poll",
                None,
                json!({ "code": phone.code, "secret": phone.secret })
            )
            .await,
        (StatusCode::OK, json!({ "state": "expired" }))
    );
    assert_eq!(
        shelf
            .count("select count(*) from public.device_sign_ins where state = 'pending' and firebase_uid is null")
            .await,
        1,
        "and none of it touched the phone's row"
    );

    let tool = new_tool_sign_in("Linux", "sell", 30, TERMINAL, COUNTRY);
    PostgresToolSignInStore::new(shelf.pool.clone())
        .start(tool.row.clone())
        .await
        .unwrap();
    assert_eq!(
        device.look(&code_hash(&tool.code), uid).await.unwrap(),
        None,
        "a tool's code is not a phone's to show"
    );
    assert_eq!(
        device
            .poll(&code_hash(&tool.code), &code_hash(&tool.secret))
            .await
            .unwrap(),
        DevicePoll::Expired,
        "and not one to collect"
    );
    assert_eq!(
        shelf
            .count(&format!(
                "select count(*) from public.device_sign_ins where firebase_uid = '{uid}'"
            ))
            .await,
        0,
        "and it signed nobody in"
    );
    assert_eq!(
        shelf
            .count(&format!(
                "select count(*) from public.seller_api_grants where seller_uid = '{uid}'"
            ))
            .await,
        0,
        "and handed out nothing"
    );
}

/// Every action of the connector, against both tool tokens: what a token may ask for is what its list says, and a
/// refusal is one code.
async fn every_action_answers_for_its_scope(shelf: &Shelf) {
    let (read, read_of) = shelf
        .connected("tool-read-scope", asked_with(json!({ "access": "read" })))
        .await;
    let (sell, _) = shelf.connected("tool-sell-scope", ask()).await;
    assert_eq!(read_of["scope"], json!(api::SCOPE_TOOL_READ), "{read_of}");

    for action in ACTIONS {
        // The three lists are the whole rule, and one action belongs to exactly one of them.
        let named = [
            TOOL_READ_ACTIONS.contains(&action),
            TOOL_SELL_ACTIONS.contains(&action),
            TOOL_NONE_ACTIONS.contains(&action),
        ]
        .iter()
        .filter(|named| **named)
        .count();
        assert_eq!(named, 1, "{action} is named once");
        // An action of the read list is answered by both tokens, one of the sell list only by the token that may
        // sell, and one of the third list by neither.
        for (token, may_sell) in [(&read, false), (&sell, true)] {
            let (status, answer) = shelf.call(token, json!({ "action": action })).await;
            let refused = TOOL_NONE_ACTIONS.contains(&action)
                || (!may_sell && TOOL_SELL_ACTIONS.contains(&action));
            if refused {
                assert_eq!(
                    (status, action),
                    (StatusCode::FORBIDDEN, action),
                    "a token that may not: {answer}"
                );
                assert_eq!(answer["code"], json!("seller_api/wrong-scope"), "{action}");
            } else {
                assert_ne!(
                    status,
                    StatusCode::FORBIDDEN,
                    "{action} of a token that may do it: {answer}"
                );
            }
        }
    }
    // An action this Pokoin does not have is answered as one that is not for tools, so nothing is learned by asking,
    // and the same is true of the day one is added.
    for token in [&read, &sell] {
        let (status, answer) = shelf.call(token, json!({ "action": "everything" })).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
        assert_eq!(answer["code"], json!("seller_api/wrong-scope"));
    }

    // The Card Rails connector is no door for these tokens: it asks for its own grant.
    let (status, answer, _) = call(
        &shelf.app,
        "POST",
        "/api/cardrails/connector",
        Some(&sell),
        json!({ "action": "connect" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(answer["code"], json!("seller_api/wrong-scope"));
}

/// A token whose day has passed answers exactly as a revoked one, and holds no place of the ten.
async fn a_run_out_token_is_a_revoked_token(shelf: &Shelf) {
    let uid = "tool-expired";
    let (token, _) = shelf.connected(uid, ask()).await;
    shelf
        .run(&format!(
            "update public.seller_api_grants set expires_at = now() - interval '1 second' \
             where seller_uid = '{uid}'"
        ))
        .await;
    let (status, answer) = shelf.call(&token, json!({ "action": "connect" })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{answer}");
    assert_eq!(answer["code"], json!("seller_api/invalid-token"));
    assert_eq!(
        shelf
            .count(&format!(
                "select count(*) from public.seller_api_grants where seller_uid = '{uid}' \
                 and revoked_at is null"
            ))
            .await,
        1,
        "refused for running out, and never revoked"
    );

    // It holds no place either: ten more fill the account beside it and an eleventh is refused, and
    // three of them running out makes room again.
    for _ in 0..api::MAX_GRANTS {
        assert!(
            shelf.tool_grant(uid, "read", 90).await.is_some(),
            "a place of the ten, the run-out token taking none"
        );
    }
    assert_eq!(
        shelf.tool_grant(uid, "read", 90).await,
        None,
        "ten live tokens and no more"
    );
    assert_eq!(
        shelf
            .count(&format!(
                "select count(*) from public.seller_api_grants where seller_uid = '{uid}' \
                 and revoked_at is null and expires_at > now()"
            ))
            .await,
        api::MAX_GRANTS,
        "and the refused one wrote no row"
    );
    shelf
        .run(&format!(
            "update public.seller_api_grants set expires_at = now() - interval '1 hour' \
             where seller_uid = '{uid}' and id in (select id from public.seller_api_grants \
             where seller_uid = '{uid}' order by created_at limit 3)"
        ))
        .await;
    assert!(
        shelf.tool_grant(uid, "read", 90).await.is_some(),
        "a token that ran out holds no place"
    );

    // A day that has not come is no reason to stop working.
    let (later, _) = shelf.connected("tool-later", ask()).await;
    assert_eq!(
        shelf.call(&later, json!({ "action": "connect" })).await.0,
        StatusCode::OK
    );

    // And the tokens that were made before any of this are as they were: no end, and their own two answers.
    let by_hand = api::issue_grant(
        &shelf.state,
        "tool-by-hand",
        "card-rails",
        "Hand made",
        false,
    )
    .await
    .unwrap();
    let (status, answer) = shelf
        .call(&by_hand.token, json!({ "action": "connect" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(answer["sharedSecret"].is_string(), "unchanged: {answer}");
    assert_eq!(answer["webhookUrl"], json!(""), "unchanged: {answer}");
    assert_eq!(answer.get("access"), None, "and no tool words beside them");
    assert_eq!(
        shelf
            .count("select count(*) from public.seller_api_grants where seller_uid = 'tool-by-hand' and expires_at is null")
            .await,
        1,
        "a grant made by hand has no end"
    );
}

/// The day of writes: taken by one statement before the write it counts, and never for a read.
async fn the_day_of_writes_is_counted_once(shelf: &Shelf) {
    let uid = "tool-writes";
    let (token, _) = shelf.connected(uid, ask()).await;
    for _ in 0..3 {
        assert_eq!(
            shelf.call(&token, json!({ "action": "connect" })).await.0,
            StatusCode::OK
        );
    }
    assert_eq!(shelf.writes(&token).await, 0, "a read is not one of them");

    let (status, answer) = shelf
        .call(
            &token,
            json!({ "action": "unlist", "listingId": "no-such-listing" }),
        )
        .await;
    assert_ne!(
        status,
        StatusCode::TOO_MANY_REQUESTS,
        "the first write of a day: {answer}"
    );
    assert_eq!(shelf.writes(&token).await, 1);
    assert_eq!(
        shelf
            .count(&format!(
                "select count(*) from public.seller_api_grants where seller_uid = '{uid}' \
                 and writes_on = (now() at time zone 'utc')::date"
            ))
            .await,
        1,
        "and the day it counted is today"
    );

    // Over it: refused before the write, with the time left until the count starts again, and nothing taken.
    shelf
        .set_writes(
            &token,
            api::TOOL_WRITES_PER_DAY,
            "(now() at time zone 'utc')::date",
        )
        .await;
    let (status, answer, headers) = shelf
        .calling(
            &token,
            json!({ "action": "unlist", "listingId": "no-such-listing" }),
        )
        .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
    assert_eq!(answer["code"], json!("seller_api/daily-limit"));
    let wait: i64 = headers["retry-after"]
        .to_str()
        .unwrap_or_default()
        .parse()
        .expect("a number of seconds");
    assert!((1..=86_400).contains(&wait), "retry-after says {wait}");
    assert_eq!(
        shelf.writes(&token).await,
        api::TOOL_WRITES_PER_DAY,
        "a refused write takes nothing"
    );
    // A read of the same token is answered all the same, and yesterday's count is no count today.
    assert_eq!(
        shelf.call(&token, json!({ "action": "info" })).await.0,
        StatusCode::OK
    );
    shelf
        .set_writes(
            &token,
            api::TOOL_WRITES_PER_DAY,
            "(now() at time zone 'utc')::date - 1",
        )
        .await;
    let (status, answer) = shelf
        .call(
            &token,
            json!({ "action": "unlist", "listingId": "no-such-listing" }),
        )
        .await;
    assert_ne!(status, StatusCode::TOO_MANY_REQUESTS, "{answer}");
    assert_eq!(shelf.writes(&token).await, 1, "and the day starts again");

    // Three places left of a day and ten callers at once: one statement, three of them.
    let crowd = "tool-crowd";
    let (token, _) = shelf.connected(crowd, ask()).await;
    shelf
        .set_writes(
            &token,
            api::TOOL_WRITES_PER_DAY - 3,
            "(now() at time zone 'utc')::date",
        )
        .await;
    let id: String =
        sqlx::query_scalar("select id::text from public.seller_api_grants where seller_uid = $1")
            .bind(crowd)
            .fetch_one(&shelf.pool)
            .await
            .unwrap();
    let id = uuid::Uuid::parse_str(&id).unwrap();
    let mut jobs = tokio::task::JoinSet::new();
    for _ in 0..10 {
        let state = shelf.state.clone();
        jobs.spawn(async move { api::take_write(&state, id).await.is_ok() });
    }
    assert_eq!(
        jobs.join_all().await.iter().filter(|taken| **taken).count(),
        3,
        "and never a fourth"
    );
    assert_eq!(shelf.writes(&token).await, api::TOOL_WRITES_PER_DAY);

    // A count the store cannot take is a limit that holds: the write is refused until it can be taken again, and a
    // read of the same token is answered all the same. The column is dropped and 199 run again, so the statement
    // itself is what fails here and not the write.
    let blocked = "tool-count-blocked";
    let (token, _) = shelf.connected(blocked, ask()).await;
    shelf
        .run("alter table public.seller_api_grants drop column writes_on")
        .await;
    let (status, answer, headers) = shelf
        .calling(
            &token,
            json!({ "action": "unlist", "listingId": "no-such-listing" }),
        )
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{answer}");
    assert_eq!(answer["code"], json!("seller_api/try-again"));
    let wait: i64 = headers["retry-after"]
        .to_str()
        .unwrap_or_default()
        .parse()
        .expect("a number of seconds");
    assert_eq!(wait, api::WRITE_COUNT_RETRY, "a moment, not a day");
    assert_eq!(
        shelf.call(&token, json!({ "action": "info" })).await.0,
        StatusCode::OK,
        "reading was never counted"
    );
    shelf.run(TOOL_SQL).await;
    let (status, answer) = shelf
        .call(
            &token,
            json!({ "action": "unlist", "listingId": "no-such-listing" }),
        )
        .await;
    assert_ne!(
        status,
        StatusCode::SERVICE_UNAVAILABLE,
        "and once the count can be taken the write goes on: {answer}"
    );
    assert_eq!(shelf.writes(&token).await, 1, "counted once");
}

/// The page a person revokes from says what a token is for and when it stops, and a grant made by hand is no tool's.
async fn the_grant_page_names_a_tool(shelf: &Shelf) {
    let uid = "tool-page";
    shelf.connected(uid, ask()).await;
    let by_hand = api::issue_grant(&shelf.state, uid, "pokoin-cli", "By hand", false)
        .await
        .unwrap();
    let (status, page, _) = call(
        &shelf.app,
        "GET",
        "/api/seller-api-grants",
        Some(uid),
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    let grants = page["grants"].as_array().cloned().unwrap_or_default();
    assert_eq!(grants.len(), 2, "{page}");
    let tool = grants
        .iter()
        .find(|grant| grant["access"] != Value::Null)
        .expect("the row of the token a code handed out");
    assert_eq!(
        (
            &tool["client"],
            &tool["label"],
            &tool["access"],
            &tool["scope"]
        ),
        (
            &json!("pokoin-cli"),
            &json!("Linux"),
            &json!("sell"),
            &json!("tool:sell")
        ),
        "{tool}"
    );
    assert!(tool["expiresAt"].is_string(), "{tool}");
    let hand = grants
        .iter()
        .find(|grant| grant["label"] == json!("By hand"))
        .expect("the row of the token made by hand");
    assert_eq!(
        (
            &hand["scope"],
            &hand["access"],
            &hand["expiresAt"],
            &hand["tokenPrefix"]
        ),
        (
            &json!(api::SCOPE_STOCK),
            &Value::Null,
            &Value::Null,
            &json!(api::TOKEN_PREFIX)
        ),
        "no tool scope is a caller's to ask for: {hand}"
    );
    assert_eq!(by_hand.scope, api::SCOPE_STOCK);
}

#[tokio::test]
async fn the_database_keeps_the_same_rules() {
    let Some(shelf) = Shelf::new().await else {
        return;
    };
    one_token_per_collected_code(&shelf).await;
    concurrent_polls_hand_out_one_token(&shelf).await;
    a_phone_code_is_no_tool_code(&shelf).await;
    every_action_answers_for_its_scope(&shelf).await;
    a_run_out_token_is_a_revoked_token(&shelf).await;
    the_day_of_writes_is_counted_once(&shelf).await;
    the_grant_page_names_a_tool(&shelf).await;
}
