//! Runtime body validation precedes handler authentication, as in Node.
use axum::{body::{to_bytes, Body}, extract::Request, middleware::Next, response::Response};
use axum::http::StatusCode;
use serde_json::{json, Value};
use std::sync::OnceLock;
use pokoin_api_common::http;

fn route_body_mode(path: &str) -> Option<bool> {
    static MANIFEST: OnceLock<Vec<Value>> = OnceLock::new();
    let routes = MANIFEST.get_or_init(|| serde_json::from_str(include_str!("../fixtures/route-manifest.json")).unwrap_or_default());
    routes.iter().find(|route| {
        let Some(pattern) = route["path"].as_str() else { return false };
        let a: Vec<_> = pattern.trim_matches('/').split('/').collect();
        let b: Vec<_> = path.trim_matches('/').split('/').collect();
        a.len() == b.len() && a.iter().zip(&b).all(|(part, value)| {
            (part.starts_with(':') && !value.is_empty()) || part == value
        })
    }).map(|route| route["rawBody"].as_bool().unwrap_or(false))
}

pub async fn validate(req: Request, next: Next) -> Response {
    let Some(raw) = route_body_mode(req.uri().path()) else { return next.run(req).await };
    let (parts, body) = req.into_parts();
    let bytes = match to_bytes(body, http::JSON_LIMIT_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => return http::json(StatusCode::PAYLOAD_TOO_LARGE, json!({"error":"Request body too large."})),
    };
    if !raw {
        if let Err(response) = http::parse_body(&parts.headers, &bytes) { return response }
    }
    next.run(Request::from_parts(parts, Body::from(bytes))).await
}
