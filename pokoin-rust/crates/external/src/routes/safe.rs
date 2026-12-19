//! `/api/marketplace-safe` — Trade Safe binder and live trade completion.

#![allow(clippy::result_large_err)]
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Uri};
use axum::response::Response;
use serde_json::{json, Value};

use crate::error::{json_response, ApiError, ApiResult};
use crate::routes::util::{body_json, query_first, require_token};
use crate::safe_store;
use crate::state::DomainState;

pub async fn handle(
    State(state): State<DomainState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    if identity.uid.is_empty() {
        return Err(ApiError::new(401, "Sign in to access your Safe.").with_code("auth"));
    }
    let payload = if body.is_empty() {
        json!({})
    } else {
        body_json(&body).await?
    };
    let action = query_first(&uri, "action")
        .or_else(|| {
            payload
                .get("action")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default();

    let out = match action.as_str() {
        "" | "list" => safe_store::list_items(&state.db, &identity.uid).await?,
        "add" => safe_store::add_item(&state.db, &identity.uid, &payload).await?,
        "update" => safe_store::update_item(&state.db, &identity.uid, &payload).await?,
        "remove" => safe_store::remove_item(&state.db, &identity.uid, &payload).await?,
        "complete_trade" => safe_store::complete_trade(&state.db, &identity.uid, &payload).await?,
        _ => return Err(ApiError::bad_request("Unknown Safe action.")),
    };
    Ok(json_response(200, out))
}
