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

/// A 5xx is a server fault: the cause goes to the log and the seller gets one
/// generic line, never raw `sqlx` or pool text (the same wall `routes/scan.rs`
/// puts in front of `/api/scan/*`). A 4xx is the seller's own bad request and is
/// passed through as it is.
fn safe_error(mut error: ApiError) -> ApiError {
    if error.status >= 500 {
        tracing::error!(
            status = error.status,
            code = ?error.code,
            message = %error.message,
            "safe route failed"
        );
        error.message = "Safe service error.".into();
        error.code = None;
    }
    error
}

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
        "" | "list" => safe_store::list_items(&state.db, &identity.uid).await,
        "add" => safe_store::add_item(&state.db, &identity.uid, &payload).await,
        "update" => safe_store::update_item(&state.db, &identity.uid, &payload).await,
        "remove" => safe_store::remove_item(&state.db, &identity.uid, &payload).await,
        "complete_trade" => safe_store::complete_trade(&state.db, &identity.uid, &payload).await,
        _ => Err(ApiError::bad_request("Unknown Safe action.")),
    };
    let out = out.map_err(safe_error)?;
    Ok(json_response(200, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 5xx never reaches the seller as itself: the cause is logged and the
    /// message and code are replaced by one generic line.
    #[test]
    fn a_server_fault_is_redacted_before_it_reaches_the_seller() {
        let fault = ApiError::new(500, "sqlx error: connection refused to 10.0.0.4:5432")
            .with_code("database");
        let said = safe_error(fault);
        assert_eq!(said.status, 500);
        assert_eq!(said.message, "Safe service error.");
        assert_eq!(said.code, None::<String>);
        assert!(!said.message.contains("sqlx"));

        // A 4xx is the seller's own request: the text and the code stand, so the
        // desk can still tell "not found" from "too many tabs".
        for (status, code) in [
            (400, "bad_request"),
            (401, "auth"),
            (404, "not_found"),
            (409, "batch_full"),
        ] {
            let client = ApiError::new(status, "Safe item not found.").with_code(code);
            let said = safe_error(client);
            assert_eq!(said.status, status);
            assert_eq!(said.message, "Safe item not found.");
            assert_eq!(said.code.as_deref(), Some(code));
        }
    }
}
