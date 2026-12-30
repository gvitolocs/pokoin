//! Public seller shop and seller settings (ship-from country, PKN policy,
//! Stripe Connect readiness).

use std::collections::HashMap;

use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::Json;
use serde_json::{json, Value};
use sqlx::Row;

use super::{private_json, text_field};
use crate::domain::country::{normalize_country, ship_from_country_from_request};
use crate::error::ApiError;
use crate::state::{AuthedUser, DomainState};
use crate::store;
use pokoin_api_common::compact::{encode as compact_encode, Wanted, C1_CONTENT_TYPE, C1_FORMAT_HEADER};
use pokoin_api_common::pg::{number_f64, number_i64};

const PAGE_DEFAULT: i64 = 60;
/// The columns a shop row is built from. The book reads exactly these: a
/// `select *` of ten thousand listings also carried comments, photos and
/// source metadata nobody shows in a shop.
const BOOK_COLUMNS: &str = "id, card_id, seller_country, marketplace_game, condition, language, \
     price_pkn, quantity_available, signed, reverse, first_edition, altered, foil_state, \
     variant_state, sealed, graded, shipping_available, card_name, card_image_url, set_name, \
     collector_number, status, created_at, updated_at";

pub(super) fn clean_username(value: &str) -> String {
    value
        .trim()
        .trim_start_matches('@')
        .to_lowercase()
        .chars()
        .take(64)
        .collect()
}

fn clean_limit(value: Option<&String>) -> i64 {
    match value.and_then(|value| value.parse::<f64>().ok()) {
        Some(number) if number.is_finite() => (number.trunc() as i64).clamp(1, 200),
        _ => PAGE_DEFAULT,
    }
}

fn clean_offset(value: Option<&String>) -> i64 {
    match value.and_then(|value| value.parse::<f64>().ok()) {
        Some(number) if number.is_finite() && number > 0.0 => {
            (number.trunc() as i64).min(50_000)
        }
        _ => 0,
    }
}

fn truthy_flag(value: Option<&String>) -> bool {
    matches!(
        value.map(|value| value.trim().to_ascii_lowercase()).as_deref(),
        Some("1") | Some("true") | Some("yes") | Some("on")
    )
}

/// `conditionSql`: Pokoin chips → stored short codes.
fn condition_codes(code: &str) -> Option<Vec<&'static str>> {
    let raw = code.trim().to_ascii_uppercase();
    let codes: &[&str] = match raw.as_str() {
        "NM" | "M" => &["NM", "M"],
        "SP" | "LP" => &["SP", "LP"],
        "MP" => &["MP"],
        "PL" | "HP" => &["PL", "HP"],
        "POOR" | "PO" | "D" | "DMG" => &["PO", "POOR", "D", "DMG"],
        _ => return None,
    };
    Some(codes.to_vec())
}

fn sort_sql(sort: Option<&String>) -> &'static str {
    match sort.map(|value| value.to_ascii_lowercase()).as_deref() {
        Some("price-desc") => "price_pkn desc nulls last, updated_at desc, created_at desc",
        Some("qty") => "quantity_available desc nulls last, price_pkn asc, updated_at desc",
        Some("name") => "lower(coalesce(card_name, '')) asc, price_pkn asc",
        _ => "price_pkn asc nulls last, updated_at desc, created_at desc",
    }
}

/// Pokémon Singles, matching CardTrader category 73.
/// `catalogRarityExpr`: the printed rarity for a Pokémon candidate.
///
/// The stored column is "Card" for almost every single; the real label is the
/// collector-line prefix, otherwise CardTrader `fixed_properties.pokemon_rarity`.
pub fn catalog_rarity_expr(alias: &str, blueprint_alias: &str) -> String {
    // Plain newlines, not `\` continuations: a continuation eats the line
    // break and the indent, which turned `case` + `when` into `casewhen` and
    // made every Pokémon rarity filter a syntax error.
    format!(
        "coalesce(
    nullif(case
      when {alias}.card_number like '%|%'
        and lower(coalesce({alias}.rarity, '')) in ('', 'card')
      then btrim(split_part({alias}.card_number, '|', 1))
      else null
    end, ''),
    nullif(case
      when lower(coalesce({alias}.rarity, '')) not in ('', 'card') then {alias}.rarity
      else null
    end, ''),
    nullif({blueprint_alias}.blueprint#>>'{{fixed_properties,pokemon_rarity}}', ''),
    nullif({alias}.rarity, '')
  )"
    )
}

/// `pokemonBlueprintJoin`: the CardTrader blueprint carries the rarity when the
/// candidate column is the generic "Card".
pub fn pokemon_blueprint_join(alias: &str, blueprint_alias: &str) -> String {
    format!(
        "left join public.cardtrader_pokemon_blueprints {blueprint_alias}
      on ({alias}.card_id % 2) = 0
     and {blueprint_alias}.id = ({alias}.card_id / 2)"
    )
}

/// The rarity filter for one key: `(like patterns, exclude patterns, foil)`.
///
/// Returns `None` for an unknown key, which the caller ignores (no filter)
/// exactly like `raritySql`.
pub fn rarity_patterns(key: &str) -> Option<(Vec<&'static str>, Vec<&'static str>)> {
    let rarity = key.trim().to_ascii_lowercase();
    let patterns: (Vec<&'static str>, Vec<&'static str>) = match rarity.as_str() {
        "common" => (vec!["%common%"], vec!["%uncommon%"]),
        "uncommon" => (vec!["%uncommon%"], vec![]),
        "rare" => (
            vec!["%rare%"],
            vec!["%ultra%", "%secret%", "%illustration%", "%amazing%", "%uncommon%"],
        ),
        "ultra" => (vec!["%ultra%"], vec![]),
        "illustration" => (vec!["%illustration%"], vec![]),
        "secret" => (vec!["%secret%"], vec![]),
        "promo" => (vec!["%promo%"], vec![]),
        "no-rarity" => (vec!["%no rarity%"], vec![]),
        _ => return None,
    };
    Some(patterns)
}

/// `raritySql`: the WHERE clause plus the bound LIKE patterns.
///
/// Listings never store rarity text, so the filter runs against the catalog
/// (with the CardTrader blueprint for Pokémon). `holo` also accepts the listing's
/// own `foil_state`.
pub fn rarity_clause(key: &str, pokemon: bool) -> Option<(String, Vec<String>)> {
    let rarity = key.trim().to_ascii_lowercase();
    if rarity.is_empty() {
        return None;
    }
    let from = if pokemon {
        format!(
            "from public.marketplace_search_candidates c {}",
            pokemon_blueprint_join("c", "b")
        )
    } else {
        "from public.marketplace_search_candidates c".to_string()
    };
    let mut bound: Vec<String> = Vec::new();

    if rarity == "holo" {
        bound.push("%holo%".into());
        bound.push("%holofoil%".into());
        // Placeholders are resolved by the caller, which knows the bind offset.
        return Some((
            "HOLO_MARKER".to_string(),
            bound,
        ));
    }
    let (likes, excludes) = rarity_patterns(&rarity)?;
    for pattern in &likes {
        bound.push((*pattern).to_string());
    }
    for pattern in &excludes {
        bound.push((*pattern).to_string());
    }
    Some((
        format!(
            "exists (select 1 {from} where {on} and ({body}))",
            on = rarity_candidate_match(pokemon),
            body = RARITY_BODY_MARKER
        ),
        bound,
    ))
}

/// How a rarity lookup finds a listing's candidate. Pokémon candidates are
/// keyed by a bigint: comparing them as text scanned the whole catalog for
/// every listing (3-4 s for a 10,000-listing shop on the Pi). The `case`
/// keeps a non-numeric listing id from ever reaching the cast.
pub fn rarity_candidate_match(pokemon: bool) -> &'static str {
    if pokemon {
        "c.card_id = (case when marketplace_user_listings.card_id ~ '^[0-9]{1,18}$'          then marketplace_user_listings.card_id::bigint end)"
    } else {
        "c.card_id::text = marketplace_user_listings.card_id"
    }
}

/// The rarity test over `bound` placeholders starting at `$first`: the first
/// `wanted` patterns must match, the rest must not. ("common" is every label
/// containing "common" except the ones containing "uncommon"; rendering the
/// exclusions as matches made it mean exactly the uncommons.)
pub fn rarity_body(label: &str, first: usize, wanted: usize, bound: usize) -> String {
    if bound == 0 {
        return "true".to_string();
    }
    (0..bound)
        .map(|offset| {
            let test = if offset < wanted { "like" } else { "not like" };
            format!("lower(coalesce({label}, '')) {test} ${}", first + offset)
        })
        .collect::<Vec<_>>()
        .join(" and ")
}

/// Rendered by [`rarity_clause`]; the caller substitutes the placeholders.
pub const RARITY_BODY_MARKER: &str = "__RARITY_BODY__";
/// Marker for the `holo` special case.
pub const HOLO_MARKER: &str = "HOLO_MARKER";

/// The rarity predicate that runs on `marketplace_user_listings`.
///
/// Pokémon keeps the correlated catalog `exists` (the catalog is the same
/// database). A satellite catalog is a different database, so this predicate
/// only names card ids: `$first` is the `text[]` placeholder the caller binds
/// to the ids already resolved on that catalog.
pub fn render_listings_rarity_sql(key: &str, pokemon: bool, first: usize) -> Option<String> {
    if pokemon {
        pokemon_listings_rarity_sql(key, first)
    } else {
        satellite_listings_rarity_sql(key, first)
    }
}

fn satellite_listings_rarity_sql(key: &str, placeholder: usize) -> Option<String> {
    let rarity = key.trim().to_ascii_lowercase();
    if rarity.is_empty() {
        return None;
    }
    if rarity == "holo" {
        return Some(format!(
            "(lower(coalesce(foil_state,'')) in ('holo','holofoil') or card_id = any(${placeholder}::text[]))"
        ));
    }
    rarity_patterns(&rarity)?;
    Some(format!("card_id = any(${placeholder}::text[])"))
}

fn pokemon_listings_rarity_sql(key: &str, first: usize) -> Option<String> {
    let (clause, bound) = rarity_clause(key, true)?;
    let label = catalog_rarity_expr("c", "b");
    let from = format!(
        "from public.marketplace_search_candidates c {}",
        pokemon_blueprint_join("c", "b")
    );
    let on = rarity_candidate_match(true);
    if clause == HOLO_MARKER {
        return Some(format!(
            "(lower(coalesce(foil_state, '')) in ('holo', 'holofoil')
              or exists (select 1 {from}
                where {on}
                  and (lower(coalesce({label}, '')) like ${a}
                       or lower(coalesce({label}, '')) like ${b})))",
            a = first,
            b = first + 1,
        ));
    }
    let wanted = rarity_patterns(key)
        .map(|(likes, _)| likes.len())
        .unwrap_or(bound.len());
    let body = rarity_body(&label, first, wanted, bound.len());
    Some(format!("exists (select 1 {from} where {on} and ({body}))"))
}

/// Catalog-side rarity lookup for a satellite. `$1` is the seller's card ids
/// as `bigint[]`; the LIKE patterns follow, rendered by [`rarity_body`].
fn satellite_catalog_rarity_sql(key: &str) -> Option<(String, Vec<String>)> {
    let (clause, bound) = rarity_clause(key, false)?;
    let body = if clause == HOLO_MARKER {
        // `rarity_body` joins with AND. Holo matches either word, the same OR
        // the Pokémon foil/rarity clause uses.
        "(lower(coalesce(c.rarity, '')) like $2 or lower(coalesce(c.rarity, '')) like $3)".to_string()
    } else {
        let wanted = rarity_patterns(key)
            .map(|(likes, _)| likes.len())
            .unwrap_or(bound.len());
        rarity_body("c.rarity", 2, wanted, bound.len())
    };
    Some((
        format!(
            "select card_id::text from public.marketplace_search_candidates c where c.card_id = any($1::bigint[]) and ({body})"
        ),
        bound,
    ))
}

/// Digits-only catalog ids, at most 18 characters, so `::bigint` cannot overflow.
fn numeric_card_ids(ids: &[String]) -> Vec<i64> {
    ids.iter()
        .filter_map(|id| {
            let id = id.trim();
            if id.is_empty() || id.len() > 18 || !id.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            id.parse().ok()
        })
        .collect()
}

fn pokemon_singles_where() -> &'static str {
    // `card_id` is bigint on the candidates: compare as bigint (its primary key)
    // behind a digits-only guard, which also keeps `::bigint` from overflowing.
    // Non-numeric listing ids never matched either branch before.
    r#"(
        marketplace_user_listings.card_id ~ '^[0-9]{1,18}$'
        and (
        exists (
          select 1 from public.marketplace_search_candidates c
          where c.card_id = marketplace_user_listings.card_id::bigint
            and c.product_type = 'card'
            and c.item_kind = 'single'
        )
        or (
          (marketplace_user_listings.card_id::bigint % 2) = 0
          and exists (
            select 1 from public.cardtrader_pokemon_blueprints b
            where b.category_id = 73
              and b.id = (marketplace_user_listings.card_id::bigint / 2)
          )
          and not exists (
            select 1 from public.marketplace_search_candidates c
            where c.card_id = marketplace_user_listings.card_id::bigint
          )
        )
        )
      )"#
}

fn listing_row(row: &sqlx::postgres::PgRow, seller: &Seller) -> Value {
    let quantity = number_i64(row, "quantity_available").unwrap_or(0);
    let created: Option<chrono::DateTime<chrono::Utc>> = row.try_get("created_at").ok();
    let updated: Option<chrono::DateTime<chrono::Utc>> = row.try_get("updated_at").ok();
    json!({
        "id": row.try_get::<uuid::Uuid, _>("id").map(|id| id.to_string()).unwrap_or_default(),
        "cardId": row.try_get::<String, _>("card_id").unwrap_or_default(),
        "sellerUid": seller.uid,
        "sellerName": seller.display_name,
        "sellerDisplayName": seller.display_name,
        "sellerUsername": seller.username,
        "sellerCountry": row.try_get::<Option<String>, _>("seller_country").ok().flatten(),
        "marketplaceGame": row.try_get::<Option<String>, _>("marketplace_game").ok().flatten().unwrap_or_else(|| "pokemon".into()),
        "condition": row.try_get::<Option<String>, _>("condition").ok().flatten(),
        "language": row.try_get::<Option<String>, _>("language").ok().flatten(),
        "pricePkn": number_f64(row, "price_pkn").unwrap_or(0.0),
        "sellerAcceptsPkn": seller.accepts_pkn,
        "quantityAvailable": quantity,
        "signed": row.try_get::<Option<bool>, _>("signed").ok().flatten().unwrap_or(false),
        "reverse": row.try_get::<Option<bool>, _>("reverse").ok().flatten().unwrap_or(false),
        "firstEdition": row.try_get::<Option<bool>, _>("first_edition").ok().flatten().unwrap_or(false),
        "altered": row.try_get::<Option<bool>, _>("altered").ok().flatten().unwrap_or(false),
        "foilState": row.try_get::<Option<String>, _>("foil_state").ok().flatten().unwrap_or_else(|| "standard".into()),
        "variantState": row.try_get::<Option<String>, _>("variant_state").ok().flatten().unwrap_or_default(),
        "sealed": row.try_get::<Option<bool>, _>("sealed").ok().flatten().unwrap_or(false),
        "graded": row.try_get::<Option<bool>, _>("graded").ok().flatten().unwrap_or(false),
        "shippingAvailable": row.try_get::<Option<bool>, _>("shipping_available").ok().flatten().unwrap_or(true),
        "cardName": row.try_get::<Option<String>, _>("card_name").ok().flatten(),
        "cardImageUrl": row.try_get::<Option<String>, _>("card_image_url").ok().flatten(),
        "setName": row.try_get::<Option<String>, _>("set_name").ok().flatten(),
        "collectorNumber": row.try_get::<Option<String>, _>("collector_number").ok().flatten(),
        "status": row.try_get::<Option<String>, _>("status").ok().flatten(),
        "createdAt": created.map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
        "updatedAt": updated.map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
    })
}

/// The printed rarity of a set of cards, `(card_id, rarity)`, in one query.
/// Pokémon binds the ids as `bigint[]` (the candidates' key, so an index
/// lookup per card); a satellite catalog binds them as `text[]`.
fn book_rarity_sql(pokemon: bool) -> String {
    if pokemon {
        format!(
            "select c.card_id::text as card_id, {label} as rarity
               from public.marketplace_search_candidates c {join}
              where c.card_id = any($1::bigint[])",
            label = catalog_rarity_expr("c", "b"),
            join = pokemon_blueprint_join("c", "b"),
        )
    } else {
        "select c.card_id::text as card_id, c.rarity as rarity
           from public.marketplace_search_candidates c
          where c.card_id::text = any($1::text[])"
            .to_string()
    }
}

/// Card id → printed rarity for the cards of a book. One correlated lookup
/// per listing took 1.2 s for 10,000 listings on the Pi; one query for the
/// distinct cards takes 0.3 s. A catalog without these tables has no
/// rarities, and the book ships without them.
async fn book_rarities(
    read_db: &sqlx::PgPool,
    rows: &[sqlx::postgres::PgRow],
    pokemon: bool,
) -> HashMap<String, String> {
    let mut ids: Vec<String> = rows
        .iter()
        .filter_map(|row| row.try_get::<String, _>("card_id").ok())
        .filter(|id| !id.is_empty())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return HashMap::new();
    }
    let sql = book_rarity_sql(pokemon);
    let found = if pokemon {
        // Same digits guard as the singles filter: `::bigint` never overflows.
        let numeric: Vec<i64> = ids
            .iter()
            .filter(|id| id.len() <= 18 && id.bytes().all(|byte| byte.is_ascii_digit()))
            .filter_map(|id| id.parse().ok())
            .collect();
        sqlx::query_as::<_, (String, Option<String>)>(&sql).bind(numeric).fetch_all(read_db).await
    } else {
        sqlx::query_as::<_, (String, Option<String>)>(&sql).bind(ids).fetch_all(read_db).await
    };
    match found {
        Ok(pairs) => pairs
            .into_iter()
            .filter_map(|(id, rarity)| rarity.filter(|label| !label.is_empty()).map(|label| (id, label)))
            .collect(),
        Err(error) => {
            tracing::warn!(%error, "seller book without rarity");
            HashMap::new()
        }
    }
}

/// The whole-book answer, serialized: plain JSON, or the `c1` columnar form
/// when the page asked for it (a tenth of the bytes for a big shop).
fn book_body(
    rows: &[sqlx::postgres::PgRow],
    seller: &Seller,
    header: &ShopHeader,
    game: &str,
    stamp: &str,
    rarities: &HashMap<String, String>,
    compact: Wanted,
) -> Vec<u8> {
    let mut copies: i64 = 0;
    let listings: Vec<Value> = rows
        .iter()
        .map(|row| {
            let mut listing = listing_row(row, seller);
            copies += listing["quantityAvailable"].as_i64().unwrap_or(0);
            listing["rarity"] = json!(listing["cardId"].as_str().and_then(|id| rarities.get(id)));
            listing
        })
        .collect();
    let mut head = seller_payload(seller, header.photo_url.clone());
    if let Some(country) = &header.country {
        head["country"] = json!(country);
    }
    let book = json!({
        "book": true,
        "game": game,
        "seller": head,
        "listings": listings,
        "total": rows.len(),
        "unique": rows.len(),
        "copies": copies,
        "maxUpdatedAt": stamp,
        "limit": rows.len(),
        "offset": 0,
    });
    if compact.c1() {
        compact_encode::encode_to_vec_with(&book, compact.encode_options())
    } else {
        serde_json::to_vec(&book).unwrap_or_default()
    }
}

/// Serialized books kept between requests, newest last.
const BOOK_CACHE_ENTRIES: usize = 12;
/// A book past this size is rebuilt every time rather than held in memory.
const BOOK_CACHE_MAX_BYTES: usize = 4 * 1024 * 1024;

type BookCache = std::sync::Mutex<std::collections::VecDeque<(String, std::sync::Arc<Vec<u8>>)>>;

fn book_cache() -> &'static BookCache {
    static CACHE: std::sync::OnceLock<BookCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

pub(super) fn book_cache_get(key: &str) -> Option<std::sync::Arc<Vec<u8>>> {
    let cache = book_cache().lock().ok()?;
    cache.iter().find(|(stored, _)| stored == key).map(|(_, body)| body.clone())
}

pub(super) fn book_cache_put(key: String, body: std::sync::Arc<Vec<u8>>) {
    if body.len() > BOOK_CACHE_MAX_BYTES {
        return;
    }
    let Ok(mut cache) = book_cache().lock() else { return };
    // One book per seller, game and form: a new stamp replaces the old one.
    let scope = |key: &str| {
        let mut parts = key.split('|');
        (parts.next().map(str::to_owned), parts.next().map(str::to_owned), parts.nth(1).map(str::to_owned), parts.next().map(str::to_owned))
    };
    let mine = scope(&key);
    cache.retain(|(stored, _)| scope(stored) != mine);
    cache.push_back((key, body));
    while cache.len() > BOOK_CACHE_ENTRIES {
        cache.pop_front();
    }
}

/// `private_json` for a book that is already serialized.
fn book_response(body: std::sync::Arc<Vec<u8>>, compact: Wanted) -> Response {
    let mut headers = vec![("cache-control", "private, no-store"), ("vary", "Accept")];
    let content_type = if compact.c1() {
        headers.push(C1_FORMAT_HEADER);
        C1_CONTENT_TYPE
    } else {
        "application/json"
    };
    pokoin_api_common::http::raw(axum::http::StatusCode::OK, content_type, body.as_ref().clone(), &headers)
}

/// The shop header fields only the snapshot builder reads (`users/{uid}`):
/// the request path builds books without them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShopHeader {
    pub photo_url: Option<String>,
    pub country: Option<String>,
}

impl ShopHeader {
    /// `photoUrl` (https only) and `shipFromCountry` of a `users/{uid}` document.
    pub fn from_user(user: &Value) -> Self {
        let photo_url = user
            .get("photoUrl")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|url| url.starts_with("https://"))
            .map(str::to_owned);
        let country = Some(normalize_country(
            user.get("shipFromCountry")
                .or_else(|| user.get("ship_from_country"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        ))
        .filter(|code| !code.is_empty());
        Self { photo_url, country }
    }
}

#[derive(Debug, Clone)]
/// A seller as a shop shows them.
pub struct Seller {
    pub uid: String,
    pub username: String,
    pub display_name: String,
    pub accepts_pkn: bool,
}

async fn seller_profile_for_username(
    state: &DomainState,
    username: &str,
) -> Result<Seller, ApiError> {
    let clean = clean_username(username);
    if clean.is_empty() {
        return Err(ApiError::bad_request("Seller username is invalid."));
    }
    let firestore = state.firestore()?;
    // Native registry first (`usernames/{username}`), then the listing name.
    let mut via_listing = false;
    let (uid, handle, display, accepts_pkn) =
        match store::uid_for_username(firestore, &clean).await? {
            Some(uid) => {
                // Cache-first public fields (`_seller_profile_cache.js`); a cache
                // miss reads `users/{uid}` and the value is never used for
                // authorisation.
                let cache = state.profile_cache();
                let profiles = crate::seller_cache::read_public_profiles(
                    cache
                        .as_ref()
                        .map(|cache| cache as &dyn crate::seller_cache::ProfileCache),
                    firestore,
                    std::slice::from_ref(&uid),
                )
                .await
                .map_err(|error| ApiError::internal(error.to_string()))?;
                let profile = profiles.get(&uid).cloned().unwrap_or_default();
                (uid, profile.username, profile.display_name, profile.accepts_pkn)
            }
            None => {
                via_listing = true;
                let uid = sqlx::query_scalar::<_, String>(
                    "select seller_uid from public.marketplace_user_listings
                      where lower(btrim(seller_name)) = $1
                        and seller_uid is not null and btrim(seller_uid) <> ''
                      order by updated_at desc nulls last, created_at desc nulls last
                      limit 1",
                )
                .bind(&clean)
                .fetch_optional(state.read_db())
                .await?;
                let Some(uid) = uid else {
                    return Err(ApiError::not_found("Seller not found."));
                };
                (uid, clean.clone(), clean.clone(), true)
            }
        };
    if uid.trim().is_empty() {
        return Err(ApiError::not_found("Seller not found."));
    }
    let current = clean_username(&handle);
    // Mirror `shopSellerFromProfile`: a listing-name match must still agree.
    if via_listing && !current.is_empty() && current != clean {
        return Err(ApiError::not_found("Seller not found."));
    }
    let display_name = if display.is_empty() || display.contains('@') {
        if current.is_empty() {
            clean.clone()
        } else {
            current.clone()
        }
    } else {
        display
    };
    Ok(Seller {
        uid,
        username: if current.is_empty() { clean } else { current },
        display_name,
        accepts_pkn,
    })
}

/// Clauses for one seller's shop in one game.
struct ShopScope {
    where_clauses: Vec<String>,
    values: Vec<Value>,
    /// Pokémon singles filter, dropped when that replica lacks the catalog tables.
    optional_visual_clause: Option<String>,
    /// Card ids of this seller that exist in the satellite catalog. Empty for Pokémon.
    catalog_ids: Vec<String>,
}

/// The listings that are a seller's shop in one game.
///
/// `listings_db` is the main marketplace replica (`marketplace_user_listings`
/// for every game). `catalog_db` is the game catalog (`marketplace_search_candidates`);
/// for Pokémon the two pools are the same database.
async fn shop_scope(
    listings_db: &sqlx::PgPool,
    catalog_db: &sqlx::PgPool,
    seller_uid: &str,
    catalog_game: &str,
) -> Result<ShopScope, ApiError> {
    let mut values: Vec<Value> = vec![json!(seller_uid)];
    let mut where_clauses: Vec<String> = vec![
        "seller_uid = $1".into(),
        "status = 'active'".into(),
        "quantity_available > 0".into(),
    ];
    // The singles filter reads optional catalog/blueprint tables. It is a
    // visual facet, not a financial contract, so a replica that has not been
    // provisioned with those tables degrades to the unfiltered book instead of
    // failing the whole shop.
    let mut optional_visual_clause: Option<String> = None;
    if catalog_game == "pokemon" {
        let clause = pokemon_singles_where().to_string();
        where_clauses.push(clause.clone());
        optional_visual_clause = Some(clause);
        return Ok(ShopScope {
            where_clauses,
            values,
            optional_visual_clause,
            catalog_ids: Vec::new(),
        });
    }
    // Scope by game on the main DB so a 12k-listing Pokémon seller does not
    // ship every card id to the satellite catalog.
    let listed = sqlx::query_scalar::<_, String>(
        "select distinct card_id from public.marketplace_user_listings
          where seller_uid = $1
            and coalesce(nullif(marketplace_game, ''), 'pokemon') = $2
            and nullif(card_id, '') is not null",
    )
    .bind(seller_uid)
    .bind(catalog_game)
    .fetch_all(listings_db)
    .await
    .map_err(|error| crate::game::catalog_error(catalog_game, error))?;
    let numeric = numeric_card_ids(&listed);
    let catalog_ids = if numeric.is_empty() {
        Vec::new()
    } else {
        sqlx::query_scalar::<_, String>(
            "select card_id::text from public.marketplace_search_candidates
              where card_id = any($1::bigint[])",
        )
        .bind(&numeric)
        .fetch_all(catalog_db)
        .await
        .map_err(|error| crate::game::catalog_error(catalog_game, error))?
    };
    values.push(json!(&catalog_ids));
    let index = values.len();
    where_clauses.push(format!("card_id = any(${index}::text[])"));
    values.push(json!(catalog_game));
    let index = values.len();
    where_clauses.push(format!("marketplace_game = ${index}"));
    Ok(ShopScope {
        where_clauses,
        values,
        optional_visual_clause,
        catalog_ids,
    })
}

/// Card ids in `catalog_ids` whose printed rarity matches `rarity`.
/// `None` means the key is not a rarity filter.
async fn satellite_rarity_card_ids(
    catalog_db: &sqlx::PgPool,
    catalog_game: &str,
    catalog_ids: &[String],
    rarity: &str,
) -> Result<Option<Vec<String>>, ApiError> {
    let Some((sql, bound)) = satellite_catalog_rarity_sql(rarity) else {
        return Ok(None);
    };
    let numeric = numeric_card_ids(catalog_ids);
    if numeric.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let mut query = sqlx::query_scalar::<_, String>(&sql).bind(numeric);
    for pattern in bound {
        query = query.bind(pattern);
    }
    query
        .fetch_all(catalog_db)
        .await
        .map(Some)
        .map_err(|error| crate::game::catalog_error(catalog_game, error))
}

/// Append the rarity predicate. Pokémon joins its catalog in the listings SQL.
/// A satellite resolves matching card ids on the catalog database first, then
/// filters the main-database listings by those ids.
async fn push_rarity_filter(
    where_clauses: &mut Vec<String>,
    values: &mut Vec<Value>,
    catalog_db: &sqlx::PgPool,
    catalog_game: &str,
    catalog_ids: &[String],
    rarity: &str,
) -> Result<(), ApiError> {
    if rarity.trim().is_empty() {
        return Ok(());
    }
    if catalog_game == "pokemon" {
        let first = values.len() + 1;
        let Some(sql) = render_listings_rarity_sql(rarity, true, first) else {
            return Ok(());
        };
        let Some((_, bound)) = rarity_clause(rarity, true) else {
            return Ok(());
        };
        for pattern in bound {
            values.push(json!(pattern));
        }
        where_clauses.push(sql);
        return Ok(());
    }
    let Some(ids) = satellite_rarity_card_ids(catalog_db, catalog_game, catalog_ids, rarity).await? else {
        return Ok(());
    };
    values.push(json!(ids));
    let index = values.len();
    if let Some(sql) = render_listings_rarity_sql(rarity, false, index) {
        where_clauses.push(sql);
    }
    Ok(())
}

/// Build a seller's whole book from the listings as they are now:
/// `(stamp, body, listings)`. Rarity rides along so the page's rarity filter
/// is local. The rows are shaped and serialized off the request workers, so
/// a big book never holds the three the Pi runs everything on.
pub(super) async fn build_book(
    state: &DomainState,
    seller: &Seller,
    catalog_game: &str,
    compact: Wanted,
) -> Result<(String, Vec<u8>, usize), ApiError> {
    build_book_with(state, seller, &ShopHeader::default(), catalog_game, compact).await
}

/// [`build_book`] with the shop header the snapshot builder read.
pub(super) async fn build_book_with(
    state: &DomainState,
    seller: &Seller,
    header: &ShopHeader,
    catalog_game: &str,
    compact: Wanted,
) -> Result<(String, Vec<u8>, usize), ApiError> {
    let Some(pools) = state.game_pools(catalog_game).await else {
        return Err(DomainState::game_catalog_unconfigured(catalog_game));
    };
    // Listings and the activity stamp live on the main marketplace DB for
    // every game. The game pool is only the catalog.
    let listings_db = state.read_db();
    let stamp = seller_activity_stamp(listings_db, &seller.uid)
        .await
        .map_err(|error| crate::game::catalog_error(catalog_game, error))?;
    let scope = shop_scope(listings_db, &pools.read, &seller.uid, catalog_game).await?;
    let where_sql = scope.where_clauses.join(" and ");
    let sql = format!(
        "select {BOOK_COLUMNS} from public.marketplace_user_listings
          where {where_sql} order by {order}",
        order = sort_sql(Some(&"price-asc".into())),
    );
    let rows = run_shop_sql(
        listings_db,
        catalog_game,
        &sql,
        &scope.values,
        &where_sql,
        scope.optional_visual_clause.as_deref(),
    )
    .await?;
    let rarity_db = if catalog_game == "pokemon" { listings_db } else { &pools.read };
    let rarities = book_rarities(rarity_db, &rows, catalog_game == "pokemon").await;
    let listings = rows.len();
    let (game, seller, header, built_stamp) = (catalog_game.to_string(), seller.clone(), header.clone(), stamp.clone());
    let body = tokio::task::spawn_blocking(move || book_body(&rows, &seller, &header, &game, &built_stamp, &rarities, compact))
        .await
        .map_err(|error| {
            tracing::error!(%error, "seller book task failed");
            ApiError::internal("Seller shop failed.")
        })?;
    Ok((stamp, body, listings))
}

pub async fn marketplace_seller_shop(
    State(state): State<DomainState>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let username = query
        .get("sellerUsername")
        .cloned()
        .unwrap_or_default();
    if username.trim().is_empty() {
        return Err(ApiError::bad_request("sellerUsername is required."));
    }
    if truthy_flag(query.get("fresh")) {
        let game = query
            .get("game")
            .map(|value| super::cart::normalize_game(value).unwrap_or("pokemon"))
            .unwrap_or("pokemon");
        return seller_freshness(&state, &username, query.get("sellerUid"), if game.is_empty() { "pokemon" } else { game }).await;
    }
    let seller = seller_profile_for_username(&state, &username).await?;
    let game = query
        .get("game")
        .map(|value| super::cart::normalize_game(value).unwrap_or("pokemon"))
        .unwrap_or("pokemon");
    let catalog_game = if game.is_empty() { "pokemon" } else { game };

    let limit = clean_limit(query.get("limit"));
    let offset = clean_offset(query.get("offset"));
    let book = truthy_flag(query.get("book"));
    let q = query.get("q").map(|value| value.trim().to_lowercase()).unwrap_or_default();
    let condition = query.get("condition").cloned().unwrap_or_default();
    let language = query
        .get("language")
        .map(|value| value.trim().to_ascii_uppercase())
        .unwrap_or_default();
    let rarity = query
        .get("rarity")
        .map(|value| value.trim().to_string())
        .unwrap_or_default();
    let reverse_only = truthy_flag(query.get("reverse"));
    let first_edition_only = truthy_flag(query.get("firstEdition"));
    let sort = query.get("sort").cloned();

    // Listings for every game are on the main marketplace replica. A satellite
    // game still requires its catalog database (`<GAME>_MARKETPLACE_DATABASE_URL`);
    // that pool is used only for `marketplace_search_candidates`.
    let Some(pools) = state.game_pools(catalog_game).await else {
        return Err(DomainState::game_catalog_unconfigured(catalog_game));
    };
    let listings_db = state.read_db();

    let ShopScope {
        mut where_clauses,
        mut values,
        optional_visual_clause,
        catalog_ids,
    } = shop_scope(listings_db, &pools.read, &seller.uid, catalog_game).await?;
    if !book && !q.is_empty() {
        values.push(json!(format!("%{q}%")));
        let index = values.len();
        where_clauses.push(format!(
            "(lower(coalesce(card_name, '')) like ${index}
              or lower(coalesce(set_name, '')) like ${index}
              or lower(coalesce(collector_number, '')) like ${index})"
        ));
    }
    if !book {
        if let Some(codes) = condition_codes(&condition) {
            values.push(json!(codes));
            let index = values.len();
            where_clauses.push(format!(
                "upper(btrim(coalesce(condition, ''))) = any(${index}::text[])"
            ));
        }
    }
    if !book && !language.is_empty() {
        values.push(json!(format!("{language}%")));
        let index = values.len();
        where_clauses.push(format!("upper(coalesce(language, '')) like ${index}"));
    }
    if !book && reverse_only {
        where_clauses.push("reverse = true".into());
    }
    if !book && first_edition_only {
        where_clauses.push("first_edition = true".into());
    }
    if !book && !rarity.is_empty() {
        push_rarity_filter(
            &mut where_clauses,
            &mut values,
            &pools.read,
            catalog_game,
            &catalog_ids,
            &rarity,
        )
        .await?;
    }
    let where_sql = where_clauses.join(" and ");

    let order = if book { sort_sql(Some(&"price-asc".into())) } else { sort_sql(sort.as_ref()) };

    let totals_sql = format!(
        "select count(*)::int as total, coalesce(sum(quantity_available), 0)::int as copies
           from public.marketplace_user_listings where {where_sql}"
    );
    if book {
        // The whole shop, whatever its size: the page filters, sorts and
        // pages it locally. The seller's last change names the book.
        let compact = Wanted::from_parts(None, &format!("format={}", query.get("format").map(String::as_str).unwrap_or("")));
        let stamp = seller_activity_stamp(listings_db, &seller.uid)
            .await
            .map_err(|error| crate::game::catalog_error(catalog_game, error))?;
        if compact.templates() {
            // The form the page asks for is stored: built once, off the
            // request path, and shared by every API instance.
            let body = super::seller_book::serve(&state, &seller, catalog_game, &stamp).await?;
            return Ok(book_response(body, compact));
        }
        let cache_key = format!(
            "{}|{}|{}|{}|{}|{}|{}",
            seller.uid, catalog_game, stamp, compact.c1(), compact.templates(), seller.display_name, seller.accepts_pkn
        );
        if let Some(body) = book_cache_get(&cache_key) {
            return Ok(book_response(body, compact));
        }
        let (_, body, _) = build_book(&state, &seller, catalog_game, compact).await?;
        let body = std::sync::Arc::new(body);
        book_cache_put(cache_key, body.clone());
        return Ok(book_response(body, compact));
    }

    let totals_rows = run_shop_sql(
        listings_db,
        catalog_game,
        &totals_sql,
        &values,
        &where_sql,
        optional_visual_clause.as_deref(),
    )
    .await?;
    let totals = totals_rows
        .first()
        .ok_or_else(|| crate::game::catalog_error(catalog_game, "no totals row"))?;
    let total: i32 = totals.try_get("total").unwrap_or(0);
    let copies: i32 = totals.try_get("copies").unwrap_or(0);

    let mut page_values = values.clone();
    page_values.push(json!(limit));
    page_values.push(json!(offset));
    let page_sql = format!(
        "select * from public.marketplace_user_listings
          where {where_sql} order by {order} limit ${} offset ${}",
        page_values.len() - 1,
        page_values.len()
    );
    let rows = run_shop_sql(
        listings_db,
        catalog_game,
        &page_sql,
        &page_values,
        &where_sql,
        optional_visual_clause.as_deref(),
    )
    .await?;
    let listings: Vec<Value> = rows.iter().map(|row| listing_row(row, &seller)).collect();

    Ok(private_json(json!({
        "game": catalog_game,
        "seller": seller_payload(&seller, None),
        "listings": listings,
        "total": total,
        "unique": total,
        "copies": copies,
        "limit": limit,
        "offset": offset,
    })))
}

/// Run a seller-shop statement, retrying once without the optional visual
/// clause when the replica lacks the catalog/blueprint tables.
async fn run_shop_sql<'a>(
    read_db: &sqlx::PgPool,
    catalog_game: &str,
    sql: &'a str,
    values: &[Value],
    where_sql: &str,
    optional_clause: Option<&str>,
) -> Result<Vec<sqlx::postgres::PgRow>, ApiError> {
    let attempt = |statement: String, bound: Vec<Value>| {
        let bound = bound.to_vec();
        async move {
            let mut query_builder = sqlx::query(&statement);
            for value in &bound {
                query_builder = bind_json(query_builder, value);
            }
            query_builder.fetch_all(read_db).await
        }
    };
    match attempt(sql.to_string(), values.to_vec()).await {
        Ok(rows) => Ok(rows),
        Err(error) => {
            let Some(clause) = optional_clause else {
                return Err(crate::game::catalog_error(catalog_game, error));
            };
            if !is_missing_optional_relation(&error) {
                return Err(crate::game::catalog_error(catalog_game, error));
            }
            tracing::warn!(
                catalog_game,
                "optional visual catalog table missing on this replica; serving the shop without it"
            );
            let degraded_where = where_sql.replacen(clause, "true", 1);
            let degraded_sql = sql.replacen(where_sql, &degraded_where, 1);
            attempt(degraded_sql, values.to_vec())
                .await
                .map_err(|error| crate::game::catalog_error(catalog_game, error))
        }
    }
}

/// True when Postgres says an optional catalog/blueprint relation is absent
/// (e.g. `relation "cardtrader_pokemon_blueprints" does not exist` on a replica
/// that only carries the marketplace tables).
fn is_missing_optional_relation(error: &sqlx::Error) -> bool {
    let text = error.to_string().to_ascii_lowercase();
    text.contains("does not exist")
        || text.contains("undefined table")
        || text.contains("undefined_table")
}

fn seller_payload(seller: &Seller, photo_url: Option<String>) -> Value {
    json!({
        "uid": seller.uid,
        "username": seller.username,
        "displayName": seller.display_name,
        "photoUrl": photo_url,
        "acceptsPkn": seller.accepts_pkn,
    })
}

fn bind_json<'a>(
    query: sqlx::query::Query<'a, sqlx::Postgres, sqlx::postgres::PgArguments>,
    value: &Value,
) -> sqlx::query::Query<'a, sqlx::Postgres, sqlx::postgres::PgArguments> {
    match value {
        Value::String(text) => query.bind(text.clone()),
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                query.bind(int)
            } else {
                query.bind(number.as_f64().unwrap_or(0.0))
            }
        }
        Value::Bool(flag) => query.bind(*flag),
        Value::Array(rows) => {
            let list: Vec<String> = rows
                .iter()
                .filter_map(|row| row.as_str().map(|value| value.to_string()))
                .collect();
            query.bind(list)
        }
        Value::Null => query.bind(Option::<String>::None),
        _ => query.bind(value.to_string()),
    }
}

pub(super) async fn seller_activity_stamp(
    read_db: &sqlx::PgPool,
    uid: &str,
) -> Result<String, sqlx::Error> {
    let stamp: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
        "select max(updated_at) from public.marketplace_user_listings where seller_uid = $1",
    )
    .bind(uid)
    .fetch_one(read_db)
    .await?;
    Ok(stamp_text(stamp))
}

/// A seller's last-change stamp: max(updated_at), RFC 3339 with milliseconds.
pub(super) fn stamp_text(max_updated_at: Option<chrono::DateTime<chrono::Utc>>) -> String {
    max_updated_at
        .map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_default()
}

/// Firebase uids are short ASCII ids; anything else is not a seller.
fn clean_uid(value: &str) -> Option<String> {
    let uid = value.trim();
    let ok = !uid.is_empty()
        && uid.len() <= 128
        && uid.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    ok.then(|| uid.to_owned())
}

/// The shop identity of a uid, for the snapshot builder: the same cache-first
/// public profile the request path reads (so a built book's `profile` matches
/// what `seller_book::serve` compares), and the latest listing's seller name
/// when the profile has no handle (the request path's listing fallback).
pub(super) async fn seller_for_uid(state: &DomainState, uid: &str, listing_name: &str) -> Result<Option<Seller>, ApiError> {
    let firestore = state.firestore()?;
    let cache = state.profile_cache();
    let profiles = crate::seller_cache::read_public_profiles(
        cache.as_ref().map(|cache| cache as &dyn crate::seller_cache::ProfileCache),
        firestore,
        &[uid.to_string()],
    )
    .await
    .map_err(|error| ApiError::internal(error.to_string()))?;
    let profile = profiles.get(uid).cloned().unwrap_or_default();
    Ok(seller_from_profile(uid, &profile, listing_name))
}

/// `seller_profile_for_username`'s naming rules, from the uid side.
pub(super) fn seller_from_profile(uid: &str, profile: &crate::seller_cache::PublicSellerProfile, listing_name: &str) -> Option<Seller> {
    let username = Some(clean_username(&profile.username))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| clean_username(listing_name));
    if username.is_empty() || uid.trim().is_empty() {
        return None;
    }
    let display_name = if profile.display_name.is_empty() || profile.display_name.contains('@') {
        username.clone()
    } else {
        profile.display_name.clone()
    };
    // A shop found by its listing name has no registry entry: the route
    // reports PKN as accepted for it, and so does its book.
    let accepts_pkn = profile.accepts_pkn || clean_username(&profile.username).is_empty();
    Some(Seller { uid: uid.to_string(), username, display_name, accepts_pkn })
}

/// `fresh=1` is public for a few seconds: a busy shop costs the origin one
/// stamp read per window, and a stamp at most ~30 s old only delays a refetch.
const FRESH_CACHE: &str = "public, max-age=5, s-maxage=10, stale-while-revalidate=20";

/// `fresh=1`: the seller's live stamp next to the stamp and version of the
/// stored book (`GET /api/marketplace-list?kind=seller`), so the page refetches
/// only when its book moved and knows whether a newer one is already stored.
/// Two index reads; `sellerUid` (public on every listing) or the stored book
/// skips the profile lookup.
async fn seller_freshness(
    state: &DomainState,
    username: &str,
    hinted_uid: Option<&String>,
    catalog_game: &str,
) -> Result<Response, ApiError> {
    let handle = clean_username(username);
    // Without migration 119 (or 116) there is no stored book: no snapshot.
    let stored: Option<(String, String, Option<String>)> = sqlx::query_as(
        "select seller_uid, stamp, version from public.marketplace_seller_books
          where game = $1 and username = $2 order by built_at desc limit 1",
    )
    .bind(catalog_game)
    .bind(&handle)
    .fetch_optional(state.read_db())
    .await
    .unwrap_or(None);
    let uid = match hinted_uid.and_then(|value| clean_uid(value)) {
        Some(uid) => uid,
        None => match &stored {
            Some((uid, ..)) => uid.clone(),
            None => seller_profile_for_username(state, &handle).await?.uid,
        },
    };
    if state.game_pools(catalog_game).await.is_none() {
        return Err(DomainState::game_catalog_unconfigured(catalog_game));
    }
    // The stamp is max(updated_at) over every listing of the seller, on the
    // main DB. Stored Pokémon books compare against that same value.
    let live = seller_activity_stamp(state.read_db(), &uid)
        .await
        .map_err(|error| crate::game::catalog_error(catalog_game, error))?;
    let book = stored
        .filter(|(stored_uid, ..)| *stored_uid == uid)
        .map(|(_, stamp, version)| json!({ "stamp": stamp, "version": version }));
    let body = json!({ "fresh": true, "sellerUid": uid, "maxUpdatedAt": live, "book": book });
    Ok(pokoin_api_common::http::raw(
        axum::http::StatusCode::OK,
        "application/json; charset=utf-8",
        serde_json::to_vec(&body).unwrap_or_default(),
        &[("cache-control", FRESH_CACHE)],
    ))
}

// ---------------------------------------------------------------------------
// /api/marketplace-seller-settings
// ---------------------------------------------------------------------------

/// The presence store, over the writer pool: the switch is stored with the
/// presence it governs, and it must read back the value just saved.
fn presence_db(state: &DomainState) -> pokoin_accounts::sql::MarketplaceDb {
    pokoin_accounts::sql::MarketplaceDb::from_pool(state.write_db().clone())
}

/// Seller ship-from country, PKN policy and Stripe Connect readiness on the
/// Firestore `users/{uid}` document — the same fields the Node writer used.
async fn read_settings(state: &DomainState, uid: &str) -> Result<Value, ApiError> {
    let user = store::read_user(state.firestore()?, uid).await?;
    let country = normalize_country(
        user.get("shipFromCountry")
            .or_else(|| user.get("ship_from_country"))
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    let source = user
        .get("shipFromCountrySource")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let source = if country.is_empty() {
        String::new()
    } else if source == "ip" || source == "user" {
        source
    } else {
        "user".into()
    };
    // Whether this member shares being here in messages.
    // ignored: no presence table yet, or a read that failed, is the switch's own
    // default — on. The settings page still opens, and still saves.
    let show_online = pokoin_accounts::presence_store::visibility(&presence_db(state), uid)
        .await
        .unwrap_or(true);
    Ok(json!({
        "shipFromCountry": country,
        "shipFromCountrySource": source,
        "stripeConnectAccountId": user
            .get("stripeConnectAccountId")
            .and_then(Value::as_str)
            .unwrap_or_default(),
        "stripeConnectStatus": user
            .get("stripeConnectStatus")
            .and_then(Value::as_str)
            .unwrap_or("not_started"),
        "acceptsPkn": user.get("acceptsPkn").and_then(Value::as_bool).unwrap_or(true),
        "showOnline": show_online,
    }))
}

pub async fn marketplace_seller_settings_get(
    State(state): State<DomainState>,
    AuthedUser(claims): AuthedUser,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let firestore = state.firestore()?;
    // The four PKN pause switches ride along with every answer form, so the
    // website can hide what is paused; a missing field means false (older API).
    let pkn_paused = json!({
        "purchases": state.config().pkn_purchases.is_paused(),
        "payouts": state.config().pkn_payouts.is_paused(),
        "topUps": state.config().pkn_top_ups.is_paused(),
        "cardSales": state.config().pkn_card_sales.is_paused(),
    });
    if let Some(sellers) = query.get("sellers") {
        let mut refusing = Vec::new();
        for uid in sellers.split(',').take(50) {
            let uid = uid.trim();
            if crate::firestore::validate_document_id(uid).is_err() {
                continue;
            }
            let user = store::read_user(firestore, uid).await?;
            if user.as_object().map(|object| object.is_empty()).unwrap_or(true) {
                continue;
            }
            if user.get("acceptsPkn").and_then(Value::as_bool).unwrap_or(true) == false {
                let name = user
                    .get("username")
                    .or_else(|| user.get("displayName"))
                    .and_then(Value::as_str)
                    .unwrap_or("This seller")
                    .to_string();
                refusing.push(json!({ "uid": uid, "name": name }));
            }
        }
        return Ok(private_json(json!({
            "pknRefused": refusing,
            "pknPaused": pkn_paused.clone(),
        })));
    }

    let mut settings = read_settings(&state, &claims.uid).await?;
    if settings
        .get("shipFromCountry")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .is_empty()
    {
        let from_ip = ship_from_country_from_request(&headers);
        if !from_ip.is_empty() {
            store::write_user(
                firestore,
                &claims.uid,
                json!({
                    "shipFromCountry": from_ip,
                    "shipFromCountrySource": "ip",
                }),
            )
            .await?;
            let stamped = stamp_seller_country(&state, &claims.uid, &from_ip).await;
            settings = read_settings(&state, &claims.uid).await?;
            if let Some(object) = settings.as_object_mut() {
                object.insert("suggestedShipFromCountry".into(), json!(from_ip));
                object.insert("seededFromIp".into(), json!(true));
                object.insert("listingsStamped".into(), json!(stamped));
                object.insert("pknPaused".into(), pkn_paused.clone());
            }
            return Ok(private_json(settings));
        }
        if let Some(object) = settings.as_object_mut() {
            object.insert("suggestedShipFromCountry".into(), json!(""));
            object.insert("seededFromIp".into(), json!(false));
            object.insert("pknPaused".into(), pkn_paused.clone());
        }
        return Ok(private_json(settings));
    }
    if let Some(object) = settings.as_object_mut() {
        object.insert("pknPaused".into(), pkn_paused);
    }
    Ok(private_json(settings))
}

async fn stamp_seller_country(state: &DomainState, uid: &str, country: &str) -> u64 {
    let code = normalize_country(country);
    if code.is_empty() {
        return 0;
    }
    sqlx::query(
        "update public.marketplace_user_listings
            set seller_country = $2, updated_at = now()
          where seller_uid = $1
            and coalesce(upper(seller_country), '') is distinct from $2",
    )
    .bind(uid)
    .bind(&code)
    .execute(state.write_db())
    .await
    .map(|result| result.rows_affected())
    .unwrap_or(0)
}

pub async fn marketplace_seller_settings_post(
    State(state): State<DomainState>,
    AuthedUser(claims): AuthedUser,
    Json(body): Json<Value>,
) -> Result<Response, ApiError> {
    let firestore = state.firestore()?;
    let mut listings_stamped = 0u64;
    if body.get("shipFromCountry").is_some() {
        let country = crate::domain::country::assert_ship_from_country(&text_field(
            &body,
            &["shipFromCountry"],
            40,
        ))?;
        store::write_user(
            firestore,
            &claims.uid,
            json!({
                "shipFromCountry": country,
                "shipFromCountrySource": "user",
            }),
        )
        .await?;
        listings_stamped = stamp_seller_country(&state, &claims.uid, &country).await;
    }
    if let Some(accepts) = body.get("acceptsPkn").and_then(Value::as_bool) {
        store::write_user(firestore, &claims.uid, json!({ "acceptsPkn": accepts })).await?;
    }
    // The presence switch is stored with the presence it governs, so it is saved
    // to the presence store rather than to the profile document. Its own error
    // type is not this crate's, and both are only a status and a message.
    if let Some(show_online) = body.get("showOnline").and_then(Value::as_bool) {
        pokoin_accounts::presence_store::set_visibility(
            &presence_db(&state),
            &claims.uid,
            show_online,
            state.now_ms(),
        )
        .await
        .map_err(|error| ApiError::internal(error.to_string()))?;
    }
    // Server-side writes that touch cached public fields invalidate them
    // (`_seller_profile_cache.js`); the TTL is the bound for client-side renames.
    if body.get("acceptsPkn").is_some() || body.get("shipFromCountry").is_some() {
        let handle = store::read_user(firestore, &claims.uid)
            .await
            .ok()
            .and_then(|user| {
                user.get("username")
                    .and_then(Value::as_str)
                    .map(|value| value.to_string())
            })
            .unwrap_or_default();
        let cache = state.profile_cache();
        crate::seller_cache::invalidate_seller_profile(
            cache
                .as_ref()
                .map(|cache| cache as &dyn crate::seller_cache::ProfileCache),
            &claims.uid,
            &handle,
        )
        .await;
    }
    let mut settings = read_settings(&state, &claims.uid).await?;
    if let Some(object) = settings.as_object_mut() {
        object.insert("listingsStamped".into(), json!(listings_stamped));
    }
    Ok(private_json(settings))
}
