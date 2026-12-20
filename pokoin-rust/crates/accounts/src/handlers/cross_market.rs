//! Cardmarket + TCGplayer pricing data, and Poko's arbitrage calculator.
//!
//! Cardmarket lives in the marketplace database (`cardmarket_price_guide`,
//! `cardmarket_offer_minimums`, `cm_prices.current_minimums`, `fx_rates_daily`).
//! TCGplayer lives in the TCGCSV database (`pokoin_product_links`,
//! `latest_prices`). The pricing API returns both datasets. It does not compute
//! spreads. Poko's `compute_arbitrage` tool reads those prices and ranks them.
//!
//! Public route:
//! - `GET|POST /api/marketplace-prices`
//!
//! The crate `Result` carries a large `ApiError`; that is the existing handler
//! contract, not a new error type.

#![allow(clippy::result_large_err)]

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Map, Value as Json};

use crate::domain::cross_market::{
    cardmarket_quote, cents_to_eur, filters_from_params, is_realistic_spread, offers_meet_floor,
    pick_spread, sort_joined, subtype_matches, subtype_rank, take_limit, tcgplayer_quote,
    ArbFilters, FxRate, JoinedCard, SideQuote, CM_GUIDE_MAX_AGE_DAYS, FX_MAX_AGE_DAYS,
    TCG_MAX_AGE_DAYS,
};
use crate::domain::poko_market_math::{candidate_from_row, cm_product_ids, today_iso};
use crate::error::{ApiError, Result};
use crate::sql::{row_text, MarketplaceDb, SqlParam};
use crate::state::DomainState;

use super::poko_market::{tcg_pool, MarketDeps};
use super::{json_with_cors, parse_body};

/// Live TCGCSV `latest_prices.snapshot_timestamp` is ISO-8601 text
/// (`2026-12-19T20:06:21+0000`), not `timestamptz`. `::date` already works on
/// that text (single-card quotes succeeded live); the list/arbitrage filter
/// must cast before comparing to a timestamp.
const TCG_CARD_PRICES_SQL: &str = "select l.product_id::text as product_id, p.subtype, \
                p.market_price::float8 as market_price, p.low_price::float8 as low_price, \
                p.mid_price::float8 as mid_price, \
                p.snapshot_timestamp::date::text as as_of \
           from pokoin_product_links l \
           join latest_prices p using (product_id) \
          where l.active and l.game = $1 and l.card_id = $2::bigint";

const TCG_LIST_PRICES_SQL: &str =
    "select l.card_id::text as card_id, l.product_id::text as product_id, p.subtype, \
                p.market_price::float8 as market_price, p.low_price::float8 as low_price, \
                p.mid_price::float8 as mid_price, \
                p.snapshot_timestamp::date::text as as_of \
           from pokoin_product_links l \
           join latest_prices p using (product_id) \
          where l.active and l.game = $1 \
            and p.snapshot_timestamp::timestamptz >= (current_date - $2::int)::timestamptz";

/// `GET|POST /api/marketplace-prices` — Cardmarket and TCGplayer prices, no spreads.
pub async fn marketplace_prices(
    State(state): State<DomainState>,
    method: Method,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    serve_prices(state, method, headers, query, body).await
}

pub async fn market_prices_other() -> Response {
    json_with_cors(
        StatusCode::METHOD_NOT_ALLOWED,
        json!({ "error": "GET or POST only" }),
    )
}

async fn serve_prices(
    state: DomainState,
    method: Method,
    headers: HeaderMap,
    query: HashMap<String, String>,
    body: Bytes,
) -> Response {
    if method != Method::GET && method != Method::POST {
        return json_with_cors(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({ "error": "GET or POST only" }),
        );
    }
    let mut params = query_to_json(&query);
    if method == Method::POST {
        merge_object(&mut params, parse_body(&body));
    }
    let db = match state.marketplace_db() {
        Ok(db) => db,
        Err(_) => {
            return json_with_cors(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "ok": false, "error": "market query failed" }),
            );
        }
    };
    let pairs: Vec<(String, String)> = headers
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_string(), value.to_string()))
        })
        .collect();
    let game = crate::domain::marketplace_game::parse_game_from_request(
        &pairs,
        params.get("game").and_then(Json::as_str),
        None,
    );
    let deps = MarketDeps {
        db,
        tcg: tcg_pool(),
        game,
        now_ms: state.clock().now().timestamp_millis(),
    };
    let result = prices_tool(&deps, &params).await;
    match result {
        Ok(body) => {
            let status = body.get("status").and_then(Json::as_str).unwrap_or("ok");
            json_with_cors(status_for(status), body)
        }
        Err(error) => {
            tracing::error!(
                message = %error.message().chars().take(300).collect::<String>(),
                "marketplace-prices query failed"
            );
            json_with_cors(
                StatusCode::INTERNAL_SERVER_ERROR,
                json!({ "ok": false, "error": "market query failed" }),
            )
        }
    }
}

fn status_for(status: &str) -> StatusCode {
    match status {
        "invalid" => StatusCode::BAD_REQUEST,
        "not_found" => StatusCode::NOT_FOUND,
        "unsupported" | "unconfigured" => StatusCode::UNPROCESSABLE_ENTITY,
        _ => StatusCode::OK,
    }
}

fn query_to_json(query: &HashMap<String, String>) -> Json {
    let mut map = Map::new();
    for (key, value) in query {
        map.insert(key.clone(), json!(value));
    }
    Json::Object(map)
}

fn merge_object(target: &mut Json, extra: Json) {
    let Some(extra) = extra.as_object() else {
        return;
    };
    let Some(target) = target.as_object_mut() else {
        return;
    };
    for (key, value) in extra {
        target.insert(key.clone(), value.clone());
    }
}

/// Pricing API / Poko `market_prices`: both datasets, no spread maths.
pub async fn prices_tool(deps: &MarketDeps, params: &Json) -> Result<Json> {
    let mut filters = match filters_from_params(params) {
        Ok(filters) => filters,
        Err(error) => return Ok(json!({ "ok": false, "status": "invalid", "error": error })),
    };
    // Price reads return the stored quotes. Realistic ranking belongs to
    // `compute_arbitrage`, not to this data endpoint.
    if params.get("realistic").is_none() {
        filters.realistic = false;
        filters.min_offers = 0;
        filters.min_price_eur = 0.0;
    }
    let fx = match load_fx(&deps.db, &today_iso(deps.now_ms)).await? {
        Some(fx) => fx,
        None => {
            return Ok(json!({
                "ok": false,
                "status": "unsupported",
                "error": "no fresh EUR/USD rate",
            }));
        }
    };
    let card_id = text_param(params, "cardId", 40);
    let query = text_param(params, "query", 120);
    if card_id.is_empty() && query.is_empty() {
        return list_prices(deps, &filters, &fx).await;
    }
    let card = match resolve_card(deps, params).await? {
        Ok(card) => card,
        Err(body) => return Ok(body),
    };
    let cardmarket = quote_cardmarket(deps, &card, &filters, &fx).await?;
    let tcgplayer = quote_tcgplayer(deps, &card, &filters, &fx).await?;
    Ok(json!({
        "ok": true,
        "status": "ok",
        "card": card,
        "language": filters.language,
        "condition": filters.condition,
        "fx": fx.to_json(),
        "cardmarket": cardmarket_block(cardmarket.as_ref(), &filters),
        "tcgplayer": tcgplayer_block(tcgplayer.as_ref()),
        "dataNote": "Cardmarket prices are EUR. TCGplayer prices are USD. fx.eurUsd is the stored ECB rate. This endpoint returns prices only; it does not compute a spread.",
    }))
}

async fn list_prices(deps: &MarketDeps, filters: &ArbFilters, fx: &FxRate) -> Result<Json> {
    let today = today_iso(deps.now_ms);
    let rows = load_price_rows(deps, filters, fx, &today).await?;
    let limit = filters
        .limit
        .clamp(1, crate::domain::cross_market::MAX_LIMIT) as usize;
    let cards: Vec<Json> = rows
        .into_iter()
        .take(limit)
        .map(|row| {
            json!({
                "cardId": row.card_id,
                "name": row.name,
                "setName": row.set_name,
                "cardNumber": row.card_number,
                "path": row.path,
                "cardmarket": row.cardmarket.to_json(),
                "tcgplayer": row.tcgplayer.to_json(),
            })
        })
        .collect();
    Ok(json!({
        "ok": true,
        "status": "ok",
        "today": today,
        "language": filters.language,
        "condition": filters.condition,
        "fx": fx.to_json(),
        "cards": cards,
        "count": cards.len(),
        "dataNote": "Each row is one printing with its Cardmarket EUR quote and TCGplayer USD quote. No spread is computed here.",
    }))
}

/// Poko Rust tool: load both price datasets, then compute spreads, FX,
/// liquidity filters and ranking. Not an HTTP arbitrage endpoint.
pub async fn compute_arbitrage_tool(deps: &MarketDeps, params: &Json) -> Result<Json> {
    let filters = match filters_from_params(params) {
        Ok(filters) => filters,
        Err(error) => return Ok(json!({ "ok": false, "status": "invalid", "error": error })),
    };
    if deps.tcg.is_none() {
        return Ok(json!({
            "ok": false,
            "status": "unconfigured",
            "error": "TCGplayer history unavailable.",
        }));
    }
    let today = today_iso(deps.now_ms);
    let fx = match load_fx(&deps.db, &today).await? {
        Some(fx) => fx,
        None => {
            return Ok(json!({
                "ok": false,
                "status": "unsupported",
                "error": "no fresh EUR/USD rate",
            }));
        }
    };
    let priced = load_price_rows(deps, &filters, &fx, &today).await?;
    let cards = rank_priced_rows(priced, &filters);
    Ok(json!({
        "ok": true,
        "status": "ok",
        "today": today,
        "language": filters.language,
        "condition": filters.condition,
        "buyMarket": filters.buy_market,
        "sellMarket": filters.sell_market,
        "sort": filters.sort.as_str(),
        "limit": filters.limit,
        "realistic": filters.realistic,
        "minPriceEur": filters.min_price_eur,
        "minOffers": filters.min_offers,
        "fx": fx.to_json(),
        "cards": cards.iter().map(JoinedCard::to_json).collect::<Vec<_>>(),
        "count": cards.len(),
        "dataNote": "Poko loaded Cardmarket and TCGplayer prices, converted USD with fx.eurUsd, dropped stale or thin listings, and ranked the remaining spreads. Spreads ignore fees and shipping.",
    }))
}

async fn resolve_card(deps: &MarketDeps, params: &Json) -> Result<std::result::Result<Json, Json>> {
    let card_id = text_param(params, "cardId", 40);
    if !card_id.is_empty() && card_id.bytes().all(|byte| byte.is_ascii_digit()) {
        let rows = query_rows(
            &deps.db,
            "select s.card_id, s.ct_id, s.name, s.set_name, s.artist, s.item_kind, \
                    coalesce(nullif(c.card_number, ''), '') as card_number \
               from marketplace_search_candidates s \
               left join marketplace_cards c on c.card_id = s.card_id \
              where s.card_id = $1::bigint limit 1",
            &[SqlParam::Text(card_id)],
        )
        .await?;
        let Some(row) = rows.first() else {
            return Ok(Err(json!({
                "ok": false,
                "status": "not_found",
                "error": "unknown cardId",
            })));
        };
        return Ok(Ok(candidate_from_row(row)));
    }
    let query = text_param(params, "query", 120);
    if query.is_empty() {
        return Ok(Err(json!({
            "ok": false,
            "status": "invalid",
            "error": "cardId or query required",
        })));
    }
    // Reuse the Poko resolver so a name/set/number query lands on one printing.
    let resolved = crate::handlers::poko_market::resolve_card_tool(&deps.db, params).await?;
    let status = resolved.get("status").and_then(Json::as_str).unwrap_or("");
    if status != "ok" {
        let mut body = resolved.as_object().cloned().unwrap_or_default();
        body.insert("ok".into(), json!(status != "invalid"));
        return Ok(Err(Json::Object(body)));
    }
    let card = resolved
        .get("candidates")
        .and_then(Json::as_array)
        .and_then(|candidates| candidates.first())
        .cloned()
        .unwrap_or_else(|| json!({}));
    Ok(Ok(card))
}

async fn quote_cardmarket(
    deps: &MarketDeps,
    card: &Json,
    filters: &ArbFilters,
    fx: &FxRate,
) -> Result<Option<SideQuote>> {
    let Some(blueprint_id) = card.get("blueprintId").and_then(Json::as_i64) else {
        return Ok(None);
    };
    let products = cm_products_for_blueprints(&deps.db, &[blueprint_id]).await?;
    if products.is_empty() {
        return Ok(None);
    }
    if let Some(floor) = best_cm_floor(&deps.db, &products, filters).await? {
        return Ok(cardmarket_quote(
            fx,
            crate::domain::cross_market::CardmarketQuoteInput {
                native_eur: floor.eur,
                metric: "languageFloor",
                as_of: &floor.as_of,
                language_specific: true,
                condition_specific: true,
                offers: floor.offers,
                product_id: Some(floor.product_id.to_string()),
            },
        ));
    }
    if filters.realistic && !filters.language.is_empty() {
        // Realistic English (or other language) quotes need a language floor.
        // The guide is language-blind, so it is only a fallback when the caller
        // turned realistic off.
        return Ok(None);
    }
    guide_quote(&deps.db, &deps.game, &products, filters, fx).await
}

async fn quote_tcgplayer(
    deps: &MarketDeps,
    card: &Json,
    filters: &ArbFilters,
    fx: &FxRate,
) -> Result<Option<SideQuote>> {
    let Some(tcg) = deps.tcg.as_ref() else {
        return Ok(None);
    };
    let card_id = field(card, "cardId");
    if card_id.is_empty() {
        return Ok(None);
    }
    let rows = query_rows(
        tcg,
        TCG_CARD_PRICES_SQL,
        &[SqlParam::Text(deps.game.clone()), SqlParam::Text(card_id)],
    )
    .await?;
    pick_tcg_quote(&rows, filters, fx)
}

struct PriceRow {
    card_id: String,
    name: String,
    set_name: String,
    card_number: String,
    path: String,
    cardmarket: SideQuote,
    tcgplayer: SideQuote,
}

fn cardmarket_block(quote: Option<&SideQuote>, filters: &ArbFilters) -> Json {
    match quote {
        Some(quote) => {
            let mut body = quote.to_json();
            if let Some(object) = body.as_object_mut() {
                object.insert("language".into(), json!(filters.language));
                object.insert("condition".into(), json!(filters.condition));
            }
            body
        }
        None => Json::Null,
    }
}

fn tcgplayer_block(quote: Option<&SideQuote>) -> Json {
    quote.map(SideQuote::to_json).unwrap_or(Json::Null)
}

fn rank_priced_rows(rows: Vec<PriceRow>, filters: &ArbFilters) -> Vec<JoinedCard> {
    let mut joined = Vec::new();
    for row in rows {
        if filters.realistic && !offers_meet_floor(row.cardmarket.offers, filters.min_offers, true)
        {
            continue;
        }
        let Some(spread) = pick_spread(
            &row.cardmarket,
            &row.tcgplayer,
            filters.buy_market.as_deref(),
            filters.sell_market.as_deref(),
        ) else {
            continue;
        };
        if !is_realistic_spread(&spread, filters) {
            continue;
        }
        joined.push(JoinedCard {
            card_id: row.card_id,
            name: row.name,
            set_name: row.set_name,
            card_number: row.card_number,
            path: row.path,
            cardmarket: row.cardmarket,
            tcgplayer: row.tcgplayer,
            spread,
        });
    }
    sort_joined(&mut joined, filters.sort);
    take_limit(joined, filters.limit)
}

async fn load_price_rows(
    deps: &MarketDeps,
    filters: &ArbFilters,
    fx: &FxRate,
    today: &str,
) -> Result<Vec<PriceRow>> {
    let Some(tcg) = deps.tcg.as_ref() else {
        return Ok(Vec::new());
    };
    let tcg_rows = query_rows(
        tcg,
        TCG_LIST_PRICES_SQL,
        &[
            SqlParam::Text(deps.game.clone()),
            SqlParam::Int(filters.max_age_days.clamp(1, TCG_MAX_AGE_DAYS)),
        ],
    )
    .await?;
    if tcg_rows.is_empty() {
        return Ok(Vec::new());
    }

    let mut tcg_by_card: HashMap<String, Vec<Json>> = HashMap::new();
    let mut card_ids: Vec<i64> = Vec::new();
    for row in tcg_rows {
        let card_id = row_text(&row, "card_id");
        if card_id.is_empty() {
            continue;
        }
        if let Ok(id) = card_id.parse::<i64>() {
            if !card_ids.contains(&id) {
                card_ids.push(id);
            }
        }
        tcg_by_card.entry(card_id).or_default().push(row);
    }
    if card_ids.is_empty() {
        return Ok(Vec::new());
    }

    let catalog = catalog_by_ids(&deps.db, &card_ids).await?;
    let mut blueprint_ids: Vec<i64> = catalog
        .values()
        .filter_map(|card| card.get("blueprintId").and_then(Json::as_i64))
        .collect();
    blueprint_ids.sort_unstable();
    blueprint_ids.dedup();
    let products_by_blueprint = cm_product_map(&deps.db, &blueprint_ids).await?;
    let mut all_products: Vec<i64> = products_by_blueprint.values().flatten().copied().collect();
    all_products.sort_unstable();
    all_products.dedup();

    let floors = cm_floors_by_product(&deps.db, &all_products, filters).await?;
    let guides = if filters.realistic {
        HashMap::new()
    } else {
        cm_guides_by_product(&deps.db, &deps.game, &all_products, today).await?
    };

    let mut rows = Vec::new();
    for (card_id, card) in catalog {
        let Some(blueprint_id) = card.get("blueprintId").and_then(Json::as_i64) else {
            continue;
        };
        let Some(products) = products_by_blueprint.get(&blueprint_id) else {
            continue;
        };
        let Some(tcg_rows) = tcg_by_card.get(&card_id) else {
            continue;
        };
        let Some(tcgplayer) = pick_tcg_quote(tcg_rows, filters, fx)? else {
            continue;
        };
        let cardmarket = if let Some(floor) = best_floor_among(products, &floors, filters) {
            cardmarket_quote(
                fx,
                crate::domain::cross_market::CardmarketQuoteInput {
                    native_eur: floor.eur,
                    metric: "languageFloor",
                    as_of: &floor.as_of,
                    language_specific: true,
                    condition_specific: true,
                    offers: floor.offers,
                    product_id: Some(floor.product_id.to_string()),
                },
            )
        } else if !filters.realistic {
            best_guide_among(products, &guides, filters, fx)
        } else {
            None
        };
        let Some(cardmarket) = cardmarket else {
            continue;
        };
        rows.push(PriceRow {
            card_id: card_id.clone(),
            name: field(&card, "name"),
            set_name: field(&card, "setName"),
            card_number: field(&card, "cardNumber"),
            path: field(&card, "path"),
            cardmarket,
            tcgplayer,
        });
    }
    rows.sort_by(|left, right| left.card_id.cmp(&right.card_id));
    Ok(rows)
}

#[derive(Clone)]
struct CmFloor {
    product_id: i64,
    eur: f64,
    offers: Option<i64>,
    as_of: String,
}

#[derive(Clone)]
struct CmGuide {
    trend: Option<f64>,
    low: Option<f64>,
    trend_foil: Option<f64>,
    low_foil: Option<f64>,
    as_of: String,
}

async fn best_cm_floor(
    db: &MarketplaceDb,
    products: &[i64],
    filters: &ArbFilters,
) -> Result<Option<CmFloor>> {
    let floors = cm_floors_by_product(db, products, filters).await?;
    Ok(best_floor_among(products, &floors, filters))
}

fn best_floor_among(
    products: &[i64],
    floors: &HashMap<i64, CmFloor>,
    filters: &ArbFilters,
) -> Option<CmFloor> {
    let mut best: Option<CmFloor> = None;
    for product in products {
        let Some(floor) = floors.get(product) else {
            continue;
        };
        if !offers_meet_floor(floor.offers, filters.min_offers, filters.realistic) {
            continue;
        }
        match &best {
            Some(current) if current.eur <= floor.eur => {}
            _ => best = Some(floor.clone()),
        }
    }
    best
}

fn best_guide_among(
    products: &[i64],
    guides: &HashMap<i64, CmGuide>,
    filters: &ArbFilters,
    fx: &FxRate,
) -> Option<SideQuote> {
    let mut best: Option<SideQuote> = None;
    for product in products {
        let Some(guide) = guides.get(product) else {
            continue;
        };
        let (native, metric) = if filters.reverse {
            (guide.trend_foil.or(guide.low_foil), "trendFoil")
        } else {
            (guide.trend.or(guide.low), "trend")
        };
        let Some(native) = native.filter(|value| *value > 0.0) else {
            continue;
        };
        let Some(quote) = cardmarket_quote(
            fx,
            crate::domain::cross_market::CardmarketQuoteInput {
                native_eur: native,
                metric,
                as_of: &guide.as_of,
                language_specific: false,
                condition_specific: false,
                offers: None,
                product_id: Some(product.to_string()),
            },
        ) else {
            continue;
        };
        match &best {
            Some(current) if current.eur <= quote.eur => {}
            _ => best = Some(quote),
        }
    }
    best
}

async fn guide_quote(
    db: &MarketplaceDb,
    game: &str,
    products: &[i64],
    filters: &ArbFilters,
    fx: &FxRate,
) -> Result<Option<SideQuote>> {
    let today = chrono::Utc::now().date_naive().to_string();
    let guides = cm_guides_by_product(db, game, products, &today).await?;
    Ok(best_guide_among(products, &guides, filters, fx))
}

fn pick_tcg_quote(rows: &[Json], filters: &ArbFilters, fx: &FxRate) -> Result<Option<SideQuote>> {
    let mut matched: Vec<&Json> = rows
        .iter()
        .filter(|row| {
            subtype_matches(
                &row_text(row, "subtype"),
                filters.reverse,
                filters.first_edition,
            )
        })
        .collect();
    if matched.is_empty() {
        matched = rows.iter().collect();
    }
    matched.sort_by_key(|row| subtype_rank(&row_text(row, "subtype")));
    for row in matched {
        let market = row
            .get("market_price")
            .and_then(Json::as_f64)
            .unwrap_or(0.0);
        let low = row.get("low_price").and_then(Json::as_f64).unwrap_or(0.0);
        // Buy-side executable price is the low; the ranking sell-side uses market.
        let native = if market > 0.0 { market } else { low };
        if native <= 0.0 {
            continue;
        }
        let as_of = row_text(row, "as_of");
        if as_of.is_empty() {
            continue;
        }
        return Ok(tcgplayer_quote(
            native,
            fx,
            if market > 0.0 {
                "marketPrice"
            } else {
                "lowPrice"
            },
            &as_of,
            Some(row_text(row, "subtype")),
            Some(row_text(row, "product_id")),
        ));
    }
    Ok(None)
}

async fn catalog_by_ids(db: &MarketplaceDb, ids: &[i64]) -> Result<HashMap<String, Json>> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(800) {
        let rows = query_rows(
            db,
            "select s.card_id, s.ct_id, s.name, s.set_name, s.artist, s.item_kind, \
                    coalesce(nullif(c.card_number, ''), '') as card_number \
               from marketplace_search_candidates s \
               left join marketplace_cards c on c.card_id = s.card_id \
              where s.card_id = any($1::bigint[]) \
                and s.item_kind <> 'product'",
            &[SqlParam::IntArray(chunk.to_vec())],
        )
        .await?;
        for row in rows {
            let card = candidate_from_row(&row);
            let id = field(&card, "cardId");
            if !id.is_empty() {
                out.insert(id, card);
            }
        }
    }
    Ok(out)
}

async fn cm_products_for_blueprints(db: &MarketplaceDb, blueprint_ids: &[i64]) -> Result<Vec<i64>> {
    let map = cm_product_map(db, blueprint_ids).await?;
    let mut products: Vec<i64> = map.into_values().flatten().collect();
    products.sort_unstable();
    products.dedup();
    Ok(products)
}

async fn cm_product_map(
    db: &MarketplaceDb,
    blueprint_ids: &[i64],
) -> Result<HashMap<i64, Vec<i64>>> {
    let mut out: HashMap<i64, Vec<i64>> = HashMap::new();
    if blueprint_ids.is_empty() {
        return Ok(out);
    }
    for chunk in blueprint_ids.chunks(800) {
        let rows = query_rows(
            db,
            "select b.id as blueprint_id, cm.id as id_product \
               from public.cardtrader_pokemon_blueprints b \
               cross join lateral jsonb_array_elements_text( \
                   case when jsonb_typeof(b.card_market_ids) = 'array' \
                        then b.card_market_ids else '[]'::jsonb end \
                 ) cm(id) \
              where b.id = any($1::bigint[])",
            &[SqlParam::IntArray(chunk.to_vec())],
        )
        .await?;
        for row in rows {
            let blueprint = row
                .get("blueprint_id")
                .and_then(Json::as_i64)
                .or_else(|| row_text(&row, "blueprint_id").parse().ok())
                .unwrap_or(0);
            if blueprint <= 0 {
                continue;
            }
            let ids = cm_product_ids(std::slice::from_ref(&row));
            out.entry(blueprint).or_default().extend(ids);
        }
    }
    for products in out.values_mut() {
        products.sort_unstable();
        products.dedup();
    }
    Ok(out)
}

async fn cm_floors_by_product(
    db: &MarketplaceDb,
    products: &[i64],
    filters: &ArbFilters,
) -> Result<HashMap<i64, CmFloor>> {
    let mut merged: HashMap<(i64, String, String), (i64, CmFloor)> = HashMap::new();
    if products.is_empty() {
        return Ok(HashMap::new());
    }
    let finish = if filters.reverse { "Y" } else { "N" };
    let first = if filters.first_edition { "Y" } else { "N" };
    for chunk in products.chunks(800) {
        let params = [SqlParam::IntArray(chunk.to_vec())];
        let engine = query_rows(
            db,
            "select m.cm_product_id, m.seller_type, m.condition, m.language, m.finish, \
                    m.first_edition, m.min_cents::bigint as min_cents, m.offers, \
                    m.observed_at::date::text as day, \
                    extract(epoch from m.observed_at)::bigint as observed_epoch \
               from cm_prices.current_minimums m \
              where m.cm_product_id = any($1::bigint[]) \
                and m.min_cents > 0 \
                and m.observed_at >= (current_date - 15)::timestamptz",
            &params,
        )
        .await
        .unwrap_or_default();
        let legacy = query_rows(
            db,
            "select m.cm_product_id, m.seller_type, m.condition, m.language, m.finish, \
                    m.first_edition, m.min_cents::bigint as min_cents, m.offers, \
                    m.observed_at::date::text as day, \
                    extract(epoch from m.observed_at)::bigint as observed_epoch \
               from public.cardmarket_offer_minimums m \
              where m.cm_product_id = any($1::bigint[]) \
                and m.min_cents > 0 \
                and m.observed_at >= (current_date - $2::int)::timestamptz",
            &[
                SqlParam::IntArray(chunk.to_vec()),
                SqlParam::Int(filters.max_age_days),
            ],
        )
        .await
        .unwrap_or_default();
        for row in engine.into_iter().chain(legacy) {
            let language = row_text(&row, "language").to_ascii_uppercase();
            let condition = row_text(&row, "condition");
            let row_finish = row_text(&row, "finish");
            let row_first = row_text(&row, "first_edition");
            if language != filters.language && language != "*" {
                continue;
            }
            if condition != filters.condition && condition != "*" {
                continue;
            }
            if row_finish != finish && row_finish != "*" {
                continue;
            }
            if row_first != first && row_first != "*" {
                continue;
            }
            // Prefer an exact language/condition facet over a '*' wildcard.
            if filters.realistic && (language == "*" || condition == "*") {
                continue;
            }
            let product_id = row
                .get("cm_product_id")
                .and_then(Json::as_i64)
                .or_else(|| row_text(&row, "cm_product_id").parse().ok())
                .unwrap_or(0);
            let cents = row.get("min_cents").and_then(Json::as_i64).unwrap_or(0);
            let Some(eur) = cents_to_eur(cents) else {
                continue;
            };
            let offers = row.get("offers").and_then(Json::as_i64);
            let as_of = row_text(&row, "day");
            let epoch = row
                .get("observed_epoch")
                .and_then(Json::as_i64)
                .unwrap_or(0);
            let seller = row_text(&row, "seller_type");
            let key = (
                product_id,
                seller,
                format!("{language}:{condition}:{row_finish}:{row_first}"),
            );
            match merged.get(&key) {
                Some((seen, _)) if *seen >= epoch => {}
                _ => {
                    merged.insert(
                        key,
                        (
                            epoch,
                            CmFloor {
                                product_id,
                                eur,
                                offers,
                                as_of,
                            },
                        ),
                    );
                }
            }
        }
    }
    // Cheapest remaining floor per product, preferring exact language rows.
    let mut by_product: HashMap<i64, CmFloor> = HashMap::new();
    for ((product_id, _, _), (_, floor)) in merged {
        match by_product.get(&product_id) {
            Some(current) if current.eur <= floor.eur => {}
            _ => {
                by_product.insert(product_id, floor);
            }
        }
    }
    Ok(by_product)
}

async fn cm_guides_by_product(
    db: &MarketplaceDb,
    game: &str,
    products: &[i64],
    today: &str,
) -> Result<HashMap<i64, CmGuide>> {
    let mut out = HashMap::new();
    if products.is_empty() {
        return Ok(out);
    }
    let run_ok = query_rows(
        db,
        "select day::text as day from public.cardmarket_price_guide_runs \
          where game = $1 and day >= ($2::date - $3::int) \
          order by day desc limit 1",
        &[
            SqlParam::Text(game.to_string()),
            SqlParam::Text(today.to_string()),
            SqlParam::Int(CM_GUIDE_MAX_AGE_DAYS),
        ],
    )
    .await?;
    if run_ok.is_empty() {
        return Ok(out);
    }
    for chunk in products.chunks(800) {
        let rows = query_rows(
            db,
            "select distinct on (id_product) id_product, day::text as day, \
                    trend::float8 as trend, low::float8 as low, \
                    trend_foil::float8 as trend_foil, low_foil::float8 as low_foil \
               from public.cardmarket_price_guide \
              where game = $1 and id_product = any($2::bigint[]) \
              order by id_product, day desc",
            &[
                SqlParam::Text(game.to_string()),
                SqlParam::IntArray(chunk.to_vec()),
            ],
        )
        .await?;
        for row in rows {
            let product = row
                .get("id_product")
                .and_then(Json::as_i64)
                .or_else(|| row_text(&row, "id_product").parse().ok())
                .unwrap_or(0);
            if product <= 0 {
                continue;
            }
            out.insert(
                product,
                CmGuide {
                    trend: positive(row.get("trend")),
                    low: positive(row.get("low")),
                    trend_foil: positive(row.get("trend_foil")),
                    low_foil: positive(row.get("low_foil")),
                    as_of: row_text(&row, "day"),
                },
            );
        }
    }
    Ok(out)
}

async fn load_fx(db: &MarketplaceDb, today: &str) -> Result<Option<FxRate>> {
    let rows = query_rows(
        db,
        "select day::text as day, rate::float8 as rate from public.fx_rates_daily \
          where base = 'EUR' and quote = 'USD' and day <= $1::date \
            and day >= ($1::date - $2::int) \
          order by day desc limit 1",
        &[
            SqlParam::Text(today.to_string()),
            SqlParam::Int(FX_MAX_AGE_DAYS),
        ],
    )
    .await?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let day = row_text(row, "day");
    let rate = row.get("rate").and_then(Json::as_f64).unwrap_or(0.0);
    if day.is_empty() || rate <= 0.0 {
        return Ok(None);
    }
    Ok(Some(FxRate { day, eur_usd: rate }))
}

async fn query_rows(db: &MarketplaceDb, sql: &str, params: &[SqlParam]) -> Result<Vec<Json>> {
    db.query_json(sql, params).await.map_err(ApiError::from)
}

fn field(card: &Json, key: &str) -> String {
    card.get(key)
        .and_then(|value| match value {
            Json::String(text) => Some(text.clone()),
            Json::Number(number) => Some(number.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

fn text_param(params: &Json, key: &str, max: usize) -> String {
    crate::domain::poko_market_math::clean_text(
        params.get(key).and_then(Json::as_str).unwrap_or(""),
        max,
    )
}

fn positive(value: Option<&Json>) -> Option<f64> {
    value.and_then(Json::as_f64).filter(|number| *number > 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::cross_market::ArbFilters;
    use serde_json::json;

    #[test]
    fn pick_tcg_quote_prefers_normal_market_price() {
        let fx = FxRate {
            day: "2026-12-18".into(),
            eur_usd: 1.1,
        };
        let rows = vec![
            json!({
                "product_id": "9",
                "subtype": "Reverse Holofoil",
                "market_price": 30.0,
                "low_price": 28.0,
                "as_of": "2026-12-18"
            }),
            json!({
                "product_id": "9",
                "subtype": "Holofoil",
                "market_price": 12.0,
                "low_price": 11.0,
                "as_of": "2026-12-18"
            }),
            json!({
                "product_id": "9",
                "subtype": "Normal",
                "market_price": 10.0,
                "low_price": 9.0,
                "as_of": "2026-12-18"
            }),
        ];
        let quote = pick_tcg_quote(&rows, &ArbFilters::default(), &fx)
            .unwrap()
            .expect("quote");
        assert_eq!(quote.subtype.as_deref(), Some("Normal"));
        assert!((quote.native - 10.0).abs() < 1e-9);
        assert!((quote.eur - (10.0 / 1.1)).abs() < 1e-9);
    }

    #[test]
    fn rank_priced_rows_computes_spreads_from_price_data() {
        let fx = FxRate {
            day: "2026-12-18".into(),
            eur_usd: 1.1,
        };
        let cheap = crate::domain::cross_market::cardmarket_quote(
            &fx,
            crate::domain::cross_market::CardmarketQuoteInput {
                native_eur: 10.0,
                metric: "languageFloor",
                as_of: "2026-12-18",
                language_specific: true,
                condition_specific: true,
                offers: Some(4),
                product_id: None,
            },
        )
        .unwrap();
        let dear = crate::domain::cross_market::tcgplayer_quote(
            16.5,
            &fx,
            "marketPrice",
            "2026-12-18",
            Some("Normal".into()),
            None,
        )
        .unwrap();
        let rows = vec![PriceRow {
            card_id: "1".into(),
            name: "Pikachu".into(),
            set_name: "Base".into(),
            card_number: "58/102".into(),
            path: "/marketplace/en/cards/1".into(),
            cardmarket: cheap,
            tcgplayer: dear,
        }];
        let filters = ArbFilters {
            min_price_eur: 2.0,
            ..ArbFilters::default()
        };
        let ranked = rank_priced_rows(rows, &filters);
        assert_eq!(ranked.len(), 1);
        assert!((ranked[0].spread.spread_eur - 5.0).abs() < 1e-9);
        assert_eq!(ranked[0].spread.buy_market, "cardmarket");
    }

    #[test]
    fn query_params_become_json_fields() {
        let mut query = HashMap::new();
        query.insert("language".into(), "EN".into());
        query.insert("limit".into(), "10".into());
        let json = query_to_json(&query);
        assert_eq!(json["language"], "EN");
        assert_eq!(json["limit"], "10");
    }

    #[test]
    fn tcg_price_queries_cast_text_snapshot_timestamp() {
        // quote_tcgplayer: `::date` on ISO-8601 text already succeeded live.
        assert!(TCG_CARD_PRICES_SQL.contains("p.snapshot_timestamp::date::text as as_of"));
        assert!(TCG_LIST_PRICES_SQL.contains("p.snapshot_timestamp::date::text as as_of"));
        // load_price_rows: live column is text, so compare only after timestamptz.
        assert!(TCG_LIST_PRICES_SQL.contains(
            "p.snapshot_timestamp::timestamptz >= (current_date - $2::int)::timestamptz"
        ));
        assert!(!TCG_LIST_PRICES_SQL.contains("p.snapshot_timestamp >= (current_date"));
    }
}
