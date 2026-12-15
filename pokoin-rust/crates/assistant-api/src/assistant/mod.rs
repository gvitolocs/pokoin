//! Assistant route crate: `/api/trainingai-card-classify` (POST/OPTIONS).

pub mod classify;
pub mod context;
pub mod external;
pub mod grounding;
pub mod handler;
pub mod intent;
pub mod text;

use axum::Router;
use pokoin_api_common::RouteState;

/// Routes owned by this module (paths carry the `/api` prefix). The body
/// limit mirrors the 10 MiB cap the Node runtime applied (`JSON_LIMIT_BYTES`).
pub fn routes() -> Router<RouteState> {
    use axum::extract::DefaultBodyLimit;
    Router::new()
        .route(
            "/api/trainingai-card-classify",
            axum::routing::any(classify::trainingai_card_classify),
        )
        .layer(DefaultBodyLimit::max(
            pokoin_api_common::http::JSON_LIMIT_BYTES,
        ))
}
