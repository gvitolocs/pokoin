//! Ports of the analytics routes (`api/news-event.js`, `api/news-stats.js`).

pub mod news_event;
pub mod news_stats;

use axum::{http::HeaderMap, routing::any, Router};
use pokoin_api_common::RouteState;

/// Routes owned by this module (paths carry the full `/api` prefix). The
/// handlers dispatch the method themselves like the Node reference.
pub fn routes() -> Router<RouteState> {
    Router::new()
        .route("/api/news-event", any(news_event::handle))
        .route("/api/news-stats", any(news_stats::handle))
}

/// `clientIp(req)` of `news-event.js`: cf-connecting-ip, then the first
/// forwarded hop, then the socket (not observable behind the edge proxy).
pub(crate) fn rate_limit_client_ip(headers: &HeaderMap) -> String {
    let cf = headers
        .get("cf-connecting-ip")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .trim();
    if !cf.is_empty() {
        return cf.to_owned();
    }
    headers
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .split(',')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned()
}
