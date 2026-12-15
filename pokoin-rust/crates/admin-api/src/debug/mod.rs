//! Ports of the operator/debug route handlers (`api/marketplace-debug-*.js`,
//! `api/marketplace-image-log.js`, `api/flutter-debug-logs.js`,
//! `api/cardmarket-scrape-observation.js`).
//!
//! Pool discipline: reads run on `state.api.read()` (the Pi hot standby, a
//! SELECT-only role) and every write, including the INSERTs/UPSERTs the Node
//! handlers sent through `marketplaceQuery`, runs on `state.api.write()`. The
//! Node `create table if not exists` guards are migration
//! `scripts/sql/120_admin_debug_tables.sql`; no route runs DDL.

pub mod cm_candidates;
pub mod debug_artists;
pub mod debug_blueprints;
pub mod debug_events;
pub mod debug_refinement;
pub mod expansion_symbols;
pub mod flutter_logs;
pub mod guess_review;
pub mod image_log;
pub mod rate_limit;
pub mod scrape_observation;

use axum::{
    body::Body,
    http::{HeaderName, HeaderValue, StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::any,
    Router,
};
use pokoin_api_common::{http, RouteState};
use serde_json::{Map, Value};

/// Routes owned by this module (paths carry the full `/api` prefix).
pub fn routes() -> Router<RouteState> {
    Router::new()
        .route("/api/marketplace-debug-artists", any(debug_artists::handle))
        .route(
            "/api/marketplace-debug-cardtrader-blueprints",
            any(debug_blueprints::handle),
        )
        .route("/api/marketplace-debug-events", any(debug_events::handle))
        .route(
            "/api/marketplace-debug-refinement",
            any(debug_refinement::handle),
        )
        .route("/api/marketplace-image-log", any(image_log::handle))
        .route("/api/flutter-debug-logs", any(flutter_logs::handle))
        .route(
            "/api/marketplace-cardmarket-guess-review",
            any(guess_review::handle),
        )
        .route(
            "/api/cardmarket-scrape-observation",
            any(scrape_observation::handle),
        )
        .route(
            "/api/marketplace-expansion-symbols",
            any(expansion_symbols::handle),
        )
}

// --- JSON value helpers mirroring the JS coercions the handlers rely on -----

/// `body?.field` for object bodies; missing keys read as `Value::Null`
/// (undefined in Node).
pub(crate) fn value_get<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or(&Value::Null)
}

/// `String(value)`: the JS string conversion of a JSON value.
pub(crate) fn js_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(number) => js_number_text(number),
            None => n.to_string(),
        },
        Value::String(s) => s.clone(),
        Value::Array(items) => items.iter().map(js_string).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

/// `String(value || '')`: JS falsy values (null, false, 0, '', empty array)
/// collapse to `''` before the conversion.
pub(crate) fn js_truthy_string(value: &Value) -> String {
    let falsy = match value {
        Value::Null => true,
        Value::Bool(b) => !*b,
        Value::String(s) => s.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::Object(_) => false,
    };
    if falsy {
        String::new()
    } else {
        js_string(value)
    }
}

/// `Number(x)` where the key may be absent: JS `undefined` converts to NaN,
/// while an explicit JSON `null` converts to 0.
pub(crate) fn js_number_of_optional(value: Option<&Value>) -> Option<f64> {
    match value {
        None => None,
        Some(value) => js_number_of(value),
    }
}

/// `Number(value)`; `None` is JS NaN.
pub(crate) fn js_number_of(value: &Value) -> Option<f64> {
    match value {
        Value::Null => Some(0.0),
        Value::Bool(true) => Some(1.0),
        Value::Bool(false) => Some(0.0),
        Value::Number(n) => n.as_f64(),
        Value::String(s) => http::js_number(s),
        Value::Array(items) => match items.len() {
            0 => Some(0.0),
            1 => js_number_of(&items[0]),
            _ => None,
        },
        Value::Object(_) => None,
    }
}

/// `String(number)` the way V8 prints doubles for the values these handlers
/// see (integers stay integers; exponents beyond 1e21 match V8's `e+21`).
pub(crate) fn js_number_text(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if value == value.trunc() && value.abs() < 1e21 {
        let mut text = format!("{}", value as i128);
        if text == "0" && value.is_sign_negative() {
            text = "0".to_owned();
        }
        return text;
    }
    if value.abs() >= 1e21 {
        return format!("{value:e}");
    }
    format!("{value}")
}

/// `String.prototype.slice(0, maxLength)` — UTF-16 code units, like JS.
pub(crate) fn truncate_utf16(text: &str, max: usize) -> String {
    let mut units = 0usize;
    let mut out = String::new();
    for ch in text.chars() {
        let len = ch.len_utf16();
        if units + len > max {
            break;
        }
        units += len;
        out.push(ch);
    }
    out
}

/// `cleanText(value, maxLength)` of the debug handlers: `String(v || '').trim().slice(0, max)`.
pub(crate) fn clean_text_value(value: &Value, max: usize) -> String {
    truncate_utf16(js_truthy_string(value).trim(), max)
}

/// `Number.isSafeInteger(id) && id > 0 ? id : 0`.
pub(crate) fn clean_blueprint_id_value(value: &Value) -> i64 {
    match js_number_of(value) {
        Some(n) if n.is_finite() && n.trunc() == n && n > 0.0 && n <= 9_007_199_254_740_991.0 => {
            n as i64
        }
        _ => 0,
    }
}

/// A response without a content type (Node `res.status(204).end()`).
pub(crate) fn empty_response(status: StatusCode, headers: &[(&str, &str)]) -> Response {
    let mut response = (status, Body::empty()).into_response();
    let map = response.headers_mut();
    for (name, value) in headers {
        if let (Ok(name), Ok(value)) = (HeaderName::try_from(*name), HeaderValue::try_from(*value))
        {
            map.insert(name, value);
        }
    }
    response
}

/// Append headers to an existing response (route CORS around the shared
/// auth-failure responses).
pub(crate) fn add_headers(response: Response, headers: &[(&str, &str)]) -> Response {
    let mut response = response;
    let map = response.headers_mut();
    for (name, value) in headers {
        if let (Ok(name), Ok(value)) = (HeaderName::try_from(*name), HeaderValue::try_from(*value))
        {
            map.insert(name, value);
        }
    }
    response
}

/// A handler error held as status + JSON body so callers can re-emit it with
/// route-specific headers (Node sets headers before `res.status(...).json`).
#[derive(Debug)]
pub(crate) struct HandlerError {
    pub status: StatusCode,
    pub body: Value,
}

impl HandlerError {
    pub fn new(status: StatusCode, message: &str) -> Self {
        Self {
            status,
            body: serde_json::json!({ "error": message }),
        }
    }

    pub fn message(&self) -> String {
        self.body
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    pub fn into_response_with(self, headers: &[(&str, &str)]) -> Response {
        http::json_with(self.status, self.body, headers)
    }
}

/// JS truthiness for `a || b || c` chains over JSON values.
pub(crate) fn first_truthy<'a>(values: &[&'a Value]) -> Option<&'a Value> {
    for value in values {
        let truthy = match value {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::String(text) => !text.is_empty(),
            Value::Array(items) => !items.is_empty(),
            Value::Number(number) => number.as_f64() != Some(0.0),
            Value::Object(_) => true,
        };
        if truthy {
            return Some(value);
        }
    }
    None
}

/// Infrastructure failure body; the shared sanitize layer turns connection
/// text into the public `503` like Node's `res.json`.
pub(crate) fn internal_error(message: &str) -> Response {
    http::json(
        StatusCode::INTERNAL_SERVER_ERROR,
        serde_json::json!({ "error": message }),
    )
}

/// `error.message` of a sqlx failure as a `HandlerError` (500).
pub(crate) fn db_error(error: sqlx::Error) -> HandlerError {
    HandlerError {
        status: StatusCode::INTERNAL_SERVER_ERROR,
        body: serde_json::json!({ "error": db_error_message(&error) }),
    }
}

/// `error.message` of a sqlx failure the way Node's pg driver surfaces it
/// (bare server message for database errors).
pub(crate) fn db_error_message(error: &sqlx::Error) -> String {
    match error.as_database_error() {
        Some(db) => db.message().to_owned(),
        None => error.to_string(),
    }
}

/// `error.code` of a sqlx failure (`42P01`, `23505`, ...).
pub(crate) fn db_error_code(error: &sqlx::Error) -> Option<String> {
    error
        .as_database_error()
        .and_then(|db| db.code())
        .map(|code| code.to_string())
}

/// Postgres `42P01` (relation does not exist).
pub(crate) fn is_missing_table_error(error: &sqlx::Error) -> bool {
    db_error_code(error).as_deref() == Some("42P01")
}

/// `new Date().toISOString()`.
pub(crate) fn now_iso() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// `timestamp.toISOString()` for a row timestamp (`null` stays null).
pub(crate) fn iso_millis(value: &Option<chrono::DateTime<chrono::Utc>>) -> Value {
    match value {
        Some(value) => Value::String(value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
        None => Value::Null,
    }
}

/// `{ uid, email, username }` returned by `authorizeSearchDebugRequest`:
/// email and username are normalized (trimmed, lowercase) off the verified
/// token claims.
#[derive(Clone, Debug)]
pub(crate) struct DebugUser {
    pub uid: String,
    pub email: String,
    pub username: String,
}

impl DebugUser {
    pub fn from_claims(claims: &pokoin_accounts::firebase::Claims) -> Self {
        Self {
            uid: claims.uid.clone(),
            email: claims.email.trim().to_ascii_lowercase(),
            username: claims.name.trim().to_ascii_lowercase(),
        }
    }

    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "uid": self.uid,
            "email": self.email,
            "username": self.username,
        })
    }
}

/// Query string of the request with Node `req.query` semantics.
pub(crate) fn request_query(uri: &Uri) -> http::Query {
    http::Query::from_uri(uri)
}

/// Insertion-ordered JSON object helper (serde_json `preserve_order`).
pub(crate) fn json_object(entries: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in entries {
        map.insert(key.to_owned(), value);
    }
    Value::Object(map)
}
