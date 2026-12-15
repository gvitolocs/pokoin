//! Handler panics answer `500` instead of unwinding out of the router.
//!
//! An unwound request takes down its connection task, and anything the task
//! held with it: on 2026-10-10 a sort-comparator panic in
//! `/api/searchbar-token-predict` left the edge's coalesced flight for that URL
//! pending, and every later request for it hung until the watchdog restarted
//! the API.

use std::{any::Any, panic::AssertUnwindSafe};

use axum::{
    body::Body,
    extract::Request,
    http::{header, HeaderValue, StatusCode},
    middleware::Next,
    response::Response,
};
use futures_util::FutureExt;

/// Middleware: runs the rest of the stack under `catch_unwind`, logs the
/// panic with its route and answers [`panic_response`].
pub async fn catch_panic(req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    match AssertUnwindSafe(next.run(req)).catch_unwind().await {
        Ok(response) => response,
        Err(payload) => {
            tracing::error!(%method, %path, panic = panic_message(payload.as_ref()), "handler panicked");
            panic_response()
        }
    }
}

/// The `&str` / `String` a `panic!` carries.
pub fn panic_message(payload: &(dyn Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload")
}

/// `500` JSON with `no-store`, so neither the edge nor Cloudflare keeps it.
pub fn panic_response() -> Response {
    let mut response = Response::new(Body::from(r#"{"error":"Internal server error."}"#));
    *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json; charset=utf-8"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
