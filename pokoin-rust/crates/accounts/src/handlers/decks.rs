//! `GET|POST /api/marketplace-decks` — saved deck lists stored in Firestore.
//!
//! All validation, ownership checks, revision conflicts, and transactions live
//! in [`crate::domain::decks`]. `GET ?share=` is public and cached briefly;
//! every other call requires a verified bearer token and answers
//! `Cache-Control: private, no-store`.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value as Json};

use crate::domain::decks::{
    apply_save, apply_share, delete_deck, get_deck, get_shared_deck, id_from_body, list_decks,
    share_from_body, SaveRequest,
};
use crate::error::ApiError;
use crate::state::DomainState;

use super::{json_cached, method_not_allowed, parse_body, require_claims};

type Result<T> = std::result::Result<T, Box<ApiError>>;

const PRIVATE_CACHE: &str = "private, no-store";
const SHARE_CACHE: &str = "public, max-age=60";

fn unknown_action_error() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(
            "Decks are written by POST with ?action=save, ?action=delete, or ?action=share.",
        )
        .with_code("unknown_action"),
    )
}

fn invalid_body_error() -> ApiError {
    ApiError::bad_request("Invalid JSON request body.")
}

fn write_body(body: &Bytes) -> Result<Json> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(parse_body(body));
    }
    let parsed: Json = serde_json::from_slice(body).map_err(|_| Box::new(invalid_body_error()))?;
    if !parsed.is_object() {
        return Err(Box::new(invalid_body_error()));
    }
    Ok(parsed)
}

fn owner_uid(uid: &str) -> Result<&str> {
    if uid.is_empty() {
        return Err(Box::new(ApiError::unauthorized("Your account has no id.")));
    }
    Ok(uid)
}

async fn decks_inner(
    state: &DomainState,
    method: &Method,
    query: &HashMap<String, String>,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response> {
    let action = query.get("action").map(String::as_str).unwrap_or("");
    let id_param = query.get("id").map(String::as_str);
    let share_param = query.get("share").map(String::as_str);

    if matches!(method.as_str(), "GET" | "HEAD") && action.is_empty() {
        if id_param.is_some() && share_param.is_some() {
            return Err(unknown_action_error());
        }
        if let Some(token) = share_param {
            let firestore = state.firestore()?;
            let deck = get_shared_deck(&firestore, token).await?;
            return Ok(json_cached(
                StatusCode::OK,
                json!({ "deck": deck.to_json() }),
                SHARE_CACHE,
            ));
        }
        let claims = require_claims(state, headers).await?;
        let uid = owner_uid(&claims.uid)?;
        let firestore = state.firestore()?;
        if let Some(id) = id_param {
            let deck = get_deck(&firestore, uid, id).await?;
            return Ok(json_cached(
                StatusCode::OK,
                json!({ "deck": deck.to_json() }),
                PRIVATE_CACHE,
            ));
        }
        let decks = list_decks(&firestore, uid).await?;
        let summaries = decks
            .iter()
            .map(|deck| deck.to_summary_json())
            .collect::<Vec<_>>();
        return Ok(json_cached(
            StatusCode::OK,
            json!({ "decks": summaries }),
            PRIVATE_CACHE,
        ));
    }

    if method.as_str() != "POST" {
        return Err(unknown_action_error());
    }

    let claims = require_claims(state, headers).await?;
    let uid = owner_uid(&claims.uid)?;
    let firestore = state.firestore()?;
    let now_ms = state.clock().now().timestamp_millis();

    match action {
        "save" => {
            let save = SaveRequest::from_body(&write_body(body)?)?;
            let deck = apply_save(&firestore, uid, &save, now_ms).await?;
            Ok(json_cached(
                StatusCode::OK,
                json!({ "deck": deck.to_json() }),
                PRIVATE_CACHE,
            ))
        }
        "delete" => {
            let id = id_from_body(&write_body(body)?)?;
            delete_deck(&firestore, uid, &id).await?;
            Ok(json_cached(
                StatusCode::OK,
                json!({ "ok": true }),
                PRIVATE_CACHE,
            ))
        }
        "share" => {
            let (id, shared) = share_from_body(&write_body(body)?)?;
            let deck = apply_share(&firestore, uid, &id, shared, now_ms).await?;
            Ok(json_cached(
                StatusCode::OK,
                json!({ "deck": deck.to_json() }),
                PRIVATE_CACHE,
            ))
        }
        _ => Err(unknown_action_error()),
    }
}

pub async fn marketplace_decks(
    State(state): State<DomainState>,
    method: Method,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    match decks_inner(&state, &method, &query, &headers, &body).await {
        Ok(response) => response,
        Err(error) => decks_error(*error),
    }
}

fn decks_error(error: ApiError) -> Response {
    let reported = error.status();
    if reported.is_server_error() {
        tracing::error!(%error, "marketplace-decks failed");
    }
    let status = if reported.is_client_error() || reported.is_server_error() {
        reported
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    json_cached(status, error.body(), PRIVATE_CACHE)
}

/// `Allow: GET, POST` for every other method of this path.
pub async fn decks_other() -> Response {
    let mut response = method_not_allowed("GET, POST");
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(PRIVATE_CACHE),
    );
    response
}
