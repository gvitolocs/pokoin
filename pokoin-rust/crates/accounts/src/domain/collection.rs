//! Shared Firestore ownership for the Pokoin collection — a port of
//! `api/_user_card_collection.js`.
//!
//! This is the one place that decides what a user owns. It is public so the
//! scan/listing workers can reuse the same ownership writes instead of
//! duplicating them (the commerce worker already reads the same semantics for
//! paid sales).
//!
//! Invariants preserved from Node:
//! * Documents are deterministic for scan items: `scan:{scan_item_id}`.
//! * Scan ownership is `set`/merge with an **absolute** quantity, never
//!   `increment`, so a retry cannot double-count.
//! * An existing scan ownership doc keeps its quantity — sales and corrections
//!   may have changed it.
//! * NFT rows are never removed here and never decremented for a paid sale.
//! * A doc owned by someone else answers 404, so item ids never leak.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{json, Map, Value as Json};

use crate::error::{ApiError, Result};
use crate::firestore::{DocData, Document, Firestore, Query, Value};

pub const COLLECTION: &str = "user_card_collections";
pub const SOURCE_SCAN: &str = "pokoin_scan_batch";
pub const SOURCE_IMPORT: &str = "pokoin_collection_import";

/// Live listing totals for one seller: row count, copies, and listed PKN.
pub const LIVE_LISTINGS_SQL: &str = "\
select count(*)::bigint as listings, \
       coalesce(sum(quantity_available), 0)::bigint as copies, \
       coalesce(floor(sum(price_pkn * quantity_available)), 0)::bigint as listed_pkn \
from public.marketplace_user_listings \
where seller_uid = $1 and status in ('active', 'paused') and quantity_available > 0";

/// Live listings whose id a collection doc names (`listingId` / `sourceListingId`).
pub const LIVE_LISTINGS_LINKED_SQL: &str = "\
select id::text as id, quantity_available::bigint as quantity \
from public.marketplace_user_listings \
where seller_uid = $1 and status in ('active', 'paused') and quantity_available > 0 \
  and id::text = any($2)";

/// Distinct card ids with at least one active or paused listing copy for one seller.
pub const LIVE_LISTING_CARD_IDS_SQL: &str = "\
select card_id, \
       coalesce(sum(quantity_available), 0)::bigint as copies \
from public.marketplace_user_listings \
where seller_uid = $1 \
  and status in ('active', 'paused') \
  and quantity_available > 0 \
  and coalesce(btrim(card_id), '') <> '' \
group by card_id";

/// `scanOwnershipDocId`: `{id}` or `scan:{id}`.
pub fn scan_ownership_doc_id(scan_item_id: &str) -> Result<String> {
    let id = scan_item_id.trim();
    if id.is_empty() {
        return Err(ApiError::internal("scan ownership requires a scan item id"));
    }
    Ok(if id.starts_with("scan:") {
        id.to_string()
    } else {
        format!("scan:{id}")
    })
}

/// `isNftRow`: any of the three NFT markers.
pub fn is_nft_row(fields: &Map<String, Json>) -> bool {
    let marker = |key: &str, expected: &str| {
        fields
            .get(key)
            .and_then(Json::as_str)
            .map(|value| value == expected)
            .unwrap_or(false)
    };
    marker("ownershipType", "nft")
        || marker("fulfillmentMode", "nft_only")
        || marker("nftStatus", "owned")
}

/// Firestore Timestamp | ISO string -> ISO string (or null), so clients can keep
/// sorting holdings by `updatedAt` / `createdAt`.
pub fn iso_timestamp(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::Timestamp(timestamp) => {
            Some(timestamp.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        }
        Value::String(text) => chrono::DateTime::parse_from_rfc3339(text)
            .ok()
            .map(|parsed| {
                parsed
                    .with_timezone(&chrono::Utc)
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            }),
        Value::Integer(millis) => chrono::DateTime::from_timestamp_millis(*millis)
            .map(|parsed| parsed.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
        Value::Double(millis) => chrono::DateTime::from_timestamp_millis(*millis as i64)
            .map(|parsed| parsed.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
        _ => None,
    }
}

/// `String(row.x || '')` over a **typed** Firestore document.
fn doc_string(document: &Document, key: &str) -> String {
    document.get_str(key)
}

fn doc_bool(document: &Document, key: &str) -> bool {
    document.get_bool(key).unwrap_or(false)
}

fn doc_number(document: &Document, key: &str) -> f64 {
    document
        .get(key)
        .and_then(|value| value.as_f64())
        .unwrap_or(0.0)
}

fn doc_nullable(document: &Document, key: &str) -> Json {
    match document.get(key) {
        Some(Value::String(value)) => Json::String(value),
        Some(Value::Integer(value)) => Json::Number(value.into()),
        Some(Value::Double(value)) => serde_json::Number::from_f64(value)
            .map(Json::Number)
            .unwrap_or(Json::Null),
        _ => Json::Null,
    }
}

/// Largest trade/asking price a collection holding may carry, in PKN.
pub const TRADE_PRICE_MAX: f64 = 100_000_000.0;

/// A stored PKN amount as clean JSON: two decimals, and an integer when
/// integral so the wire form matches the rest of the Pokoin PKN conventions.
fn pkn_price_json(value: f64) -> Json {
    let value = (value * 100.0).round() / 100.0;
    if value.fract() == 0.0 && value.abs() < 9.0e15 {
        json!(value as i64)
    } else {
        serde_json::Number::from_f64(value)
            .map(Json::Number)
            .unwrap_or(Json::Null)
    }
}

/// The owner's trade/asking price on a collection doc: `pricePkn`, falling back
/// to the older `tradeValuePkn` while the field is absent. Null when the price
/// is missing, null, zero, negative or not finite — a price is never `0`.
pub fn price_pkn_json(document: &Document) -> Json {
    let key = if document.get("pricePkn").is_some() {
        "pricePkn"
    } else {
        "tradeValuePkn"
    };
    match document.get(key).and_then(|value| value.as_f64()) {
        Some(value) if value.is_finite() && value > 0.0 => pkn_price_json(value),
        _ => Json::Null,
    }
}

/// A requested trade price, validated and rounded to two decimals.
#[allow(clippy::result_large_err)]
fn normalize_trade_price(value: f64) -> Result<f64> {
    if !value.is_finite() || value <= 0.0 || value > TRADE_PRICE_MAX {
        return Err(ApiError::bad_request(
            "Trade price must be a positive amount.",
        ));
    }
    Ok((value * 100.0).round() / 100.0)
}

/// `isNftRow` over a typed Firestore document.
pub fn is_nft_document(document: &Document) -> bool {
    let marker = |key: &str, expected: &str| document.get_str(key) == expected;
    marker("ownershipType", "nft")
        || marker("fulfillmentMode", "nft_only")
        || marker("nftStatus", "owned")
}

/// `publicCollectionItem(doc)` — the exact public shape.
pub fn public_collection_item(id: &str, document: &Document) -> Json {
    let card_name = doc_string(document, "cardName");
    let card_name_source = if card_name.is_empty() {
        doc_string(document, "name")
    } else {
        card_name
    };
    let raw_card_id = doc_string(document, "cardId");
    let raw_blueprint_id = doc_string(document, "blueprintId");
    let card_id = if raw_card_id.is_empty() {
        raw_blueprint_id.clone()
    } else {
        raw_card_id
    };
    let blueprint_id = if raw_blueprint_id.is_empty() {
        doc_string(document, "cardId")
    } else {
        raw_blueprint_id
    };
    // Node emitted a JS number, so integral quantities must serialize as `3`,
    // not `3.0`.
    let quantity = doc_number(document, "quantity").max(0.0);
    let quantity_json = if quantity.fract() == 0.0 && quantity.abs() < 9.0e15 {
        json!(quantity as i64)
    } else {
        json!(quantity)
    };
    json!({
        "id": id,
        "uid": doc_string(document, "uid"),
        "cardId": card_id,
        "blueprintId": blueprint_id,
        "quantity": quantity_json,
        "condition": doc_string(document, "condition"),
        "language": doc_string(document, "language"),
        "firstEdition": doc_bool(document, "firstEdition"),
        "holo": doc_bool(document, "holo"),
        "reverse": doc_bool(document, "reverse"),
        "graded": doc_bool(document, "graded"),
        "gradingCompany": doc_nullable(document, "gradingCompany"),
        "grade": doc_nullable(document, "grade"),
        "certificationId": doc_nullable(document, "certificationId"),
        "cardName": card_name_source,
        "name": card_name_source,
        "cardImageUrl": doc_string(document, "cardImageUrl"),
        "setName": doc_string(document, "setName"),
        "collectorNumber": doc_string(document, "collectorNumber"),
        "ownershipType": doc_string(document, "ownershipType"),
        "nftStatus": doc_string(document, "nftStatus"),
        "fulfillmentMode": doc_string(document, "fulfillmentMode"),
        "physicalShippingStatus": doc_string(document, "physicalShippingStatus"),
        "physicalShippingRequestId": doc_string(document, "physicalShippingRequestId"),
        "source": doc_string(document, "source"),
        "sourceOrderId": doc_string(document, "sourceOrderId"),
        "sourceListingId": doc_string(document, "sourceListingId"),
        "listingId": doc_nullable(document, "listingId"),
        "pricePkn": price_pkn_json(document),
        "forTrade": doc_bool(document, "forTrade"),
        "createdAt": document.get("createdAt").as_ref().and_then(iso_timestamp),
        "updatedAt": document.get("updatedAt").as_ref().and_then(iso_timestamp),
    })
}

/// One collection doc, kept so the summary can avoid counting a live listing twice
/// and expose the canonical owned card-id index.
#[derive(Debug, Clone)]
struct OwnedDoc {
    quantity: i64,
    nft: bool,
    listing_ids: Vec<String>,
    card_ids: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct OwnedCollection {
    pub uid: String,
    pub items: Vec<Json>,
    pub cards_owned: i64,
    pub item_count: i64,
    pub physical_items: i64,
    pub nft_items: i64,
    pub physical_owned: i64,
    pub nft_owned: i64,
    docs: Vec<OwnedDoc>,
}

/// Live `marketplace_user_listings` totals for the summary merge.
///
/// `linked` holds only live listings whose id a collection doc references,
/// mapped to that row's `quantity_available`.
#[derive(Debug, Clone, Default)]
pub struct LiveListings {
    pub listings: i64,
    pub copies: i64,
    pub listed_pkn: i64,
    pub linked: HashMap<String, i64>,
}

impl OwnedCollection {
    /// The `/api/marketplace-collection` body.
    pub fn to_json(&self) -> Json {
        json!({
            "uid": self.uid,
            "items": self.items,
            "cardsOwned": self.cards_owned,
            "itemCount": self.item_count,
            "physicalItems": self.physical_items,
            "nftItems": self.nft_items,
        })
    }

    /// The `?limit=N` body: the first `limit` items in collection order, with
    /// the whole collection's totals.
    pub fn first_page_json(&self, limit: usize) -> Json {
        json!({
            "uid": self.uid,
            "items": self.items.iter().take(limit).collect::<Vec<_>>(),
            "cardsOwned": self.cards_owned,
            "itemCount": self.item_count,
            "physicalItems": self.physical_items,
            "nftItems": self.nft_items,
            "limit": limit,
        })
    }

    /// Summary when live listings are unknown: the collection sum, plus
    /// `collectionOwned` and `"listed": null`.
    pub fn to_summary_json(&self) -> Json {
        self.summary_json(
            self.cards_owned,
            self.physical_owned,
            self.nft_owned,
            Json::Null,
        )
    }

    /// Listing ids named on collection docs. Empty when the linked-id query can be skipped.
    pub fn referenced_listing_ids(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        for doc in &self.docs {
            for id in &doc.listing_ids {
                if seen.insert(id.clone()) {
                    ids.push(id.clone());
                }
            }
        }
        ids
    }

    /// Sorted, deduplicated card ids held in `user_card_collections` with positive quantity.
    pub fn collection_card_ids(&self) -> Vec<String> {
        let mut ids = BTreeSet::new();
        for doc in &self.docs {
            if doc.quantity <= 0 {
                continue;
            }
            for id in &doc.card_ids {
                if !id.is_empty() {
                    ids.insert(id.clone());
                }
            }
        }
        ids.into_iter().collect()
    }

    fn summary_json(
        &self,
        cards_owned: i64,
        physical_owned: i64,
        nft_owned: i64,
        listed: Json,
    ) -> Json {
        json!({
            "uid": self.uid,
            "cardsOwned": cards_owned,
            "items": self.item_count,
            "physicalItems": self.physical_items,
            "nftItems": self.nft_items,
            "physicalOwned": physical_owned,
            "nftOwned": nft_owned,
            "collectionOwned": self.cards_owned,
            "listed": listed,
        })
    }
}

/// `listingId` and `sourceListingId`, trimmed, with empties dropped.
fn linked_listing_ids(document: &Document) -> Vec<String> {
    let mut ids = Vec::new();
    for key in ["listingId", "sourceListingId"] {
        let id = doc_string(document, key).trim().to_string();
        if id.is_empty() || ids.iter().any(|existing| existing == &id) {
            continue;
        }
        ids.push(id);
    }
    ids
}

/// `cardId` and `blueprintId`, trimmed, with empties dropped.
fn doc_card_ids(document: &Document) -> Vec<String> {
    let mut ids = Vec::new();
    for key in ["cardId", "blueprintId"] {
        let id = doc_string(document, key).trim().to_string();
        if id.is_empty() || ids.iter().any(|existing| existing == &id) {
            continue;
        }
        ids.push(id);
    }
    ids
}

/// Distinct card ids from `LIVE_LISTING_CARD_IDS_SQL` rows with positive copies.
pub fn listed_card_ids_from_rows(rows: &[Json]) -> Vec<String> {
    let mut ids = BTreeSet::new();
    for row in rows {
        if json_i64(row.get("copies")) <= 0 {
            continue;
        }
        let id = json_id(row.get("card_id"));
        if !id.is_empty() {
            ids.insert(id);
        }
    }
    ids.into_iter().collect()
}

/// Attach `ownedCardIds` (union), `collectionCardIds`, and `listedCardIds` to a
/// summary response body when the caller asks for `?ids=1`.
pub fn attach_owned_card_ids(
    body: &mut Json,
    collection: &OwnedCollection,
    listed_card_ids: &[String],
) {
    let collection_ids = collection.collection_card_ids();
    let mut owned = BTreeSet::new();
    for id in &collection_ids {
        owned.insert(id.clone());
    }
    let mut listed = BTreeSet::new();
    for id in listed_card_ids {
        let trimmed = id.trim();
        if !trimmed.is_empty() {
            listed.insert(trimmed.to_string());
            owned.insert(trimmed.to_string());
        }
    }
    if let Some(map) = body.as_object_mut() {
        map.insert(
            "ownedCardIds".to_string(),
            json!(owned.into_iter().collect::<Vec<_>>()),
        );
        map.insert("collectionCardIds".to_string(), json!(collection_ids));
        map.insert(
            "listedCardIds".to_string(),
            json!(listed.into_iter().collect::<Vec<_>>()),
        );
    }
}

/// Summary body once live listings are known.
///
/// A collection doc is linked when `listingId` or `sourceListingId` is the
/// `id::text` of one of this seller's live listings. Linked copies are counted
/// through the listing; a listing named by several docs counts once.
pub fn merge_live_listings(collection: &OwnedCollection, live: &LiveListings) -> Json {
    let mut unlinked_physical = 0i64;
    let mut unlinked_nft = 0i64;
    let mut nft_listing_ids = HashSet::new();
    for doc in &collection.docs {
        let mut linked = false;
        for id in &doc.listing_ids {
            if !live.linked.contains_key(id) {
                continue;
            }
            linked = true;
            if doc.nft {
                nft_listing_ids.insert(id.clone());
            }
        }
        if linked {
            continue;
        }
        if doc.nft {
            unlinked_nft += doc.quantity;
        } else {
            unlinked_physical += doc.quantity;
        }
    }
    let nft_copies = nft_listing_ids
        .iter()
        .map(|id| live.linked.get(id).copied().unwrap_or(0))
        .sum::<i64>();
    let cards_owned = live.copies + unlinked_physical + unlinked_nft;
    let nft_owned = unlinked_nft + nft_copies;
    let physical_owned = unlinked_physical + live.copies - nft_copies;
    collection.summary_json(
        cards_owned,
        physical_owned,
        nft_owned,
        json!({
            "listings": live.listings,
            "copies": live.copies,
            "listedPkn": live.listed_pkn,
        }),
    )
}

/// Totals and per-listing quantities from `query_json`.
///
/// BIGINT comes back as a JSON number; NUMERIC text and integer strings are
/// accepted too. Fractional values floor.
pub fn live_listings_from_rows(totals: &[Json], linked_rows: &[Json]) -> LiveListings {
    let totals = totals.first();
    let mut linked = HashMap::new();
    for row in linked_rows {
        let id = json_id(row.get("id"));
        if id.is_empty() {
            continue;
        }
        linked.insert(id, json_i64(row.get("quantity")));
    }
    LiveListings {
        listings: json_i64(totals.and_then(|row| row.get("listings"))),
        copies: json_i64(totals.and_then(|row| row.get("copies"))),
        listed_pkn: json_i64(totals.and_then(|row| row.get("listed_pkn"))),
        linked,
    }
}

fn json_i64(value: Option<&Json>) -> i64 {
    let Some(value) = value else {
        return 0;
    };
    if let Some(number) = value.as_i64() {
        return number;
    }
    if let Some(number) = value.as_u64().and_then(|number| i64::try_from(number).ok()) {
        return number;
    }
    if let Some(number) = value.as_f64() {
        return floor_f64(number);
    }
    let Some(text) = value
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    else {
        return 0;
    };
    if let Ok(number) = text.parse::<i64>() {
        return number;
    }
    text.parse::<f64>().map(floor_f64).unwrap_or(0)
}

fn floor_f64(number: f64) -> i64 {
    if number.is_finite() {
        number.floor() as i64
    } else {
        0
    }
}

fn json_id(value: Option<&Json>) -> String {
    match value {
        Some(Json::String(text)) => text.trim().to_string(),
        Some(Json::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// `listOwnedCollection` — admin read, `uid` must come from a verified bearer.
pub async fn list_owned_collection(firestore: &Firestore, uid: &str) -> Result<OwnedCollection> {
    let owner = uid.trim();
    if owner.is_empty() {
        return Err(ApiError::unauthorized("Authentication required."));
    }

    let query = Query::collection(COLLECTION).where_eq("uid", owner.to_string());
    let documents = firestore.run_query(&query).await?;

    let mut result = OwnedCollection {
        uid: owner.to_string(),
        ..Default::default()
    };
    for document in documents {
        // Defense in depth: never return another owner's doc even if a query drifts.
        if document.get_str("uid") != owner {
            continue;
        }
        let item = public_collection_item(&document.id(), &document);
        let quantity = item
            .get("quantity")
            .and_then(Json::as_i64)
            .unwrap_or(0)
            .max(0);
        let nft = is_nft_document(&document);
        result.cards_owned += quantity;
        if nft {
            result.nft_items += 1;
            result.nft_owned += quantity;
        } else {
            result.physical_items += 1;
            result.physical_owned += quantity;
        }
        result.docs.push(OwnedDoc {
            quantity,
            nft,
            listing_ids: linked_listing_ids(&document),
            card_ids: doc_card_ids(&document),
        });
        result.items.push(item);
    }
    result.item_count = result.items.len() as i64;

    result.items.sort_by(|a, b| {
        let name = |item: &Json| {
            let card_name = item.get("cardName").and_then(Json::as_str).unwrap_or("");
            if card_name.is_empty() {
                item.get("cardId")
                    .and_then(Json::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase()
            } else {
                card_name.to_ascii_lowercase()
            }
        };
        let an = name(a);
        let bn = name(b);
        if an != bn {
            return an.cmp(&bn);
        }
        let id = |item: &Json| {
            item.get("id")
                .and_then(Json::as_str)
                .unwrap_or("")
                .to_string()
        };
        id(a).cmp(&id(b))
    });

    Ok(result)
}

/// `summarizeOwnedCollection`.
pub async fn summarize_owned_collection(
    firestore: &Firestore,
    uid: &str,
) -> Result<OwnedCollection> {
    list_owned_collection(firestore, uid).await
}

/// `removeOwnedCollectionItem` — the collection red-cross. One copy by default;
/// the doc is deleted at zero quantity. NFT rows are refused.
pub async fn remove_owned_collection_item(
    firestore: &Firestore,
    uid: &str,
    item_id: &str,
    quantity: Option<f64>,
) -> Result<Json> {
    let owner = uid.trim();
    if owner.is_empty() {
        return Err(ApiError::unauthorized("Authentication required."));
    }
    let id = item_id.trim();
    if id.is_empty() {
        return Err(ApiError::bad_request("Collection item id is required."));
    }
    let remove = quantity
        .filter(|value| value.is_finite())
        .map(|value| value.floor() as i64)
        .unwrap_or(1)
        .max(1);

    let reference = firestore.doc(format!("{COLLECTION}/{id}"));
    let document = reference
        .get()
        .await?
        .ok_or_else(|| ApiError::not_found("Collection item not found."))?;
    if document.get_str("uid") != owner {
        // Not the owner: behave exactly like a missing document.
        return Err(ApiError::not_found("Collection item not found."));
    }
    if is_nft_document(&document) {
        return Err(ApiError::bad_request(
            "NFT holdings cannot be removed from the collection.",
        ));
    }

    let current = document
        .get("quantity")
        .and_then(|value| value.as_f64())
        .unwrap_or(0.0)
        .max(0.0) as i64;
    let next = (current - remove).max(0);
    if next <= 0 {
        reference.delete().await?;
        return Ok(json!({
            "ok": true,
            "deleted": true,
            "itemId": id,
            "before": current,
            "after": 0,
        }));
    }
    reference
        .set(
            DocData::new()
                .int("quantity", next)
                .server_timestamp("updatedAt"),
            true,
        )
        .await?;
    Ok(json!({
        "ok": true,
        "deleted": false,
        "itemId": id,
        "before": current,
        "after": next,
    }))
}

/// `setOwnedCollectionTrade`.
pub async fn set_owned_collection_trade(
    firestore: &Firestore,
    uid: &str,
    item_id: &str,
    for_trade: bool,
) -> Result<Json> {
    let owner = uid.trim();
    if owner.is_empty() {
        return Err(ApiError::unauthorized("Authentication required."));
    }
    let id = item_id.trim();
    if id.is_empty() {
        return Err(ApiError::bad_request("Collection item id is required."));
    }
    let reference = firestore.doc(format!("{COLLECTION}/{id}"));
    let document = reference.get().await?;
    let Some(document) = document else {
        return Err(ApiError::not_found("Collection item not found."));
    };
    if document.get_str("uid") != owner {
        return Err(ApiError::not_found("Collection item not found."));
    }
    if is_nft_document(&document) {
        return Err(ApiError::bad_request(
            "NFT holdings are not listed for trade.",
        ));
    }
    reference
        .set(
            DocData::new()
                .bool("forTrade", for_trade)
                .server_timestamp("updatedAt"),
            true,
        )
        .await?;
    Ok(json!({ "ok": true, "itemId": id, "forTrade": for_trade }))
}

/// `POST /api/marketplace-collection?action=update`: store or clear the owner's
/// personal trade/asking price on a held item, and optionally flip `forTrade`.
///
/// `price_pkn` tells omitted (`None`) apart from an explicit clear (`Some(None)`,
/// which a zero amount also means). A priced collection item stays strictly NOT
/// for sale: this never writes `marketplace_user_listings` or any CardTrader
/// state, so an ask never turns into a listing.
#[allow(clippy::result_large_err)]
pub async fn update_owned_collection_item(
    firestore: &Firestore,
    uid: &str,
    item_id: &str,
    price_pkn: Option<Option<f64>>,
    for_trade: Option<bool>,
) -> Result<Json> {
    let owner = uid.trim();
    if owner.is_empty() {
        return Err(ApiError::unauthorized("Authentication required."));
    }
    let id = item_id.trim();
    if id.is_empty() {
        return Err(ApiError::bad_request("Collection item id is required."));
    }
    if price_pkn.is_none() && for_trade.is_none() {
        return Err(ApiError::bad_request(
            "Nothing to update on this collection item.",
        ));
    }

    let reference = firestore.doc(format!("{COLLECTION}/{id}"));
    let document = reference.get().await?;
    let Some(document) = document else {
        return Err(ApiError::not_found("Collection item not found."));
    };
    if document.get_str("uid") != owner {
        // Not the owner: behave exactly like a missing document.
        return Err(ApiError::not_found("Collection item not found."));
    }
    if for_trade == Some(true) && is_nft_document(&document) {
        return Err(ApiError::bad_request(
            "NFT holdings are not listed for trade.",
        ));
    }

    let mut data = DocData::new();
    let price = match price_pkn {
        // A zero amount is the seller clearing the ask, not an invalid price.
        Some(Some(0.0)) => {
            data = data.set("pricePkn", Value::Null);
            Json::Null
        }
        Some(Some(value)) => {
            let normalized = normalize_trade_price(value)?;
            data = data.set(
                "pricePkn",
                if normalized.fract() == 0.0 {
                    Value::Integer(normalized as i64)
                } else {
                    Value::Double(normalized)
                },
            );
            pkn_price_json(normalized)
        }
        Some(None) => {
            data = data.set("pricePkn", Value::Null);
            Json::Null
        }
        // Untouched: the stored price is the answer.
        None => price_pkn_json(&document),
    };
    let trade = for_trade.unwrap_or_else(|| doc_bool(&document, "forTrade"));
    if let Some(value) = for_trade {
        data = data.bool("forTrade", value);
    }
    reference
        .set(data.server_timestamp("updatedAt"), true)
        .await?;
    Ok(json!({
        "ok": true,
        "itemId": id,
        "pricePkn": price,
        "forTrade": trade,
    }))
}

/// `physicalPayloadFromScanRow` result: deterministic doc id + payload.
pub struct ScanOwnershipPayload {
    pub doc_id: String,
    pub data: DocData,
    pub quantity: i64,
}

/// `physicalPayloadFromScanRow` — absolute quantity, `sourceListingId = docId`.
pub fn physical_payload_from_scan_row(
    uid: &str,
    row: &Map<String, Json>,
    batch_id: &str,
    listing_id: Option<&str>,
    existing: bool,
) -> Result<ScanOwnershipPayload> {
    let row_id = raw_string(row, "id");
    let doc_id = scan_ownership_doc_id(&row_id)?;
    let foil_state = raw_string(row, "foil_state").to_ascii_lowercase();
    let holo = foil_state == "holo";
    let reverse =
        foil_state == "reverse" || row.get("reverse").and_then(Json::as_bool).unwrap_or(false);

    let quantity = raw_number(row, "quantity").max(1.0) as i64;
    let row_game_raw = [
        raw_string(row, "game"),
        row.get("defaults_snapshot")
            .and_then(|v| v.get("game"))
            .and_then(Json::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        row.get("recognition")
            .and_then(|v| v.get("game"))
            .and_then(Json::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
    ]
    .into_iter()
    .find(|g| !g.is_empty())
    .unwrap_or_else(|| "pokemon".to_string());
    let row_game = crate::domain::marketplace_game::normalize_game(&row_game_raw);
    let default_set_name = crate::domain::marketplace_game::ingest_game_config(&row_game)
        .map(|g| g.display_name)
        .unwrap_or("Pokemon");
    let mut data = DocData::new()
        .string("uid", uid.to_string())
        .string("game", row_game.clone())
        .string("marketplaceGame", row_game)
        .string("cardId", raw_string(row, "card_id"))
        .string("blueprintId", raw_string(row, "card_id"))
        .int("quantity", quantity)
        .string("condition", non_empty(&raw_string(row, "condition"), "NM"))
        .string("language", non_empty(&raw_string(row, "language"), "EN"))
        .bool(
            "firstEdition",
            row.get("first_edition")
                .and_then(Json::as_bool)
                .unwrap_or(false),
        )
        .bool("holo", holo)
        .bool("reverse", reverse)
        .bool(
            "graded",
            row.get("graded").and_then(Json::as_bool).unwrap_or(false),
        )
        .optional_string("gradingCompany", nullable(row, "grading_company"))
        .optional_string("grade", nullable(row, "grade"))
        .optional_string("certificationId", nullable(row, "certification_id"))
        .string(
            "cardName",
            non_empty(&raw_string(row, "card_name"), &raw_string(row, "card_id")),
        )
        .string("cardImageUrl", raw_string(row, "image_url"))
        .string(
            "setName",
            non_empty(&raw_string(row, "set_name"), default_set_name),
        )
        .string("collectorNumber", raw_string(row, "collector_number"))
        .string("ownershipType", "physical")
        .string("nftStatus", "")
        .string("fulfillmentMode", "physical")
        .string("physicalShippingStatus", "")
        .string("physicalShippingRequestId", "")
        .string("source", SOURCE_SCAN)
        .string("sourceOrderId", "")
        .string("sourceListingId", doc_id.clone())
        .string("sourceScanBatchId", batch_id.to_string())
        .string("sourceScanItemId", row_id)
        .optional_string("listingId", listing_id.map(str::to_string))
        .server_timestamp("updatedAt");
    if !existing {
        data = data.server_timestamp("createdAt");
    }
    Ok(ScanOwnershipPayload {
        doc_id,
        data,
        quantity,
    })
}

fn raw_string(row: &Map<String, Json>, key: &str) -> String {
    row.get(key)
        .and_then(Json::as_str)
        .unwrap_or("")
        .to_string()
}

fn raw_number(row: &Map<String, Json>, key: &str) -> f64 {
    row.get(key).and_then(Json::as_f64).unwrap_or(0.0)
}

fn non_empty(value: &str, fallback: &str) -> String {
    if value.is_empty() {
        fallback.to_string()
    } else {
        value.to_string()
    }
}

fn nullable(row: &Map<String, Json>, key: &str) -> Option<String> {
    row.get(key).and_then(Json::as_str).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::firestore::{FieldValue, Value};
    use serde_json::json;

    #[test]
    fn physical_payload_preserves_satellite_game_and_set_fallback() {
        let row = json!({
            "id": "row-1",
            "card_id": "99999",
            "card_name": "Jinx",
            "quantity": 2,
            "condition": "NM",
            "language": "EN",
            "defaults_snapshot": { "game": "riftbound" }
        });
        let payload = physical_payload_from_scan_row(
            "uid-1",
            row.as_object().unwrap(),
            "batch-1",
            None,
            false,
        )
        .expect("payload");
        let str_field = |k: &str| match payload.data.fields.get(k) {
            Some(FieldValue::Value(Value::String(s))) => s.clone(),
            _ => String::new(),
        };
        assert_eq!(str_field("game"), "riftbound");
        assert_eq!(str_field("marketplaceGame"), "riftbound");
        assert_eq!(str_field("setName"), "Riftbound | League of Legends");
    }

    fn collection_doc(fields: Json) -> Document {
        serde_json::from_value(json!({
            "name": format!("projects/p/databases/(default)/documents/{COLLECTION}/scan:1"),
            "fields": fields,
        }))
        .expect("document")
    }

    #[test]
    fn price_pkn_json_reads_the_stored_trade_price() {
        let null = Json::Null;
        assert_eq!(price_pkn_json(&collection_doc(json!({}))), null);
        assert_eq!(
            price_pkn_json(&collection_doc(
                json!({ "pricePkn": { "nullValue": null } })
            )),
            null
        );
        assert_eq!(
            price_pkn_json(&collection_doc(
                json!({ "pricePkn": { "integerValue": "250" } })
            )),
            json!(250)
        );
        assert_eq!(
            price_pkn_json(&collection_doc(
                json!({ "pricePkn": { "doubleValue": 12.345 } })
            )),
            json!(12.35)
        );
        // Zero, negative and non-finite amounts are never a price.
        for stored in [
            json!({ "pricePkn": { "doubleValue": 0.0 } }),
            json!({ "pricePkn": { "doubleValue": -4.0 } }),
            json!({ "pricePkn": { "stringValue": "abc" } }),
        ] {
            assert_eq!(price_pkn_json(&collection_doc(stored)), null);
        }
        // The older field is the fallback while `pricePkn` is absent, but an
        // explicit null `pricePkn` wins over a stale trade value.
        assert_eq!(
            price_pkn_json(&collection_doc(
                json!({ "tradeValuePkn": { "integerValue": "90" } })
            )),
            json!(90)
        );
        assert_eq!(
            price_pkn_json(&collection_doc(json!({
                "pricePkn": { "nullValue": null },
                "tradeValuePkn": { "integerValue": "90" },
            }))),
            null
        );
    }

    #[test]
    fn public_collection_item_exposes_the_trade_price() {
        let document = collection_doc(json!({
            "uid": { "stringValue": "user-1" },
            "cardName": { "stringValue": "Pikachu" },
            "pricePkn": { "doubleValue": 250.5 },
            "forTrade": { "booleanValue": true },
        }));
        let item = public_collection_item("scan:1", &document);
        assert_eq!(item["pricePkn"], json!(250.5));
        assert_eq!(item["forTrade"], json!(true));
        let bare = public_collection_item("scan:1", &collection_doc(json!({})));
        assert_eq!(bare["pricePkn"], Json::Null);
    }

    #[test]
    fn normalize_trade_price_rejects_a_non_positive_or_oversized_amount() {
        assert_eq!(normalize_trade_price(250.0).unwrap(), 250.0);
        assert_eq!(normalize_trade_price(12.345).unwrap(), 12.35);
        assert_eq!(normalize_trade_price(12.344).unwrap(), 12.34);
        assert_eq!(
            normalize_trade_price(TRADE_PRICE_MAX).unwrap(),
            TRADE_PRICE_MAX
        );
        for rejected in [
            0.0,
            -1.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            TRADE_PRICE_MAX + 1.0,
        ] {
            let error = normalize_trade_price(rejected).expect_err("rejected price");
            assert_eq!(error.status(), axum::http::StatusCode::BAD_REQUEST);
            assert_eq!(error.message(), "Trade price must be a positive amount.");
        }
    }

    #[test]
    fn owned_card_ids_unions_collection_and_listings_and_skips_zero_quantity() {
        let mut owned = OwnedCollection {
            uid: "user-1".to_string(),
            ..Default::default()
        };
        owned.docs.push(OwnedDoc {
            quantity: 2,
            nft: false,
            listing_ids: Vec::new(),
            card_ids: vec!["665868".to_string(), "332934".to_string()],
        });
        owned.docs.push(OwnedDoc {
            quantity: 0,
            nft: false,
            listing_ids: Vec::new(),
            card_ids: vec!["999999".to_string()],
        });
        owned.docs.push(OwnedDoc {
            quantity: 1,
            nft: true,
            listing_ids: Vec::new(),
            card_ids: vec!["548832".to_string()],
        });

        let listed = listed_card_ids_from_rows(&[
            json!({ "card_id": "548832", "copies": 1 }),
            json!({ "card_id": "703382", "copies": 3 }),
            json!({ "card_id": "888888", "copies": 0 }),
            json!({ "card_id": "   ", "copies": 2 }),
        ]);
        assert_eq!(listed, vec!["548832".to_string(), "703382".to_string()]);

        let mut summary = owned.to_summary_json();
        attach_owned_card_ids(&mut summary, &owned, &listed);
        assert_eq!(
            summary["collectionCardIds"],
            json!(["332934", "548832", "665868"])
        );
        assert_eq!(summary["listedCardIds"], json!(["548832", "703382"]));
        assert_eq!(
            summary["ownedCardIds"],
            json!(["332934", "548832", "665868", "703382"])
        );
    }
}
