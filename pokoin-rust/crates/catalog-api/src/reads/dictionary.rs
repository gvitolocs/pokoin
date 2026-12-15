//! `GET /api/dictionary` — the versioned, append-only numeric code tables the
//! compact (`c1`) encoding codes against.
//!
//! The body is static: it is built from `pokoin_api_common::compact::dict`, not
//! from the database, so the route never touches a pool and can be cached for a
//! long time.
//!
//! Caching has two modes, because "append-only" and "immutable" are not the
//! same promise:
//!
//! - `GET /api/dictionary` — the *current* dictionary, whatever that is. It can
//!   gain entries, so it is revalidated: a short `max-age`, a long
//!   `s-maxage`/`stale-while-revalidate`, and an `ETag` so a revalidation is a
//!   304 rather than a re-download.
//! - `GET /api/dictionary?v=<version>` — a pinned version. The tables of a
//!   given version can never change (entries are only appended, under a new
//!   version), so that response is genuinely `immutable`. A client that pins
//!   the version a `c1` payload declared gets one request, ever.
//!
//! A `?v=` that is not the current version is a 409 rather than a wrong body:
//! old versions are not retained as separate documents, and silently answering
//! with the current tables would defeat the point of pinning.

use axum::http::{header, HeaderMap, Method, StatusCode, Uri};
use axum::response::Response;
use pokoin_api_common::compact::dict;
use pokoin_api_common::http;
use serde_json::json;

use super::util;

/// Revalidated caching for the unpinned document.
const CACHE_CURRENT: &str = "public, max-age=3600, s-maxage=86400, stale-while-revalidate=604800";

/// A pinned version can never change its bytes.
const CACHE_PINNED: &str = "public, max-age=31536000, s-maxage=31536000, immutable";

pub async fn handler(method: Method, headers: HeaderMap, uri: Uri) -> Response {
    if method != Method::GET {
        return util::method_not_allowed("GET");
    }
    let q = http::Query::from_uri(&uri);
    let pinned = q.search_param("v").map(str::trim).filter(|v| !v.is_empty());

    if let Some(pinned) = pinned {
        if pinned != dict::VERSION {
            return http::json_with(
                StatusCode::CONFLICT,
                json!({
                    "error": "Unknown dictionary version.",
                    "requested": pinned,
                    "version": dict::VERSION,
                }),
                &cors_with("no-store"),
            );
        }
    }

    let etag = etag();
    let cache_control = if pinned.is_some() {
        CACHE_PINNED
    } else {
        CACHE_CURRENT
    };

    if if_none_match_has(&headers, &etag) {
        let mut headers = cors_with(cache_control);
        headers.push(("etag", &etag));
        return http::raw(
            StatusCode::NOT_MODIFIED,
            "application/json; charset=utf-8",
            axum::body::Body::empty(),
            &headers,
        );
    }

    let mut response_headers = cors_with(cache_control);
    response_headers.push(("etag", &etag));
    http::json_with(StatusCode::OK, dict::document(), &response_headers)
}

/// A strong validator: the version pins the bytes, because entries are only
/// ever appended under a new version.
fn etag() -> String {
    format!("\"c1-dict-{}\"", dict::VERSION)
}

fn cors_with<'a>(cache_control: &'a str) -> Vec<(&'a str, &'a str)> {
    let mut headers: Vec<(&str, &str)> = http::READ_CORS.to_vec();
    headers.push(("cache-control", cache_control));
    headers
}

/// `If-None-Match` listing this entity tag (or `*`). Weak comparison, which is
/// what a cache revalidation of a GET is allowed to use.
fn if_none_match_has(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|candidate| {
            candidate == "*" || candidate.trim_start_matches("W/").trim() == etag
        })
}
