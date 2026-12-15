//! `POST, OPTIONS /api/marketplace-autocomplete` — native port of the live
//! Node handler `.reference-node/api/marketplace-autocomplete.js` (and the
//! helpers it requires: `_marketplace_row.js`, `_marketplace_canonical_path.js`,
//! `_marketplace_card_emoji.js`, `_searchbar_session.js`, `_search_debug_auth.js`,
//! `_marketplace_search_engine.js`, the `_marketplace_db` pools it reads through
//! and the redis-engine path of `marketplace-search-candidates.js`).
//!
//! Production runs `MARKETPLACE_SEARCH_ENGINE=redis`, so the engine branch the
//! handler actually serves (`useMeiliSearchForLanguage`) queries RediSearch and
//! hydrates the candidate ids from `marketplace_search_candidates`; the Meili
//! HTTP path is dead code in production and is intentionally absent.
//!
//! File map (mirrors the sections of the 7k-line JS file):
//! - `normalize` — `compact`, `searchTerms`, variation/rarity/expansion vocab,
//!   fuzzy distance, n-gram chunks (`cleanSearchTerm`/`cleanLimit`/`cleanLanguage`
//!   of `marketplace-search-candidates.js`).
//! - `ladder` — candidate-id ladder + analytics skip + timeout budgets.
//! - `row` — `normalizeMarketplaceRow`, canonical paths, card emoji fields,
//!   theme packs (`vt`).
//! - `rank` — token plans, `scoreRow`, ranking, predictive merges, shard plans.
//! - `request` — body parsing, search/prediction contexts, depth bookkeeping.
//! - `engine` — pools, SQL, RediSearch, Supabase (Postgres + REST), circuits.
//! - `analytics` — searchbar session cancel state, personalization, boosts.
//! - `handler` — axum entrypoints and the response envelopes.

pub mod analytics;
pub mod engine;
pub mod handler;
pub mod ladder;
pub mod normalize;
pub mod rank;
pub mod request;
pub mod row;

use axum::{routing::post, Router};
use pokoin_api_common::RouteState;

/// Routes owned by this module: `POST, OPTIONS /api/marketplace-autocomplete`.
pub fn routes() -> Router<RouteState> {
    Router::new().route(
        "/api/marketplace-autocomplete",
        post(handler::autocomplete)
            .options(handler::preflight)
            .fallback(handler::method_not_allowed),
    )
}

/// CORS headers of the Node handler (`setCorsHeaders`).
pub const CORS_HEADERS: [(&str, &str); 4] = [
    ("access-control-allow-origin", "*"),
    ("access-control-allow-methods", "POST, OPTIONS"),
    (
        "access-control-allow-headers",
        "Content-Type, Authorization",
    ),
    ("access-control-max-age", "86400"),
];
