//! Collection and portfolio routes:
//! `marketplace-collection`, `marketplace-collection-summary`, and the
//! authenticated BFF reads that back `/collection` and the dashboard Portfolio.
//!
//! Ownership is always `decoded.uid` from a verified bearer — never a
//! client-supplied uid (D00006D / D00006E).

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use serde_json::{json, Value as Json};

use crate::domain::collection::{
    attach_owned_card_ids, list_owned_collection, listed_card_ids_from_rows,
    live_listings_from_rows, merge_live_listings, remove_owned_collection_item,
    update_owned_collection_item, LiveListings, OwnedCollection, LIVE_LISTINGS_LINKED_SQL,
    LIVE_LISTINGS_SQL, LIVE_LISTING_CARD_IDS_SQL,
};
use crate::error::{ApiError, Result};
use crate::sql::{MarketplaceDb, SqlError, SqlParam};
use crate::state::DomainState;

use super::{json_cached, number_field, parse_body, require_claims, string_field};

/// `GET /api/marketplace-collection`, `POST ?action=remove`, and
/// `POST ?action=update|price|trade` (the two aliases spell the same write).
pub async fn marketplace_collection(
    State(state): State<DomainState>,
    Query(query): Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    match marketplace_collection_inner(&state, &query, &headers, &body).await {
        Ok(response) => response,
        Err(error) => error.into_response(),
    }
}

async fn marketplace_collection_inner(
    state: &DomainState,
    query: &std::collections::HashMap<String, String>,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response> {
    let action = query.get("action").map(String::as_str).unwrap_or("");
    if !matches!(action, "remove" | "update" | "price" | "trade") {
        return Err(ApiError::bad_request("Unknown collection action."));
    }
    let claims = require_claims(state, headers).await?;
    let firestore = state.firestore()?;
    let body = parse_body(body);
    let item_id = string_field(&body, "itemId");
    let result = if action == "remove" {
        remove_owned_collection_item(
            &firestore,
            &claims.uid,
            &item_id,
            number_field(&body, "quantity"),
        )
        .await?
    } else {
        update_owned_collection_item(
            &firestore,
            &claims.uid,
            &item_id,
            price_pkn_field(&body)?,
            for_trade_field(&body),
        )
        .await?
    };
    Ok(json_cached(StatusCode::OK, result, "private, no-store"))
}

/// `pricePkn`: omitted stays `None`, an explicit `null` is `Some(None)` (clear),
/// and a string or a boolean is a 400 rather than a silent zero.
#[allow(clippy::result_large_err)]
fn price_pkn_field(body: &Json) -> Result<Option<Option<f64>>> {
    let Some(value) = body.get("pricePkn") else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(Some(None));
    }
    match value.as_f64() {
        Some(number) => Ok(Some(Some(number))),
        None => Err(ApiError::bad_request(
            "Trade price must be a positive amount.",
        )),
    }
}

/// `forTrade` only when the body carries a real boolean.
fn for_trade_field(body: &Json) -> Option<bool> {
    body.get("forTrade").and_then(Json::as_bool)
}

/// `GET /api/marketplace-collection`.
///
/// `?limit=N` sends only the first N holdings in collection order (at most
/// [`FIRST_PAGE_MAX`]) with the whole collection's totals: the landing binder's
/// first page. That answer is `private, no-cache` with an `ETag`, so the
/// browser revalidates it and a page that did not change comes back as a 304.
pub async fn marketplace_collection_get(
    State(state): State<DomainState>,
    Query(query): Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    match collection_list_inner(&state, &query, &headers).await {
        Ok(response) => response,
        Err(error) => collection_error(error, false),
    }
}

/// Largest `?limit=` the first-page read answers with.
pub const FIRST_PAGE_MAX: usize = 60;

/// `?limit=N`: `None` (the whole collection) when absent, not a number, or 0.
fn first_page_limit(query: &std::collections::HashMap<String, String>) -> Option<usize> {
    let limit = query.get("limit")?.trim().parse::<usize>().ok()?;
    (limit > 0).then(|| limit.min(FIRST_PAGE_MAX))
}

async fn collection_list_inner(
    state: &DomainState,
    query: &std::collections::HashMap<String, String>,
    headers: &HeaderMap,
) -> Result<Response> {
    let claims = require_claims(state, headers).await?;
    let firestore = state.firestore()?;
    let listed = list_owned_collection(&firestore, &claims.uid).await?;
    let Some(limit) = first_page_limit(query) else {
        return Ok(json_cached(
            StatusCode::OK,
            listed.to_json(),
            "private, no-store",
        ));
    };
    let body = listed.first_page_json(limit);
    let etag = body_etag(&body);
    let mut response = json_cached(StatusCode::OK, body, "private, no-cache");
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response.headers_mut().insert(header::ETAG, value);
    }
    Ok(response)
}

/// FNV-1a 64 over the JSON bytes, with their length (the API's public `ETag` form).
fn body_etag(body: &Json) -> String {
    let bytes = serde_json::to_vec(body).unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in &bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("\"{hash:016x}-{:x}\"", bytes.len())
}

/// `?ids=1`: include the deduplicated `ownedCardIds` index (collection + live listings)
/// with `ETag` revalidation so set desks can paint ownership counts without paginating inventory.
fn wants_owned_ids(query: &std::collections::HashMap<String, String>) -> bool {
    matches!(
        query
            .get("ids")
            .map(|value| value.trim().to_ascii_lowercase())
            .as_deref(),
        Some("1" | "true" | "yes")
    )
}

fn normalize_etag(tag: &str) -> &str {
    let trimmed = tag.trim();
    trimmed.strip_prefix("W/").unwrap_or(trimmed)
}

/// True when `If-None-Match` names `etag` (exact, weak `W/` prefix, or `*`).
fn if_none_match_matches(headers: &HeaderMap, etag: &str) -> bool {
    let Some(raw) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let target = normalize_etag(etag);
    raw.split(',').any(|candidate| {
        let trimmed = candidate.trim();
        trimmed == "*" || normalize_etag(trimmed) == target
    })
}

fn etag_json_response(headers: &HeaderMap, body: Json) -> Response {
    let etag = body_etag(&body);
    if if_none_match_matches(headers, &etag) {
        let mut response = Response::new(axum::body::Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-cache"),
        );
        if let Ok(value) = HeaderValue::from_str(&etag) {
            response.headers_mut().insert(header::ETAG, value);
        }
        return response;
    }
    let mut response = json_cached(StatusCode::OK, body, "private, no-cache");
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response.headers_mut().insert(header::ETAG, value);
    }
    response
}

/// `GET /api/marketplace-collection-summary`.
///
/// `?ids=1` also returns `ownedCardIds`, `collectionCardIds`, and `listedCardIds`
/// (with `ETag` + `304 Not Modified` support).
pub async fn marketplace_collection_summary(
    State(state): State<DomainState>,
    Query(query): Query<std::collections::HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    match collection_summary_inner(&state, &query, &headers).await {
        Ok(response) => response,
        Err(error) => collection_error(error, false),
    }
}

#[allow(clippy::result_large_err)]
async fn collection_summary_inner(
    state: &DomainState,
    query: &std::collections::HashMap<String, String>,
    headers: &HeaderMap,
) -> Result<Response> {
    let claims = require_claims(state, headers).await?;
    let firestore = state.firestore()?;
    let uid = claims.uid;
    let include_ids = wants_owned_ids(query);

    // No read pool: the summary stays the collection sum, with `listed: null`.
    let Ok(db) = state.marketplace_db() else {
        let owned = list_owned_collection(&firestore, &uid).await?;
        let mut body = owned.to_summary_json();
        if include_ids {
            attach_owned_card_ids(&mut body, &owned, &[]);
            return Ok(etag_json_response(headers, body));
        }
        return Ok(json_cached(StatusCode::OK, body, "private, no-store"));
    };

    let params = [SqlParam::Text(uid.clone())];
    let (owned, totals, listed_rows) = if include_ids {
        let (owned, totals, listed_rows) = tokio::join!(
            list_owned_collection(&firestore, &uid),
            db.query_json(LIVE_LISTINGS_SQL, &params),
            db.query_json(LIVE_LISTING_CARD_IDS_SQL, &params),
        );
        (owned, totals, Some(listed_rows))
    } else {
        let (owned, totals) = tokio::join!(
            list_owned_collection(&firestore, &uid),
            db.query_json(LIVE_LISTINGS_SQL, &params),
        );
        (owned, totals, None)
    };
    let owned = owned?;
    let mut body = match read_live_listings(&db, &uid, &owned, totals).await {
        Ok(live) => merge_live_listings(&owned, &live),
        Err(error) => {
            tracing::warn!(%error, "collection summary live listings failed");
            owned.to_summary_json()
        }
    };
    if include_ids {
        let listed_card_ids = match listed_rows {
            Some(Ok(rows)) => listed_card_ids_from_rows(&rows),
            Some(Err(error)) => {
                tracing::warn!(%error, "collection summary listed card ids failed");
                Vec::new()
            }
            None => Vec::new(),
        };
        attach_owned_card_ids(&mut body, &owned, &listed_card_ids);
        return Ok(etag_json_response(headers, body));
    }
    Ok(json_cached(StatusCode::OK, body, "private, no-store"))
}

/// First query's totals, then the linked-id query when a collection doc names one.
async fn read_live_listings(
    db: &MarketplaceDb,
    uid: &str,
    owned: &OwnedCollection,
    totals: std::result::Result<Vec<Json>, SqlError>,
) -> std::result::Result<LiveListings, SqlError> {
    let totals = totals?;
    let ids = owned.referenced_listing_ids();
    let linked = if ids.is_empty() {
        Vec::new()
    } else {
        db.query_json(
            LIVE_LISTINGS_LINKED_SQL,
            &[SqlParam::Text(uid.to_string()), SqlParam::TextArray(ids)],
        )
        .await?
    };
    Ok(live_listings_from_rows(&totals, &linked))
}

/// The Node error mapping: a 401 is always phrased the same way, and a 404 or
/// unexpected failure never leaks the underlying message.
pub fn collection_error(error: ApiError, removing: bool) -> Response {
    let status = error.status();
    let message = match status {
        StatusCode::UNAUTHORIZED => "Authentication required.".to_string(),
        StatusCode::NOT_FOUND => "Collection item not found.".to_string(),
        StatusCode::BAD_REQUEST => {
            let message = error.message().to_string();
            if message.is_empty() {
                "Invalid collection request.".to_string()
            } else {
                message
            }
        }
        _ => {
            if removing {
                "Could not remove the card.".to_string()
            } else {
                "Could not load collection.".to_string()
            }
        }
    };
    json_with_error_status(status, message)
}

fn json_with_error_status(status: StatusCode, message: String) -> Response {
    let status = if status.is_client_error() || status.is_server_error() {
        status
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    super::json_with_cors(status, json!({ "error": message }))
}

/// `POST /api/marketplace-collection?action=remove` error phrasing.
pub async fn marketplace_collection_remove_error(error: ApiError) -> Response {
    collection_error(error, true)
}
