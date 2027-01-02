//! `POST /api/tool-sign-in/{start,poll,look,answer,end}`: connect a command line tool to an account, from the terminal
//! that wants it and the browser that answers. The rules and the storage are in [`crate::tool_sign_in`], the whole
//! exchange in `docs/TOOL_SIGN_IN.md`.
//!
//! These calls come from a terminal and from pokoin.com's own approve page, so no CORS header is set and no answer may
//! be cached. A code that is unknown, used, run out or somebody else's always gets the same answer. Codes, secrets,
//! hashes and tokens are never logged.
#![allow(clippy::result_large_err)]

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value as JsonValue};

use pokoin_accounts::domain::cardrails::code_hash;
use pokoin_accounts::domain::device_sign_in as phone;

use super::{parse_json_body, text_field};
use crate::auth;
use crate::error::ApiError;
use crate::seller_api as api;
use crate::state::{AuthedUser, DomainState};
use crate::tool_sign_in::{self as tool, ToolPoll};

fn private(mut response: Response) -> Response {
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn reply(result: Result<JsonValue, ApiError>) -> Response {
    private(match result {
        Ok(body) => (StatusCode::OK, Json(body)).into_response(),
        Err(error) => error.into_response(),
    })
}

/// The one answer for every code this request may not have: 410, and no word about which of the four it was.
fn gone() -> ApiError {
    ApiError::gone("expired")
}

fn text_header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
}

fn country_of(headers: &HeaderMap) -> String {
    phone::country_code(text_header(headers, "cf-ipcountry"))
}

/// The terminal asks for a code to show. No sign-in: what it can do with the code is decided by the
/// person who answers it, and until then it can do nothing at all.
pub async fn start(State(state): State<DomainState>, headers: HeaderMap, body: Bytes) -> Response {
    reply(start_inner(&state, &headers, &body).await)
}

async fn start_inner(
    state: &DomainState,
    headers: &HeaderMap,
    bytes: &Bytes,
) -> Result<JsonValue, ApiError> {
    let body = parse_json_body(bytes)?;
    if tool::clean_client(&text_field(&body, &["client"], 40)).is_none() {
        return Err(
            ApiError::bad_request("Pokoin does not connect that tool yet.")
                .with_code("unknown_client"),
        );
    }
    let asked = tool::new_tool_sign_in(
        tool::clean_label(&text_field(&body, &["label"], 40)),
        tool::clean_access(&text_field(&body, &["access"], 20)),
        tool::clean_days(body.get("days").and_then(JsonValue::as_i64)),
        text_header(headers, "user-agent"),
        &country_of(headers),
    );
    let number = asked.row.number;
    state.tool_sign_in_store().start(asked.row).await?;
    Ok(json!({
        "code": asked.code,
        "secret": asked.secret,
        "number": number,
        "verifyUrl": tool::verify_url(&asked.code),
        "expiresInMs": tool::LIFE_SECONDS * 1000,
        "pollMs": tool::POLL_MS,
    }))
}

/// The terminal asks whether the person has answered, and collects the token once.
pub async fn poll(State(state): State<DomainState>, body: Bytes) -> Response {
    reply(poll_inner(&state, &body).await)
}

async fn poll_inner(state: &DomainState, bytes: &Bytes) -> Result<JsonValue, ApiError> {
    let body = parse_json_body(bytes)?;
    let code = text_field(&body, &["code"], 64);
    let secret = text_field(&body, &["secret"], 64);
    if !phone::is_code(&code) || !phone::is_secret(&secret) {
        return Ok(json!({ "state": "expired" }));
    }
    let told = state
        .tool_sign_in_store()
        .poll(&code_hash(&code), &code_hash(&secret))
        .await?;
    Ok(match told {
        ToolPoll::Pending { expires_in_ms } => {
            json!({ "state": "pending", "expiresInMs": expires_in_ms })
        }
        ToolPoll::Seen { expires_in_ms } => {
            json!({ "state": "seen", "expiresInMs": expires_in_ms })
        }
        ToolPoll::Refused => json!({ "state": "refused" }),
        ToolPoll::Limit => json!({ "state": "limit" }),
        ToolPoll::Expired => json!({ "state": "expired" }),
        ToolPoll::Approved {
            uid,
            token,
            access,
            expires_at,
            label,
            country,
        } => {
            let (name, _) = super::seller_api::seller_profile(state, &uid).await;
            mail_connected(state, uid, label, country, access.clone(), expires_at);
            tracing::info!("tool sign-in collected");
            json!({
                "state": "approved",
                "token": token,
                "access": access,
                "expiresAt": expires_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                "account": {
                    "name": if name.is_empty() { "Pokoin seller".to_string() } else { name },
                },
            })
        }
    })
}

/// What the owner is told, after the answer. The address is the account's own (`users/{uid}.email`,
/// as every other mail of this crate finds it), the sender the no-reply one. A mail that fails changes
/// nothing for the terminal that already has its token, so this walks away from the request rather than
/// holding the answer up for it, and nothing it logs names the address, the token or the mail's body.
fn mail_connected(
    state: &DomainState,
    uid: String,
    label: String,
    country: String,
    access: String,
    expires_at: chrono::DateTime<chrono::Utc>,
) {
    let mailer = state.clone();
    tokio::spawn(async move {
        let Ok(firestore) = mailer.firestore() else {
            return;
        };
        let Ok(profile) = crate::store::read_user(firestore, &uid).await else {
            return;
        };
        let email = profile
            .get("email")
            .and_then(JsonValue::as_str)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if !crate::email::can_email_user(&email) {
            return;
        }
        let message = tool::connected_mail(&label, &country, &access, expires_at);
        if let Err(error) = crate::email::send_email(
            mailer.http(),
            &crate::email::no_reply_email_from(),
            &email,
            &message.subject,
            &message.text,
            &message.html,
        )
        .await
        {
            tracing::warn!(
                code = error.code.as_deref().unwrap_or("email_delivery_failed"),
                status = error.status.as_u16(),
                "tool connection mail not sent"
            );
        }
    });
}

/// Who is answering, and the hash of the code they bring. Counted per account before the store is
/// asked anything, so a person cannot be worn down by somebody else's codes.
async fn person(
    state: &DomainState,
    uid: &str,
    body: &JsonValue,
    scope: &str,
) -> Result<String, ApiError> {
    let (allowed, _) = crate::handlers::cart::limit_best_effort(
        state,
        scope,
        uid,
        phone::ACCOUNT_LIMIT,
        phone::ACCOUNT_WINDOW_SECONDS as i64,
    )
    .await;
    if !allowed {
        return Err(
            ApiError::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited").with_code("rate_limited")
        );
    }
    let code = text_field(body, &["code"], 64);
    if uid.is_empty() || !phone::is_code(&code) {
        return Err(gone());
    }
    Ok(code_hash(&code))
}

/// The person sees what is asking, and what it would be allowed to do.
pub async fn look(
    State(state): State<DomainState>,
    AuthedUser(claims): AuthedUser,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    reply(look_inner(&state, &claims.uid, &headers, &body).await)
}

async fn look_inner(
    state: &DomainState,
    uid: &str,
    headers: &HeaderMap,
    bytes: &Bytes,
) -> Result<JsonValue, ApiError> {
    let code = person(state, uid, &parse_json_body(bytes)?, "tool-sign-in-look").await?;
    let shown = state
        .tool_sign_in_store()
        .look(&code, uid)
        .await?
        .ok_or_else(gone)?;
    let here = country_of(headers);
    let same_country =
        (!here.is_empty() && !shown.country.is_empty()).then(|| here == shown.country);
    Ok(json!({
        "client": shown.client,
        "label": shown.label,
        "country": shown.country,
        "sameCountry": same_country,
        "access": shown.access,
        "days": shown.days,
        "numbers": shown.numbers,
        "expiresInMs": shown.expires_in_ms,
    }))
}

/// The person says yes, with the number they were shown and no more rights than they meant to give,
/// or no.
pub async fn answer(
    State(state): State<DomainState>,
    AuthedUser(claims): AuthedUser,
    body: Bytes,
) -> Response {
    reply(answer_inner(&state, &claims.uid, &body).await)
}

async fn answer_inner(
    state: &DomainState,
    uid: &str,
    bytes: &Bytes,
) -> Result<JsonValue, ApiError> {
    let body = parse_json_body(bytes)?;
    let code = person(state, uid, &body, "tool-sign-in-answer").await?;
    let refused = body.get("refuse").and_then(JsonValue::as_bool) == Some(true);
    let number = body
        .get("number")
        .and_then(JsonValue::as_i64)
        .filter(|_| !refused);
    // Only the two words that lower something are taken from the body: `sell` names no change, a length
    // that is not one of the three names none either, and a raise is not an answer this route has.
    let access = body
        .get("access")
        .and_then(JsonValue::as_str)
        .filter(|asked| *asked == tool::READ);
    let days = body
        .get("days")
        .and_then(JsonValue::as_i64)
        .filter(|asked| tool::DAYS.contains(asked));
    let approved = state
        .tool_sign_in_store()
        .answer(&code, uid, number, access, days)
        .await?
        .ok_or_else(gone)?;
    tracing::info!(approved, "tool sign-in answered");
    Ok(json!({ "state": if approved { "approved" } else { "refused" } }))
}

/// The terminal gives its token back. `logout` on a machine that is being wiped has to work, so this
/// one is asked for by the token itself and not by a sign-in.
pub async fn end(State(state): State<DomainState>, headers: HeaderMap) -> Response {
    reply(end_inner(&state, &headers).await)
}

async fn end_inner(state: &DomainState, headers: &HeaderMap) -> Result<JsonValue, ApiError> {
    let header = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok());
    let token = auth::bearer(header).map_err(ApiError::from)?;
    let token = token.trim();
    if !token.starts_with(api::TOKEN_PREFIX) || token.len() > 200 {
        return Err(
            ApiError::unauthorized("Invalid or revoked Pokoin API token.")
                .with_code("seller_api/invalid-token"),
        );
    }
    state.tool_sign_in_store().end(token).await?;
    tracing::info!("tool sign-in ended");
    Ok(json!({ "ok": true }))
}
