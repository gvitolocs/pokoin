//! `POST /api/device-sign-in/{start,poll,look,answer}`: sign a computer in with a phone that is already signed in. The
//! rules and the storage are in [`crate::domain::device_sign_in`], the whole exchange in `docs/SIGN_IN_WITH_PHONE.md`.
//!
//! These calls are made by pokoin.com's own pages only, so no CORS header is set. A code that is unknown, used up, run
//! out or somebody else's always gets the same answer. Codes, secrets, hashes and tokens are never logged.

#![allow(clippy::result_large_err)]

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value as JsonValue};

use crate::domain::cardrails::code_hash;
use crate::domain::device_sign_in::{self as domain, DevicePoll};
use crate::error::{ApiError, Result};
use crate::rate_limit::RateLimitRequest;
use crate::state::DomainState;

use super::{parse_body, require_claims, string_field};

fn private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn reply(result: Result<JsonValue>) -> Response {
    private(match result {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    })
}

fn gone() -> ApiError {
    ApiError::new(StatusCode::GONE, "expired")
}

fn text_header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

fn country_of(headers: &HeaderMap) -> String {
    domain::country_code(text_header(headers, "cf-ipcountry"))
}

/// The computer asks for a code to show.
pub async fn start(State(state): State<DomainState>, headers: HeaderMap) -> Response {
    reply(start_inner(&state, &headers).await)
}

async fn start_inner(state: &DomainState, headers: &HeaderMap) -> Result<JsonValue> {
    let made = domain::new_device_sign_in(text_header(headers, "user-agent"), &country_of(headers));
    let number = made.row.number;
    state.device_sign_in_store()?.start(made.row).await?;
    Ok(json!({
        "code": made.code,
        "secret": made.secret,
        "number": number,
        "expiresInMs": domain::LIFE_SECONDS * 1000,
        "pollMs": domain::POLL_MS,
    }))
}

/// The computer asks whether the phone has answered, and collects the sign-in once.
pub async fn poll(State(state): State<DomainState>, body: Bytes) -> Response {
    reply(poll_inner(&state, &body).await)
}

async fn poll_inner(state: &DomainState, body: &Bytes) -> Result<JsonValue> {
    let body = parse_body(body);
    let (code, secret) = (string_field(&body, "code"), string_field(&body, "secret"));
    if !domain::is_code(&code) || !domain::is_secret(&secret) {
        return Ok(json!({ "state": "expired" }));
    }
    let told = state
        .device_sign_in_store()?
        .poll(&code_hash(&code), &code_hash(&secret))
        .await?;
    Ok(match told {
        DevicePoll::Pending { expires_in_ms } => {
            json!({ "state": "pending", "expiresInMs": expires_in_ms })
        }
        DevicePoll::Seen { expires_in_ms } => {
            json!({ "state": "seen", "expiresInMs": expires_in_ms })
        }
        DevicePoll::Refused => json!({ "state": "refused" }),
        DevicePoll::Expired => json!({ "state": "expired" }),
        DevicePoll::Approved { uid } => {
            let token = state
                .service_account()
                .ok_or_else(|| ApiError::internal("Firebase Auth is not configured."))?
                .create_custom_token(&uid, None)
                .map_err(ApiError::from)?;
            tracing::info!("device sign-in collected");
            json!({ "state": "approved", "customToken": token })
        }
    })
}

/// Who is asking, and the hash of the code they bring. Counted per account before the store is asked anything.
async fn phone(
    state: &DomainState,
    headers: &HeaderMap,
    body: &JsonValue,
    scope: &str,
) -> Result<(String, String)> {
    let claims = require_claims(state, headers).await?;
    let verdict = state
        .limiter()
        .check(RateLimitRequest {
            scope,
            identity: &claims.uid,
            limit: domain::ACCOUNT_LIMIT,
            window_seconds: domain::ACCOUNT_WINDOW_SECONDS,
        })
        .await;
    if !verdict.allowed {
        return Err(ApiError::too_many_requests("rate_limited"));
    }
    let code = string_field(body, "code");
    if claims.uid.is_empty() || !domain::is_code(&code) {
        return Err(gone());
    }
    Ok((claims.uid, code_hash(&code)))
}

/// The phone asks what it would be allowing.
pub async fn look(State(state): State<DomainState>, headers: HeaderMap, body: Bytes) -> Response {
    reply(look_inner(&state, &headers, &body).await)
}

async fn look_inner(state: &DomainState, headers: &HeaderMap, body: &Bytes) -> Result<JsonValue> {
    let (uid, code) = phone(state, headers, &parse_body(body), "device-sign-in-look").await?;
    let look = state
        .device_sign_in_store()?
        .look(&code, &uid)
        .await?
        .ok_or_else(gone)?;
    let here = country_of(headers);
    let same_country = (!here.is_empty() && !look.country.is_empty()).then(|| here == look.country);
    Ok(json!({
        "browser": look.browser,
        "country": look.country,
        "sameCountry": same_country,
        "numbers": look.numbers,
        "expiresInMs": look.expires_in_ms,
    }))
}

/// The phone says yes, with the number it was shown, or no.
pub async fn answer(State(state): State<DomainState>, headers: HeaderMap, body: Bytes) -> Response {
    reply(answer_inner(&state, &headers, &body).await)
}

async fn answer_inner(state: &DomainState, headers: &HeaderMap, body: &Bytes) -> Result<JsonValue> {
    let body = parse_body(body);
    let (uid, code) = phone(state, headers, &body, "device-sign-in-answer").await?;
    let refused = body.get("refuse").and_then(JsonValue::as_bool) == Some(true);
    let number = body
        .get("number")
        .and_then(JsonValue::as_i64)
        .filter(|_| !refused);
    let approved = state
        .device_sign_in_store()?
        .answer(&code, &uid, number)
        .await?
        .ok_or_else(gone)?;
    tracing::info!(approved, "device sign-in answered");
    Ok(json!({ "state": if approved { "approved" } else { "refused" } }))
}
