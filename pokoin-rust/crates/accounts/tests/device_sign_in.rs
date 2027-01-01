//! Sign in with a phone: `POST /api/device-sign-in/{start,poll,look,answer}`.
//!
//! The last test runs the SQL store against a real PostgreSQL 19 and is skipped without `POKOIN_TEST_DATABASE_URL`. It
//! creates and drops its own table there, so point it at a throwaway database.

mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, HeaderMap, Request, StatusCode};
use common::*;
use http_body_util::BodyExt;
use pokoin_accounts::domain::device_sign_in::MemoryDeviceSignInStore;
use pokoin_accounts::{router, DomainState};
use serde_json::{json, Value};
use tower::ServiceExt;

const CHROME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/145.0.0.0 Safari/537.36";

struct Desk {
    app: axum::Router,
    store: Arc<MemoryDeviceSignInStore>,
}

struct Shown {
    code: String,
    secret: String,
    number: i64,
}

fn desk() -> Desk {
    let transport = ScriptedTransport::new();
    transport.on_json(
        "https://test.local/oauth",
        200,
        json!({ "access_token": "test-access-token", "expires_in": 3600 }),
    );
    transport.on("https://test.local/jwks", |_| jwks_response());
    let store = Arc::new(MemoryDeviceSignInStore::default());
    let state = DomainState::with_transport(test_config(), transport.as_transport())
        .with_device_sign_in_store(Some(store.clone()));
    Desk {
        app: router(state),
        store,
    }
}

fn bearer(uid: &str) -> String {
    sign_id_token(id_token_claims(
        uid,
        "ash@pokoin.com",
        chrono::Utc::now().timestamp(),
    ))
}

impl Desk {
    async fn call(
        &self,
        step: &str,
        who: Option<&str>,
        country: &str,
        body: Value,
    ) -> (StatusCode, Value, HeaderMap) {
        let mut request = Request::builder()
            .method("POST")
            .uri(format!("/api/device-sign-in/{step}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::USER_AGENT, CHROME)
            .header("cf-ipcountry", country);
        if let Some(uid) = who {
            request = request.header(header::AUTHORIZATION, format!("Bearer {}", bearer(uid)));
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let (status, headers) = (response.status(), response.headers().clone());
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(headers[header::CACHE_CONTROL], "no-store", "{step}");
        assert!(
            !headers.contains_key("access-control-allow-origin"),
            "{step}"
        );
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            headers,
        )
    }

    async fn start(&self) -> Shown {
        let (status, body, _) = self.call("start", None, "DK", json!({})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            (body["expiresInMs"].as_i64(), body["pollMs"].as_i64()),
            (Some(90000), Some(2000))
        );
        let text = |key: &str| body[key].as_str().unwrap().to_string();
        let shown = Shown {
            code: text("code"),
            secret: text("secret"),
            number: body["number"].as_i64().unwrap(),
        };
        assert_eq!((shown.code.len(), shown.secret.len()), (22, 43));
        assert_eq!(shown.number, self.store.number(&shown.code));
        shown
    }

    async fn poll(&self, shown: &Shown) -> Value {
        let (status, body, _) = self
            .call(
                "poll",
                None,
                "DK",
                json!({ "code": shown.code, "secret": shown.secret }),
            )
            .await;
        assert_eq!(status, StatusCode::OK);
        body
    }

    async fn look(&self, uid: &str, shown: &Shown) -> (StatusCode, Value) {
        let (status, body, _) = self
            .call("look", Some(uid), "DK", json!({ "code": shown.code }))
            .await;
        (status, body)
    }

    async fn answer(&self, uid: &str, shown: &Shown, body: Value) -> (StatusCode, Value) {
        let mut sent = json!({ "code": shown.code });
        sent.as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        let (status, body, _) = self.call("answer", Some(uid), "DK", sent).await;
        (status, body)
    }
}

fn wrong(look: &Value, right: i64) -> i64 {
    look["numbers"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_i64)
        .find(|n| *n != right)
        .unwrap()
}

/// The uid inside a Firebase custom token.
fn token_uid(token: &str) -> String {
    use base64::Engine;
    let part = token.split('.').nth(1).unwrap();
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(part)
        .unwrap();
    serde_json::from_slice::<Value>(&bytes).unwrap()["uid"]
        .as_str()
        .unwrap()
        .to_string()
}

#[tokio::test]
async fn a_phone_signs_the_computer_in_once() {
    let desk = desk();
    let shown = desk.start().await;
    assert_eq!(desk.poll(&shown).await["state"], "pending");
    let (status, look) = desk.look("user-1", &shown).await;
    assert_eq!(status, StatusCode::OK, "{look}");
    assert_eq!(
        (&look["browser"], &look["country"], &look["sameCountry"]),
        (&json!("Chrome on Windows"), &json!("DK"), &json!(true))
    );
    assert_eq!(desk.poll(&shown).await["state"], "seen");
    let (status, said) = desk
        .answer("user-1", &shown, json!({ "number": shown.number }))
        .await;
    assert_eq!(
        (status, said),
        (StatusCode::OK, json!({ "state": "approved" }))
    );
    let got = desk.poll(&shown).await;
    assert_eq!(got["state"], "approved");
    assert_eq!(token_uid(got["customToken"].as_str().unwrap()), "user-1");
    assert_eq!(desk.poll(&shown).await, json!({ "state": "expired" }));
}

#[tokio::test]
async fn two_polls_at_once_get_one_sign_in() {
    let desk = desk();
    let shown = desk.start().await;
    desk.look("user-1", &shown).await;
    desk.answer("user-1", &shown, json!({ "number": shown.number }))
        .await;
    let (a, b) = tokio::join!(desk.poll(&shown), desk.poll(&shown));
    let tokens = [a, b]
        .iter()
        .filter(|body| body.get("customToken").is_some())
        .count();
    assert_eq!(tokens, 1);
}

#[tokio::test]
async fn the_phone_is_never_told_which_number_is_right() {
    let desk = desk();
    let shown = desk.start().await;
    let (_, first) = desk.look("user-1", &shown).await;
    let (_, again) = desk.look("user-1", &shown).await;
    assert_eq!(first["numbers"], again["numbers"]);
    let keys: Vec<_> = first.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys.len(), 5, "{keys:?}");
    assert!(first.get("number").is_none());
}

#[tokio::test]
async fn a_wrong_number_ends_it_and_the_right_one_is_too_late() {
    let desk = desk();
    let shown = desk.start().await;
    let (_, look) = desk.look("user-1", &shown).await;
    let (_, said) = desk
        .answer(
            "user-1",
            &shown,
            json!({ "number": wrong(&look, shown.number) }),
        )
        .await;
    assert_eq!(said, json!({ "state": "refused" }));
    assert_eq!(
        desk.answer("user-1", &shown, json!({ "number": shown.number }))
            .await
            .0,
        StatusCode::GONE
    );
    assert_eq!(desk.poll(&shown).await, json!({ "state": "refused" }));
}

#[tokio::test]
async fn no_and_nonsense_are_a_no() {
    for body in [
        json!({ "refuse": true }),
        json!({}),
        json!({ "number": "47" }),
        json!({ "number": 4.7 }),
    ] {
        let desk = desk();
        let shown = desk.start().await;
        desk.look("user-1", &shown).await;
        assert_eq!(
            desk.answer("user-1", &shown, body).await.1,
            json!({ "state": "refused" })
        );
    }
    // A no wins over a right number beside it.
    let desk = desk();
    let shown = desk.start().await;
    desk.look("user-1", &shown).await;
    let both = json!({ "refuse": true, "number": shown.number });
    assert_eq!(
        desk.answer("user-1", &shown, both).await.1,
        json!({ "state": "refused" })
    );
}

#[tokio::test]
async fn a_second_account_gets_nothing_and_changes_nothing() {
    let desk = desk();
    let shown = desk.start().await;
    desk.look("user-1", &shown).await;
    assert_eq!(
        desk.look("user-2", &shown).await,
        (StatusCode::GONE, json!({ "error": "expired" }))
    );
    assert_eq!(
        desk.answer("user-2", &shown, json!({ "number": shown.number }))
            .await
            .0,
        StatusCode::GONE
    );
    assert_eq!(
        desk.answer("user-2", &shown, json!({ "refuse": true }))
            .await
            .0,
        StatusCode::GONE
    );
    assert_eq!(desk.poll(&shown).await["state"], "seen");
}

#[tokio::test]
async fn an_answer_needs_a_look_first() {
    let desk = desk();
    let shown = desk.start().await;
    assert_eq!(
        desk.answer("user-1", &shown, json!({ "number": shown.number }))
            .await
            .0,
        StatusCode::GONE
    );
    assert_eq!(desk.poll(&shown).await["state"], "pending");
}

#[tokio::test]
async fn the_secret_is_what_collects_it() {
    let desk = desk();
    let (shown, other) = (desk.start().await, desk.start().await);
    desk.look("user-1", &shown).await;
    desk.answer("user-1", &shown, json!({ "number": shown.number }))
        .await;
    let crossed = Shown {
        code: shown.code.clone(),
        secret: other.secret,
        number: 0,
    };
    assert_eq!(desk.poll(&crossed).await, json!({ "state": "expired" }));
    assert_eq!(desk.poll(&shown).await["state"], "approved");
}

#[tokio::test]
async fn time_ends_every_state() {
    let desk = desk();
    let waiting = desk.start().await;
    desk.store.advance(91);
    assert_eq!(desk.poll(&waiting).await, json!({ "state": "expired" }));
    assert_eq!(desk.look("user-1", &waiting).await.0, StatusCode::GONE);

    // A phone that looks late still has time to tap, once; looking again adds none.
    let seen = desk.start().await;
    desk.store.advance(80);
    desk.look("user-1", &seen).await;
    desk.store.advance(40);
    assert_eq!(desk.look("user-1", &seen).await.0, StatusCode::OK);
    desk.store.advance(6);
    assert_eq!(
        desk.answer("user-1", &seen, json!({ "number": seen.number }))
            .await
            .0,
        StatusCode::GONE
    );

    let approved = desk.start().await;
    desk.look("user-1", &approved).await;
    desk.store.advance(89);
    desk.answer("user-1", &approved, json!({ "number": approved.number }))
        .await;
    desk.store.advance(16);
    assert_eq!(desk.poll(&approved).await, json!({ "state": "expired" }));
}

#[tokio::test]
async fn the_phone_must_be_signed_in() {
    let desk = desk();
    let shown = desk.start().await;
    for step in ["look", "answer"] {
        let (status, _, _) = desk
            .call(
                step,
                None,
                "DK",
                json!({ "code": shown.code, "number": shown.number }),
            )
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{step}");
    }
    assert_eq!(desk.poll(&shown).await["state"], "pending");
}

#[tokio::test]
async fn broken_values_look_like_a_code_that_ran_out() {
    let desk = desk();
    for code in [
        json!(""),
        json!("short"),
        json!(7),
        json!(null),
        json!("' or 1=1 --aaaaaaaaaa"),
        json!("a".repeat(500)),
    ] {
        let (status, body, _) = desk
            .call("poll", None, "DK", json!({ "code": code, "secret": "s" }))
            .await;
        assert_eq!(
            (status, body),
            (StatusCode::OK, json!({ "state": "expired" }))
        );
        assert_eq!(
            desk.call("look", Some("user-1"), "DK", json!({ "code": code }))
                .await
                .0,
            StatusCode::GONE
        );
    }
}

#[tokio::test]
async fn another_country_is_named_and_an_unknown_one_is_not_guessed() {
    let desk = desk();
    let shown = desk.start().await;
    let (_, far, _) = desk
        .call("look", Some("user-1"), "IT", json!({ "code": shown.code }))
        .await;
    assert_eq!(
        (&far["country"], &far["sameCountry"]),
        (&json!("DK"), &json!(false))
    );
    let (_, unknown, _) = desk
        .call("look", Some("user-1"), "XX", json!({ "code": shown.code }))
        .await;
    assert_eq!(unknown["sameCountry"], Value::Null);
}

#[tokio::test]
async fn the_sql_store_keeps_the_same_rules() {
    use pokoin_accounts::domain::cardrails::code_hash;
    use pokoin_accounts::domain::device_sign_in::{
        new_device_sign_in, DevicePoll, DeviceSignInStore, PostgresDeviceSignInStore,
    };
    use pokoin_accounts::sql::MarketplaceDb;
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    let migration = include_str!("../../../../scripts/sql/195_device_sign_ins.sql");
    sqlx::raw_sql("drop table if exists public.device_sign_ins")
        .execute(&pool)
        .await
        .unwrap();
    for _ in 0..2 {
        sqlx::raw_sql(migration).execute(&pool).await.unwrap();
    }
    let store = Arc::new(PostgresDeviceSignInStore::new(MarketplaceDb::from_pool(
        pool.clone(),
    )));
    let begin = || async {
        let made = new_device_sign_in(CHROME, "DK");
        store.start(made.row.clone()).await.unwrap();
        (code_hash(&made.code), code_hash(&made.secret), made.row)
    };
    let age = |code: String, seconds: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query("update device_sign_ins set expires_at = expires_at - make_interval(secs => $2) where code_hash = $1")
                .bind(code)
                .bind(seconds)
                .execute(&pool)
                .await
                .unwrap();
        }
    };

    let (code, secret, row) = begin().await;
    assert!(
        matches!(store.poll(&code, &secret).await.unwrap(), DevicePoll::Pending { expires_in_ms } if (80_000..=90_000).contains(&expires_in_ms))
    );
    assert_eq!(
        store.answer(&code, "u1", Some(row.number)).await.unwrap(),
        None,
        "answer before look"
    );
    let look = store.look(&code, "u1").await.unwrap().unwrap();
    assert_eq!(
        (look.numbers, look.browser.as_str(), look.country.as_str()),
        (row.numbers, "Chrome on Windows", "DK")
    );
    assert_eq!(
        store.look(&code, "u1").await.unwrap().unwrap().numbers,
        row.numbers
    );
    assert_eq!(store.look(&code, "u2").await.unwrap(), None);
    assert_eq!(
        store.answer(&code, "u2", Some(row.number)).await.unwrap(),
        None
    );
    assert!(matches!(
        store.poll(&code, &secret).await.unwrap(),
        DevicePoll::Seen { .. }
    ));
    assert_eq!(
        store.answer(&code, "u1", Some(row.number)).await.unwrap(),
        Some(true)
    );
    assert_eq!(
        store.poll(&code, &code).await.unwrap(),
        DevicePoll::Expired,
        "wrong secret"
    );
    let mut polls = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let (store, code, secret) = (store.clone(), code.clone(), secret.clone());
        polls.spawn(async move { store.poll(&code, &secret).await.unwrap() });
    }
    let mut signed = polls.join_all().await;
    signed.retain(|poll| *poll != DevicePoll::Expired);
    assert_eq!(signed, [DevicePoll::Approved { uid: "u1".into() }]);

    for (number, state) in [(None, "no"), (Some(5), "wrong")] {
        let (code, secret, row) = begin().await;
        store.look(&code, "u1").await.unwrap();
        assert_eq!(
            store.answer(&code, "u1", number).await.unwrap(),
            Some(false),
            "{state}"
        );
        assert_eq!(
            store.answer(&code, "u1", Some(row.number)).await.unwrap(),
            None,
            "{state}"
        );
        assert_eq!(
            store.poll(&code, &secret).await.unwrap(),
            DevicePoll::Refused,
            "{state}"
        );
    }

    let (code, secret, row) = begin().await;
    age(code.clone(), 80).await;
    let late = store.look(&code, "u1").await.unwrap().unwrap();
    assert!(
        (40_000..=45_000).contains(&late.expires_in_ms),
        "{}",
        late.expires_in_ms
    );
    age(code.clone(), 46).await;
    assert_eq!(store.look(&code, "u1").await.unwrap(), None);
    assert_eq!(
        store.answer(&code, "u1", Some(row.number)).await.unwrap(),
        None
    );
    assert_eq!(
        store.poll(&code, &secret).await.unwrap(),
        DevicePoll::Expired
    );

    age(code.clone(), 700).await;
    begin().await;
    let left: i64 = sqlx::query_scalar("select count(*) from device_sign_ins where code_hash = $1")
        .bind(&code)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "old rows are swept by the next start");
    sqlx::raw_sql("drop table public.device_sign_ins")
        .execute(&pool)
        .await
        .unwrap();
}
