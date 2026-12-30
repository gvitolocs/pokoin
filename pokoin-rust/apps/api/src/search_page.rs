use std::collections::HashMap;
use std::time::Instant;

use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use pokoin_search::{
    clean_print_language, clean_text, page_body, rank_rows, redis_required_query,
    redis_search_query, SearchRow,
};
use serde_json::json;

use crate::suggest::{cors, game_from};
use crate::AppState;

pub async fn options() -> Response {
    cors(StatusCode::NO_CONTENT, None, None, "").into_response()
}

pub async fn search_page(
    State(state): State<AppState>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Response {
    let path = uri.path_and_query().map(|pq| pq.as_str()).unwrap_or("");
    let query_string = path.split_once('?').map(|(_, q)| q).unwrap_or("");
    let params: Vec<(String, String)> =
        serde_urlencoded::from_str(query_string).unwrap_or_default();
    let param = |name: &str| {
        params
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    // Opt-in compact encoding; the default representation is unchanged.
    let wanted = crate::catalog_api::wanted(&headers, &uri);
    let game = game_from(&headers, param("game").or_else(|| param("marketplaceGame")));
    let query = clean_text(param("query").or_else(|| param("q")).unwrap_or(""), 180);
    let product_type = normalize_product_type(&clean_text(param("productType").unwrap_or(""), 60));
    let product_search_only = param("productSearchOnly") == Some("1");
    let include_facets = param("includeFacets") != Some("0");
    let lang_raw = clean_text(
        param("search_language")
            .or_else(|| param("lang"))
            .or_else(|| param("language"))
            .unwrap_or("en"),
        12,
    );
    let lang = if lang_raw.is_empty() {
        "en".into()
    } else {
        lang_raw
    };
    let limit = parse_limit(param("limit"), 100, 100);
    let offset = parse_offset(param("offset"));
    let print_language = clean_print_language(
        param("print_language")
            .or_else(|| param("printLanguage"))
            .unwrap_or("all"),
    );
    let Some(pool) = crate::catalog_api::game_pool(&state, &game).await else {
        return crate::catalog_api::response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({"error":"Marketplace database unavailable."}),
            "no-store",
        );
    };
    // One gate slot per request, held for the whole database section, for every
    // game: it sits behind `read_cache`, so a Redis hit or a coalesced follower
    // never reaches it, and a satellite fallback scan — the one path here that
    // can still touch the whole table — is bounded by the same door.
    let params = SearchParams {
        query: query.as_str(),
        game: game.as_str(),
        product_type: product_type.as_str(),
        product_only: product_search_only,
        lang: lang.as_str(),
        limit,
        offset,
        include_facets,
        print_language: print_language.as_str(),
    };
    let work = database_work(&state, &pool, wanted, &params);
    match state.search_page_gate.run(work).await {
        Ok(response) => response,
        Err(busy) => shed(busy.waited_ms, state.search_page_gate.slots()),
    }
}

/// The peak number of statements one search-page request runs at once on
/// `state.db`: `catalog_api::cards` fans four reads out in one `tokio::join!`
/// (`catalog_api.rs:71-76` — `cache_prices` plus the three `optional_rows` for
/// art shades, visual themes and language scans). `catalog_api::localize` joins
/// three (`catalog_api.rs:395-399`), `sql_search_page`'s id list is one
/// (`search_page.rs:390`) and `facets` is one (`search_page.rs:428-430`), so
/// four is the most this route can hold at a time.
pub(crate) const PARALLEL_STATEMENTS: u32 = 4;

/// What the gate sizes itself with when `POKOIN_RUST_SEARCH_PAGE_SLOTS` is 0 or
/// unset: half the catalogue pool divided by the statements one request runs at
/// once, with a floor of one slot rather than a door that admits nothing. It is
/// also the most the setting may ask for: a gate built from a larger number would
/// hold the whole pool (`apps/api/src/main.rs`, `bounded_gate`).
///
/// The floor is what leaves the reserve exact only from a pool of 8 up. The Pi's
/// pool of 16 gives 2 slots: two search-page requests hold 8 of its 16
/// connections between them, and a third waits at the gate instead of opening
/// more. An overflow pod with pool 6 gets the floor of 1 slot, and that one
/// request holds 4 statements at once — four of six connections, more than half.
/// So a pool of 8 or more is never more than half taken by search-page; a smaller
/// one is bounded by "one search-page request at a time", which with pool 6 or
/// below is a bigger share than the reserve asks. The floor stays: a gate of 0
/// slots sheds every search.
pub(crate) const fn default_slots(pool_max: u32) -> u32 {
    let slots = pool_max / 2 / PARALLEL_STATEMENTS;
    if slots == 0 {
        1
    } else {
        slots
    }
}

/// A shed request: `catalog_api::failure`'s shape, never stored anywhere, and
/// told when to come back. `catalog query failed` is not logged here — that
/// line means the database refused, and this request never reached it.
fn shed(waited_ms: u64, slots: u32) -> Response {
    tracing::warn!(
        route = "search-page",
        waited_ms,
        slots,
        "search-page shed: gate full"
    );
    let mut response = crate::catalog_api::response(
        StatusCode::SERVICE_UNAVAILABLE,
        json!({"error":"Marketplace search temporarily unavailable."}),
        "no-store",
    );
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from_static("2"));
    response
}

/// The request's own search parameters, as the database section needs them. The
/// gate runs that section as one function so a request holds one slot, and a
/// function needs the whole request to do it; gathering the parameters here keeps
/// the handover four arguments instead of a list the linter refuses.
#[derive(Clone, Copy)]
pub(crate) struct SearchParams<'a> {
    pub query: &'a str,
    pub game: &'a str,
    pub product_type: &'a str,
    pub product_only: bool,
    pub lang: &'a str,
    pub limit: i64,
    pub offset: i64,
    pub include_facets: bool,
    pub print_language: &'a str,
}

/// Everything after the pool is chosen: the SQL-only path, then the Redis
/// candidate fetch and every statement that follows it. One function so the gate
/// takes one slot per request and two slots are never held by the same request.
async fn database_work(
    state: &AppState,
    pool: &sqlx::PgPool,
    wanted: pokoin_api_common::compact::Wanted,
    params: &SearchParams<'_>,
) -> Response {
    let SearchParams {
        query,
        game,
        product_type,
        product_only,
        lang,
        limit,
        offset,
        include_facets,
        print_language,
    } = *params;
    if game != "pokemon" || product_only || product_type == "jumbo" || query.is_empty() {
        let quotes_pool = state.db.read().await.clone();
        return sql_search_page(
            wanted,
            pool,
            quotes_pool.as_ref(),
            query,
            game,
            product_type,
            product_only,
            lang,
            limit,
            offset,
            include_facets,
            print_language,
        )
        .await;
    }
    let started = Instant::now();
    let fetch_limit = (limit + 1).clamp(1, 101);
    let found = match filtered_candidates(
        state,
        pool,
        query,
        print_language,
        product_type,
        fetch_limit,
        offset,
    )
    .await
    {
        Ok(found) => found,
        Err(error) => {
            tracing::error!(%error, "redis search page failed");
            return crate::catalog_api::response(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({"error":"Marketplace search temporarily unavailable."}),
                "no-store",
            );
        }
    };
    state.meili_ms.fetch_add(
        started.elapsed().as_millis() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    let sql_started = Instant::now();
    let ids = found.hits.iter().map(|h| h.card_id).collect::<Vec<_>>();
    let raw = match crate::catalog_api::cards(pool, &ids, game).await {
        Ok(r) => r,
        Err(e) => return crate::catalog_api::failure(&e),
    };
    let raw_map: HashMap<i64, serde_json::Value> = raw
        .into_iter()
        .filter_map(|r| {
            Some((
                crate::catalog_api::positive_id(&pokoin_catalog::card::text(&r, &["card_id"]))?,
                r,
            ))
        })
        .collect();
    let mut rows = found
        .hits
        .iter()
        .enumerate()
        .filter_map(|(index, hit)| {
            raw_map
                .get(&hit.card_id)
                .map(|r| rank_record(r, hit.weight, index))
        })
        .collect::<Vec<_>>();
    state.sql_ms.fetch_add(
        sql_started.elapsed().as_millis() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
    if !product_type.is_empty() {
        rows.retain(|row| matches_product_type(&row.product_type, product_type));
    }
    // The window holds limit + 1 rows to detect hasMore. Rank only this page:
    // ranking the look-ahead row in would show it here and again on the next
    // page, and push one of this page's rows out of both.
    let fetched = rows.len();
    rows.truncate(limit as usize);
    rank_rows(&mut rows, query);
    let mut page_rows = rows
        .into_iter()
        .take(limit as usize)
        .filter_map(|row| raw_map.get(&row.card_id).cloned())
        .collect::<Vec<_>>();
    if let Err(error) = crate::catalog_api::localize(pool, &mut page_rows, lang, game).await {
        return crate::catalog_api::failure(&error);
    }
    let cards = page_rows
        .iter()
        .map(pokoin_catalog::react_record)
        .collect::<Vec<_>>();
    let mut body = page_body(
        query,
        game,
        product_type,
        false,
        lang,
        limit,
        offset,
        found.total,
        cards,
    );
    if include_facets {
        // Facets are an overlay on cards that already succeeded: a slow or failing
        // facet query leaves the empty overlay `page_body` built and the search
        // answers with its cards, instead of failing a request that had already
        // found them.
        match facets(pool, query, lang).await {
            Ok(products) => body["facets"]["products"] = serde_json::json!(products),
            Err(error) => tracing::warn!(%error, game = %game, "search facets degraded to none"),
        }
    }
    if let Some(flag) = body.get_mut("hasMore") {
        *flag = serde_json::json!(fetched as i64 > limit);
    }
    tracing::info!(
        redis_ms = started.elapsed().as_millis() as u64,
        rows = fetched,
        "search page"
    );
    let mut response = crate::catalog_api::response_c1(
        wanted,
        StatusCode::OK,
        body,
        "public, max-age=15, s-maxage=60, stale-while-revalidate=120",
    );
    response
        .headers_mut()
        .insert("x-pokoin-handler", "rust-search".parse().unwrap());
    response
}

struct Found {
    hits: Vec<Hit>,
    total: Option<i64>,
}

struct Hit {
    card_id: i64,
    weight: f64,
}

/// The readings of one search, in the order they are asked: a closing letter as the
/// card it names (`black bolt n`), then as an unfinished word (`charizard e`). The
/// first reading that finds a card answers every page, so paging never mixes the two.
fn query_readings(query: &str, print_language: &str) -> Vec<String> {
    redis_required_query(query, print_language)
        .into_iter()
        .chain([redis_search_query(query, print_language)])
        .filter(|text| !text.is_empty())
        .collect()
}

async fn redis_candidates(
    state: &AppState,
    text: &str,
    limit: i64,
    offset: i64,
) -> Result<Found, redis::RedisError> {
    let Some(mut conn) = state.redis.read().await.clone() else {
        return Err(redis::RedisError::from((
            redis::ErrorKind::IoError,
            "redis is not configured",
        )));
    };
    let reply: redis::Value = redis::cmd("FT.SEARCH")
        .arg(&state.config.redis_index)
        .arg(text)
        .arg("LIMIT")
        .arg(offset.max(0))
        .arg(limit.clamp(1, 1000))
        .arg("RETURN")
        .arg(3)
        .arg("card_id")
        .arg("search_weight")
        .arg("effective_print_bucket")
        .arg("DIALECT")
        .arg(2)
        .arg("TIMEOUT")
        .arg(800)
        .query_async(&mut conn)
        .await?;
    let rows = match reply {
        redis::Value::Array(rows) => rows,
        _ => Vec::new(),
    };
    let total = redis_int(rows.first()).unwrap_or(0);
    let mut hits = Vec::new();
    let mut index = 1;
    while index + 1 < rows.len() {
        let fields = redis_pairs(&rows[index + 1]);
        if let Some(card_id) = fields.get("card_id").and_then(|value| value.parse().ok()) {
            hits.push(Hit {
                card_id,
                weight: fields
                    .get("search_weight")
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0.0),
            });
        }
        index += 2;
    }
    Ok(Found {
        hits,
        total: Some(total),
    })
}

/// Candidate cap for a product-filtered page: one Redis call, then SQL.
const PRODUCT_CANDIDATES: i64 = 5000;

/// Every candidate for `text` with its relevance score, in one FT.SEARCH.
async fn redis_scored_candidates(
    state: &AppState,
    text: &str,
    cap: i64,
) -> Result<(Vec<(Hit, f64)>, i64), redis::RedisError> {
    let Some(mut conn) = state.redis.read().await.clone() else {
        return Err(redis::RedisError::from((
            redis::ErrorKind::IoError,
            "redis is not configured",
        )));
    };
    let reply: redis::Value = redis::cmd("FT.SEARCH")
        .arg(&state.config.redis_index)
        .arg(text)
        .arg("WITHSCORES")
        .arg("LIMIT")
        .arg(0)
        .arg(cap.clamp(1, 10_000))
        .arg("RETURN")
        .arg(2)
        .arg("card_id")
        .arg("search_weight")
        .arg("DIALECT")
        .arg(2)
        .arg("TIMEOUT")
        .arg(1500)
        .query_async(&mut conn)
        .await?;
    let rows = match reply {
        redis::Value::Array(rows) => rows,
        _ => Vec::new(),
    };
    let total = redis_int(rows.first()).unwrap_or(0);
    let mut hits = Vec::new();
    let mut index = 1;
    // WITHSCORES: key, score, fields per document.
    while index + 2 < rows.len() {
        let score = match &rows[index + 1] {
            redis::Value::BulkString(bytes) => {
                String::from_utf8_lossy(bytes).parse::<f64>().unwrap_or(0.0)
            }
            redis::Value::Double(value) => *value,
            redis::Value::SimpleString(text) => text.parse::<f64>().unwrap_or(0.0),
            _ => 0.0,
        };
        let fields = redis_pairs(&rows[index + 2]);
        if let Some(card_id) = fields.get("card_id").and_then(|value| value.parse().ok()) {
            let weight = fields
                .get("search_weight")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0.0);
            hits.push((Hit { card_id, weight }, score));
        }
        index += 3;
    }
    Ok((hits, total))
}

/// Score desc, then card id: FT.SEARCH breaks score ties differently on each
/// call, so offset pages must be cut from one deterministic order (otherwise a
/// card can show on two pages while another never shows).
fn stable_candidate_order(hits: &mut [(Hit, f64)]) {
    hits.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.card_id.cmp(&b.0.card_id)));
}

/// Candidates of the first reading of `query` that finds any.
async fn filtered_candidates(
    state: &AppState,
    pool: &sqlx::PgPool,
    query: &str,
    print_language: &str,
    product: &str,
    limit: i64,
    offset: i64,
) -> Result<Found, redis::RedisError> {
    let mut found = Found {
        hits: Vec::new(),
        total: Some(0),
    };
    for text in query_readings(query, print_language) {
        found = if product.is_empty() {
            redis_candidates(state, &text, limit, offset).await?
        } else {
            product_candidates(state, pool, &text, product, limit, offset).await?
        };
        // The total, not this page: a page past the end is empty in every reading.
        if found.total != Some(0) {
            break;
        }
    }
    Ok(found)
}

// Product constraints apply before pagination. The current Redis schema has
// no product TAG, so read every candidate once, filter the ids in SQL, then page.
async fn product_candidates(
    state: &AppState,
    pool: &sqlx::PgPool,
    text: &str,
    product: &str,
    limit: i64,
    offset: i64,
) -> Result<Found, redis::RedisError> {
    let (mut scored, redis_total) =
        redis_scored_candidates(state, text, PRODUCT_CANDIDATES).await?;
    let ids = scored
        .iter()
        .map(|(hit, _)| hit.card_id)
        .collect::<Vec<_>>();
    let allowed = if product == "card" {
        sqlx::query_scalar::<_, i64>(
            "select card_id from public.marketplace_search_candidates where card_id=any($1::bigint[]) and product_type in ('card', 'jumbo')",
        )
        .bind(&ids)
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_scalar::<_, i64>(
            "select card_id from public.marketplace_search_candidates where card_id=any($1::bigint[]) and product_type=$2",
        )
        .bind(&ids)
        .bind(product)
        .fetch_all(pool)
        .await
    }
    .map_err(|_| {
        redis::RedisError::from((
            redis::ErrorKind::IoError,
            "product filter database query failed",
        ))
    })?;
    let allowed: std::collections::HashSet<_> = allowed.into_iter().collect();
    let mut seen = std::collections::HashSet::new();
    scored.retain(|(hit, _)| allowed.contains(&hit.card_id) && seen.insert(hit.card_id));
    stable_candidate_order(&mut scored);
    let total = if redis_total <= PRODUCT_CANDIDATES {
        Some(scored.len() as i64)
    } else {
        None
    };
    Ok(Found {
        hits: scored
            .into_iter()
            .map(|(hit, _)| hit)
            .skip(offset.max(0) as usize)
            .take(limit as usize)
            .collect(),
        total,
    })
}

fn rank_record(row: &serde_json::Value, weight: f64, order: usize) -> SearchRow {
    use pokoin_catalog::card::{number, text};
    // PH-C051: the batch ask / bid / offers were stamped onto the row (snake_case)
    // by `catalog_api::cards` from the shared marketplace_tile_quote function; surface
    // them camelCase for the tile, only when a concrete ask or bid is present.
    let quote = {
        let mut map = serde_json::Map::new();
        let put_str =
            |key: &str, snake: &str, map: &mut serde_json::Map<String, serde_json::Value>| {
                let v = text(row, &[snake]);
                if !v.is_empty() {
                    map.insert(key.into(), serde_json::Value::String(v));
                }
            };
        let put_num =
            |key: &str, snake: &str, map: &mut serde_json::Map<String, serde_json::Value>| {
                if row.get(snake).is_some_and(|v| v.is_number()) {
                    map.insert(key.into(), row[snake].clone());
                }
            };
        put_str("askListingId", "ask_listing_id", &mut map);
        put_num("askPricePkn", "ask_price_pkn", &mut map);
        put_str("askCondition", "ask_condition", &mut map);
        put_str("askLanguage", "ask_language", &mut map);
        put_num("offers", "offers", &mut map);
        put_num("bidPkn", "bid_pkn", &mut map);
        put_num("bids", "bids", &mut map);
        put_str("bidCondition", "bid_condition", &mut map);
        put_str("bidLanguage", "bid_language", &mut map);
        put_num("trendPct", "trend_pct", &mut map);
        put_str("trendFacet", "trend_facet", &mut map);
        put_num("trendRecentDays", "trend_recent_days", &mut map);
        put_num("trendBaselineDays", "trend_baseline_days", &mut map);
        // The sold median a tile with no ask shows ("Last sold"). The candidate
        // row carries it snake_case from `apply_sold_trends_snake`; a payload
        // that already projected it may spell it camelCase. Only a positive
        // figure travels, exactly as `react_record` does.
        if let Some(median) = row
            .get("median_sold_eur")
            .or_else(|| row.get("medianSoldEur"))
            .filter(|value| value.as_f64().is_some_and(|n| n.is_finite() && n > 0.0))
        {
            map.insert("medianSoldEur".into(), median.clone());
        }
        if map.is_empty() {
            None
        } else {
            Some(serde_json::Value::Object(map))
        }
    };
    SearchRow {
        card_id: number(row, &["card_id"]) as i64,
        ct_id: Some(number(row, &["ct_id"]) as i64).filter(|i| *i > 0),
        name: text(row, &["name"]),
        set_name: text(row, &["set_name"]),
        card_number: text(row, &["card_number"]),
        rarity: text(row, &["rarity"]),
        item_kind: text(row, &["item_kind"]),
        product_type: text(row, &["product_type"]),
        image_url: text(row, &["image_url"]),
        cdn_image_url: text(row, &["cdn_image_url"]),
        preview_image_url: text(row, &["preview_image_url"]),
        homepage_image_url: text(row, &["homepage_image_url"]),
        artist: text(row, &["artist"]),
        illustrator: text(row, &["illustrator"]),
        nationality: text(row, &["nationality"]),
        product_variant: text(row, &["product_variant"]),
        emoji: text(row, &["emoji"]),
        search_weight: weight,
        redis_order: order,
        price: Some(number(row, &["lowest_price_pkn"])).filter(|p| *p > 0.),
        stock: number(row, &["listed_quantity"]) as i64,
        has_cardtrader: row["has_cardtrader_listing"].as_bool().unwrap_or(false),
        eligible_count: number(row, &["cardtrader_eligible_listing_count"]) as i64,
        quote,
    }
}

fn parse_limit(value: Option<&str>, fallback: i64, max: i64) -> i64 {
    let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return fallback;
    };
    let Ok(limit) = raw.parse::<f64>() else {
        return fallback;
    };
    if !limit.is_finite() {
        return fallback;
    }
    (limit.trunc() as i64).clamp(1, max)
}

fn parse_offset(value: Option<&str>) -> i64 {
    let Some(raw) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return 0;
    };
    let Ok(offset) = raw.parse::<f64>() else {
        return 0;
    };
    if !offset.is_finite() || offset < 0.0 {
        return 0;
    }
    (offset.trunc() as i64).min(10_000)
}

fn redis_int(value: Option<&redis::Value>) -> Option<i64> {
    match value {
        Some(redis::Value::Int(number)) => Some(*number),
        Some(redis::Value::BulkString(bytes)) => String::from_utf8_lossy(bytes).parse().ok(),
        _ => None,
    }
}

fn redis_string(value: &redis::Value) -> String {
    match value {
        redis::Value::BulkString(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        redis::Value::SimpleString(text) => text.clone(),
        redis::Value::Int(number) => number.to_string(),
        redis::Value::Double(number) => number.to_string(),
        _ => String::new(),
    }
}

fn redis_pairs(value: &redis::Value) -> HashMap<String, String> {
    let rows = match value {
        redis::Value::Array(rows) => rows,
        _ => return HashMap::new(),
    };
    let mut out = HashMap::new();
    let mut index = 0;
    while index + 1 < rows.len() {
        out.insert(redis_string(&rows[index]), redis_string(&rows[index + 1]));
        index += 2;
    }
    out
}

/// The indexed pass of a satellite page: `condition` picks the candidates, the tokens
/// filter them exactly. `$1` phrase, `$2` its literal pattern, `$3` product type, `$4`
/// products only, `$5` limit, `$6` offset, then the tokens.
fn fast_page_sql(coverage: &crate::game_search::Coverage, condition: &str, print: &str) -> String {
    format!(
        r#"with matched as materialized (
  select c.card_id,c.item_kind,c.product_type,c.search_weight,c.imported_at,
   {columns}
  from public.marketplace_search_candidates c
  where coalesce(c.cdn_image_url,c.preview_image_url,c.image_url) is not null{print}
  and ({condition})
  and ($3='' or ($3='card' and c.product_type in ('card','jumbo')) or c.product_type=$3)
  and (not $4 or (c.item_kind='product' and coalesce(c.product_type,'')<>'jumbo')))
  select m.card_id from matched m{filter}
  order by {ranking},
  case when not $4 and $3<>'sealed' and m.item_kind='single' then 0 else 1 end,m.search_weight desc,m.imported_at desc nulls last,m.card_id desc limit $5 offset $6"#,
        columns = coverage.columns(),
        filter = coverage.filter(),
        ranking = coverage.ranking("$1"),
    )
}

/// The zero-row fallback over the whole table, with the same parameters.
fn fallback_page_sql(coverage: &crate::game_search::Coverage, print: &str) -> String {
    format!(
        r#"select m.card_id from (
  select c.card_id,c.item_kind,c.product_type,c.search_weight,c.imported_at,
   {columns}
  from public.marketplace_search_candidates c
  where coalesce(c.cdn_image_url,c.preview_image_url,c.image_url) is not null{print}) m
  where ({predicate})
  and ($3='' or ($3='card' and m.product_type in ('card','jumbo')) or m.product_type=$3)
  and (not $4 or (m.item_kind='product' and coalesce(m.product_type,'')<>'jumbo'))
  order by {ranking},
  case when not $4 and $3<>'sealed' and m.item_kind='single' then 0 else 1 end,m.search_weight desc,m.imported_at desc nulls last,m.card_id desc limit $5 offset $6"#,
        columns = coverage.columns(),
        predicate = coverage.predicate("$1", "$2"),
        ranking = coverage.ranking("$1"),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn sql_search_page(
    wanted: pokoin_api_common::compact::Wanted,
    pool: &sqlx::PgPool,
    quotes_pool: Option<&sqlx::PgPool>,
    query: &str,
    game: &str,
    product_type: &str,
    product_only: bool,
    lang: &str,
    limit: i64,
    offset: i64,
    include_facets: bool,
    print_language: &str,
) -> Response {
    let phrase = query.trim().to_lowercase();
    let like = crate::game_search::like_pattern(&phrase);
    let pokemon = game == "pokemon";
    // A satellite game whose print editions are the same blueprint split by set
    // filters them here, in a fixed expression over the candidate alias. Pokemon
    // filters inside its search index and the listing-language games scope only
    // their sold trends, so both answer no clause at all.
    let print = crate::game_search::satellite_print_fragment(game, print_language, "c");
    // Satellites have no search engine of their own: every typed word has to be
    // somewhere in the row's own text, hyphen included or not, so `luffy op01`
    // and `romance dawn` find the expansion instead of drowning in it.
    let tokens = if pokemon {
        Vec::new()
    } else {
        crate::game_search::query_tokens(&phrase)
    };
    let coverage = crate::game_search::Coverage::new(&tokens, 7);
    let ids = if pokemon {
        let sql = r#"select c.card_id from public.marketplace_search_candidates c
 where coalesce(c.cdn_image_url,c.preview_image_url,c.image_url) is not null
 and ($1='' or c.search_text ilike $2 escape '\' or word_similarity($1,coalesce(c.set_name,''))>0.4 or word_similarity($1,coalesce(c.name,''))>0.4)
 and ($3='' or ($3='card' and c.product_type in ('card','jumbo')) or c.product_type=$3)
 and (not $4 or (c.item_kind='product' and coalesce(c.product_type,'')<>'jumbo'))
 order by case when lower(c.name)=$1 then 0 when lower(c.set_name)=$1 then 1 when lower(c.name) like $2 escape '\' then 2 when lower(c.set_name) like $2 escape '\' then 3 else 4 end,
 c.search_weight desc,c.card_id desc limit $5 offset $6"#;
        match sqlx::query_scalar::<_, i64>(sql)
            .bind(&phrase)
            .bind(&like)
            .bind(product_type)
            .bind(product_only)
            .bind(limit + 1)
            .bind(offset)
            .fetch_all(pool)
            .await
        {
            Ok(r) => r,
            Err(e) => return crate::catalog_api::failure(&e),
        }
    } else if phrase.is_empty() {
        let sql = format!(
            r#"select c.card_id from public.marketplace_search_candidates c
 where coalesce(c.cdn_image_url,c.preview_image_url,c.image_url) is not null{print}
 and ($1='' or ($1='card' and c.product_type in ('card','jumbo')) or c.product_type=$1)
 and (not $2 or (c.item_kind='product' and coalesce(c.product_type,'')<>'jumbo'))
 and ($1<>'' or $2 or (c.item_kind='single' and c.product_type in ('card','jumbo')))
 order by case when not $2 and $1<>'sealed' and c.item_kind='single' then 0 else 1 end,
 c.search_weight desc,c.imported_at desc nulls last,c.card_id desc limit $3 offset $4"#
        );
        match sqlx::query_scalar::<_, i64>(&sql)
            .bind(product_type)
            .bind(product_only)
            .bind(limit + 1)
            .bind(offset)
            .fetch_all(pool)
            .await
        {
            Ok(r) => r,
            Err(e) => return crate::catalog_api::failure(&e),
        }
    } else if tokens.is_empty() {
        // A phrase with no alphanumeric characters at all (`%%%`, `___`, `///`)
        // matches nothing: answer with an empty page without issuing a query.
        let body = page_body(
            query,
            game,
            product_type,
            product_only,
            lang,
            limit,
            offset,
            None,
            Vec::new(),
        );
        return crate::catalog_api::response_c1(
            wanted,
            StatusCode::OK,
            body,
            "public, max-age=15, s-maxage=60, stale-while-revalidate=120",
        );
    } else {
        let first = 7 + tokens.len();
        let scan = crate::game_search::FastScan::new(&phrase, &tokens, first)
            .map(|scan| scan.or_collector_number(&tokens, first));
        let mut fast_ids: Vec<i64> = Vec::new();
        let mut use_fallback = true;
        if let Some(scan) = &scan {
            let sql = fast_page_sql(&coverage, &scan.condition, &print);
            let mut statement = sqlx::query_scalar::<_, i64>(&sql)
                .bind(&phrase)
                .bind(&like)
                .bind(product_type)
                .bind(product_only)
                .bind(limit + 1)
                .bind(offset);
            for pattern in coverage.patterns() {
                statement = statement.bind(pattern);
            }
            for value in &scan.values {
                statement = statement.bind(value);
            }
            fast_ids = match statement.fetch_all(pool).await {
                Ok(r) => r,
                Err(e) => return crate::catalog_api::failure(&e),
            };
            use_fallback = fast_ids.is_empty();
            if use_fallback && offset > 0 {
                // Page 2+ with an empty fast pass: page 1 either ran the fast pass
                // and simply did not reach this page — then the empty page is right —
                // or the fast pass matched nothing and page 1 used the fallback —
                // then page 2 must use it too. Ask the fast pass for its first row to
                // tell the two apart instead of guessing from the offset.
                let mut probe = sqlx::query_scalar::<_, i64>(&sql)
                    .bind(&phrase)
                    .bind(&like)
                    .bind(product_type)
                    .bind(product_only)
                    .bind(1_i64)
                    .bind(0_i64);
                for pattern in coverage.patterns() {
                    probe = probe.bind(pattern);
                }
                for value in &scan.values {
                    probe = probe.bind(value);
                }
                use_fallback = match probe.fetch_optional(pool).await {
                    Ok(row) => row.is_none(),
                    Err(e) => return crate::catalog_api::failure(&e),
                };
            }
        }
        if use_fallback {
            let sql = fallback_page_sql(&coverage, &print);
            let mut statement = sqlx::query_scalar::<_, i64>(&sql)
                .bind(&phrase)
                .bind(&like)
                .bind(product_type)
                .bind(product_only)
                .bind(limit + 1)
                .bind(offset);
            for pattern in coverage.patterns() {
                statement = statement.bind(pattern);
            }
            match statement.fetch_all(pool).await {
                Ok(r) => r,
                Err(e) => return crate::catalog_api::failure(&e),
            }
        } else {
            fast_ids
        }
    };
    let has_more = ids.len() > limit as usize;
    let mut raw = match crate::catalog_api::cards_with_print_lang_and_quotes(
        pool,
        quotes_pool,
        &ids[..ids.len().min(limit as usize)],
        game,
        print_language,
    )
    .await
    {
        Ok(r) => r,
        Err(e) => return crate::catalog_api::failure(&e),
    };
    if let Err(e) = crate::catalog_api::localize(pool, &mut raw, lang, game).await {
        return crate::catalog_api::failure(&e);
    }
    let cards = raw
        .iter()
        .map(pokoin_catalog::react_record)
        .collect::<Vec<_>>();
    let mut body = page_body(
        query,
        game,
        product_type,
        product_only,
        lang,
        limit,
        offset,
        None,
        cards,
    );
    body["hasMore"] = json!(has_more);
    if include_facets && pokemon {
        // Facets are an overlay on cards that already succeeded: a slow or failing
        // facet query leaves the empty overlay `page_body` built and the search answers
        // with its cards, instead of failing a request that had already found them.
        match facets(pool, query, lang).await {
            Ok(r) => body["facets"]["products"] = json!(r),
            Err(e) => tracing::warn!(%e,game=%game,"search facets degraded to none"),
        }
    }
    crate::catalog_api::response_c1(
        wanted,
        StatusCode::OK,
        body,
        "public, max-age=15, s-maxage=60, stale-while-revalidate=120",
    )
}
/// Facet terms bound as `ilike` patterns. Every term costs seven column tests plus
/// one correlated translation lookup, so a long paste of words would fan the
/// predicate out without bound; the head of the query is what names the products.
const MAX_FACET_TERMS: usize = 6;
fn facet_terms(query: &str) -> Vec<String> {
    query
        .chars()
        .take(120)
        .collect::<String>()
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty() && (s.len() >= 2 || s.chars().all(|c| c.is_ascii_digit())))
        .take(MAX_FACET_TERMS)
        .map(|s| format!("%{s}%"))
        .collect()
}
async fn facets(
    pool: &sqlx::PgPool,
    query: &str,
    lang: &str,
) -> Result<Vec<serde_json::Value>, sqlx::Error> {
    let terms = facet_terms(query);
    let fields = [
        "name",
        "set_name",
        "trainer_name",
        "card_type",
        "rarity",
        "card_number",
        "product_variant",
    ];
    // Bind each term in a fixed OR predicate. A correlated unnest anti-join forced
    // a full catalog scan and repeated translation scans for every candidate.
    let clauses=terms.iter().enumerate().map(|(i,_)|{
  let pattern=2*i+1;let language=2*i+2;
  let mut tests=fields.iter().map(|f|format!("c.{f} ilike ${pattern}")).collect::<Vec<_>>();
  tests.push(format!("c.name in (select t.name from public.marketplace_card_name_translations t where t.language=${language} and t.localized_name ilike ${pattern})"));
  format!("({})",tests.join(" or "))
 }).collect::<Vec<_>>();
    let predicate = if clauses.is_empty() {
        String::new()
    } else {
        format!(" and {}", clauses.join(" and "))
    };
    let sql = format!(
        r#"with product_facets as (
 select case when c.item_kind='product' and coalesce(c.product_type,'')<>'jumbo' then coalesce(nullif(c.product_type,''),'sealed_product') else 'card' end product_type,count(*)::bigint count
 from public.marketplace_search_candidates c
 where coalesce(c.preview_image_url,c.cdn_image_url,c.image_url) is not null {predicate}
 group by 1)
 select product_type,count from product_facets order by case when product_type='card' then 0 when product_type='booster_box' then 10 when product_type='booster_pack' then 20 else 100 end,count desc,product_type asc"#
    );
    // `set local` inside a transaction, so a slow facet scan is cancelled by the
    // server rather than held past the response that already has its cards.
    let mut tx = pool.begin().await?;
    sqlx::query("set local statement_timeout='1500ms'")
        .execute(&mut *tx)
        .await?;
    let mut q = sqlx::query_as::<_, (String, i64)>(&sql);
    for term in &terms {
        q = q.bind(term).bind(lang);
    }
    let rows = q.fetch_all(&mut *tx).await?;
    tx.commit().await?;
    Ok(rows
        .into_iter()
        .map(|(product, count)| json!({"productType":product,"count":count}))
        .collect())
}
fn normalize_product_type(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "single" => "card".into(),
        "oversized" => "jumbo".into(),
        other => other.into(),
    }
}

fn matches_product_type(row_product_type: &str, filter: &str) -> bool {
    if filter == "card" {
        row_product_type == "card" || row_product_type == "jumbo"
    } else {
        row_product_type == filter
    }
}

#[cfg(test)]
mod facet_tests {
    use super::*;
    #[test]
    fn catalog_names_and_set_codes_keep_final_s() {
        assert_eq!(
            facet_terms("Gyarados HGSS Tauros"),
            vec!["%gyarados%", "%hgss%", "%tauros%"]
        );
        assert_eq!(facet_terms("Misty's 061"), vec!["%misty%", "%061%"]);
    }
    #[test]
    fn facet_terms_are_bounded() {
        let query = "alpha beta gamma delta epsilon zeta eta theta";
        assert_eq!(
            facet_terms(query),
            vec![
                "%alpha%",
                "%beta%",
                "%gamma%",
                "%delta%",
                "%epsilon%",
                "%zeta%"
            ]
        );
        assert_eq!(facet_terms(query).len(), MAX_FACET_TERMS);
    }

    #[test]
    fn a_pasted_query_does_not_widen_the_predicate() {
        // 120 characters of two-letter words would be 40 terms, each an eight-test
        // OR clause plus a correlated translation lookup.
        let query = "ab ".repeat(60);
        assert_eq!(facet_terms(&query).len(), MAX_FACET_TERMS);
        assert_eq!(facet_terms(&query), vec!["%ab%"; MAX_FACET_TERMS]);
    }

    #[test]
    fn a_closing_letter_is_asked_as_a_card_first() {
        let readings = query_readings("black bolt n", "all");
        assert_eq!(readings.len(), 2);
        assert!(!readings[0].contains('~'), "{}", readings[0]);
        assert!(readings[0].contains("@name:n"), "{}", readings[0]);
        assert!(readings[1].contains("~(@name:n"), "{}", readings[1]);
        for query in ["n black", "charizard ex", "charizard s", "n"] {
            assert_eq!(
                query_readings(query, "all"),
                [redis_search_query(query, "all")],
                "{query}"
            );
        }
        assert!(query_readings("...", "all").is_empty());
    }

    #[test]
    fn oversized_product_type_normalizes_for_singles_and_jumbo() {
        assert_eq!(normalize_product_type("single"), "card");
        assert_eq!(normalize_product_type("oversized"), "jumbo");
        assert_eq!(normalize_product_type("card"), "card");
        assert_eq!(normalize_product_type("jumbo"), "jumbo");
        assert!(matches_product_type("card", "card"));
        assert!(matches_product_type("jumbo", "card"));
        assert!(!matches_product_type("booster_box", "card"));
        assert!(matches_product_type("jumbo", "jumbo"));
        assert!(!matches_product_type("card", "jumbo"));
    }
}

#[cfg(test)]
mod satellite_sql_tests {
    use super::{fallback_page_sql, fast_page_sql};
    use crate::game_search::{query_tokens, Coverage, FastScan};

    /// The highest `$n` in `sql`: what the caller has to bind.
    fn placeholders(sql: &str) -> usize {
        sql.split('$')
            .skip(1)
            .filter_map(|rest| {
                let digits = rest.find(|ch: char| !ch.is_ascii_digit())?;
                rest[..digits].parse::<usize>().ok()
            })
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn every_placeholder_is_bound_in_both_passes() {
        for typed in [
            "v",
            "cc",
            "bfm",
            "d.d. crow",
            "s snake",
            "k bt",
            "x unstable",
            "luffy op01",
            "03",
        ] {
            let tokens = query_tokens(typed);
            let first = 7 + tokens.len();
            let coverage = Coverage::new(&tokens, 7);
            let scan = FastScan::new(typed, &tokens, first)
                .map(|scan| scan.or_collector_number(&tokens, first))
                .unwrap_or_else(|| panic!("{typed} has no indexed pass"));
            let fast = fast_page_sql(&coverage, &scan.condition, "\n  and (c.set_name <> '')");
            assert_eq!(
                placeholders(&fast),
                first + scan.values.len() - 1,
                "{typed}: {fast}"
            );
            assert!(fast.contains(&coverage.filter()), "{typed}");
            assert!(fast.contains("\n  and (c.set_name <> '')"), "{typed}");
            assert_eq!(coverage.patterns().count(), tokens.len());
            assert_eq!(
                placeholders(&fallback_page_sql(&coverage, "")),
                first - 1,
                "{typed}"
            );
        }
    }
}
