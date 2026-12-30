//! `GET /api/marketplace-home-page` — port of `marketplace-home-page.js`:
//! fast home carousels. Redis-cached home snapshots
//! (`pokoin:marketplace:v1:home:react[:game:{id}]:g{gen}`), short TTL plus
//! generation bumps, in-process coalescing so concurrent misses share one
//! SQL/rails load, and a parsed snapshot whose `cards` is an Array is a valid
//! hit (including the empty snapshot).

use axum::extract::State;
use axum::http::Uri;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use pokoin_api_common::http::Query;
use pokoin_api_common::RouteState;
use serde_json::{json, Map, Value};

use super::support;
use crate::shared::{
    cache, home_recent, js, page_snapshot, rails, react_card, react_sql, sold_trends, tile_quote,
};

const SNAPSHOT_TTL_SEC: i64 = 600; // Matches HTTP s-maxage=300 with a long stale tail

/// The one key the list builder stores for a game's home (`kind=home`).
const HOME_SNAPSHOT_KEY: &str = "default";
/// One read cuts the stored window. The rail ids in `sections` name cards past
/// the request's own limit, so the window is never shorter than what the build
/// stored; a satellite catalog never reaches this many home cards.
const HOME_SNAPSHOT_ROWS: i64 = 200;

/// The public home policy. A rail price is display only (cart and checkout
/// re-price every line), so the edge may hold it for minutes instead of
/// revalidating on every satellite visitor.
pub const HOME_CACHE: &str = "public, max-age=60, s-maxage=300, stale-while-revalidate=3600";

/// `emptySections()`.
pub fn empty_sections() -> Map<String, Value> {
    let mut sections = Map::new();
    for key in [
        "recentlySeenIds",
        "bestSellerIds",
        "featuredIds",
        "newArrivalIds",
        "spotlightIds",
        "topSoldIds",
    ] {
        sections.insert(key.to_string(), json!([]));
    }
    sections
}

/// `homeGeneration(game)`.
async fn home_generation(conn: Option<&mut redis::aio::ConnectionManager>, game: &str) -> String {
    let Some(conn) = conn else {
        return "0".to_string();
    };
    cache::command(
        conn,
        &["GET", &cache::generation_key(&format!("home:{game}"))],
    )
    .await
    .as_ref()
    .and_then(cache::value_to_i64)
    .filter(|n| *n > 0)
    .map(|n| n.to_string())
    .unwrap_or_else(|| "0".to_string())
}

/// Pick distinct Spotlight rows that never repeat `best_ids` / `best_names`
/// and spread across expansions (at most `max_per_set` per expansion).
fn pick_distinct_spotlight(
    candidates: &[Value],
    exclude_ids: &std::collections::HashSet<String>,
    exclude_names: &std::collections::HashSet<String>,
    limit: usize,
    max_per_set: usize,
) -> Vec<Value> {
    let mut out = Vec::with_capacity(limit);
    let mut seen_ids: std::collections::HashSet<String> = exclude_ids.clone();
    let mut seen_names: std::collections::HashSet<String> = exclude_names.clone();
    let mut per_set: std::collections::HashMap<String, usize> = std::collections::HashMap::new();

    for row in candidates {
        let id = js::string_or_empty(js::get(row, "card_id"));
        if id.is_empty() || seen_ids.contains(&id) {
            continue;
        }
        let nk = react_sql::normalized_card_name(row);
        if !nk.is_empty() && seen_names.contains(&nk) {
            continue;
        }
        let set_name = js::string_or_empty(js::get(row, "set_name"))
            .trim()
            .to_ascii_lowercase();
        if !set_name.is_empty() && per_set.get(&set_name).copied().unwrap_or(0) >= max_per_set {
            continue;
        }
        seen_ids.insert(id);
        if !nk.is_empty() {
            seen_names.insert(nk);
        }
        if !set_name.is_empty() {
            *per_set.entry(set_name).or_insert(0) += 1;
        }
        out.push(row.clone());
        if out.len() >= limit {
            break;
        }
    }
    // Relax per-set cap if a small catalog still needs cards to fill the rail.
    if out.len() < limit {
        for row in candidates {
            let id = js::string_or_empty(js::get(row, "card_id"));
            if id.is_empty() || seen_ids.contains(&id) {
                continue;
            }
            seen_ids.insert(id);
            out.push(row.clone());
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

/// `buildHomeSnapshot({ limit })`.
async fn build_home_snapshot(
    pool: &sqlx::PgPool,
    quotes_pool: &sqlx::PgPool,
    is_pokemon: bool,
    game: &str,
    limit: i64,
) -> Result<Value, sqlx::Error> {
    if !is_pokemon {
        // One indexed primary-key read instead of the satellite's three SQL
        // queries, which cost 2.5–5.0 s on Magic and 1.16 s on Yu-Gi-Oh!. A
        // missing or malformed snapshot falls through to the live build.
        if let Some(snapshot) = stored_home_snapshot(pool).await {
            return Ok(snapshot);
        }
    }
    live_home_snapshot(pool, quotes_pool, is_pokemon, game, limit).await
}

/// The body of one stored home snapshot: the rows are the cards, the head
/// carries the rail ids. `None` for a snapshot the route must not serve.
fn home_snapshot_body(page: &page_snapshot::Page) -> Option<Value> {
    let sections = page.head.get("sections")?.as_object()?;
    let cards: Vec<Value> = page
        .rows
        .iter()
        .filter_map(|raw| serde_json::from_str::<Value>(raw).ok())
        .collect();
    if cards.is_empty() {
        return None;
    }
    Some(json!({
        "cards": cards,
        "sections": Value::Object(sections.clone()),
        "source": "snapshot",
    }))
}

/// The stored satellite home, or `None` when the builder has not confirmed one
/// within [`page_snapshot::max_age`].
async fn stored_home_snapshot(pool: &sqlx::PgPool) -> Option<Value> {
    let page = page_snapshot::read(
        pool,
        page_snapshot::HOME,
        HOME_SNAPSHOT_KEY,
        0,
        HOME_SNAPSHOT_ROWS,
        false,
    )
    .await?;
    home_snapshot_body(&page)
}

/// The satellite home body `pokoin-api job build-lists --kind=home` stores: the
/// live build, never the prebuilt one this route answers from.
pub async fn build_home_snapshot_for_storage(
    pool: &sqlx::PgPool,
    quotes_pool: &sqlx::PgPool,
    game: &str,
    limit: i64,
) -> Result<Value, sqlx::Error> {
    live_home_snapshot(pool, quotes_pool, false, game, limit).await
}

/// The live build: the Pokémon rails, or for every satellite the newest /
/// best-seller / spotlight queries.
async fn live_home_snapshot(
    pool: &sqlx::PgPool,
    quotes_pool: &sqlx::PgPool,
    is_pokemon: bool,
    game: &str,
    limit: i64,
) -> Result<Value, sqlx::Error> {
    if is_pokemon {
        // Rails first; failures fall through to the newest/hot SQL fallback.
        let rail_ids: Vec<String> = rails::HOME_RAILS
            .iter()
            .map(|row| row.0.to_string())
            .collect();
        if let Ok(rows) = rails::read_rails(pool, &rail_ids).await {
            if !rows.is_empty() {
                let generated_at =
                    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                let from_rails = rails::assemble_home_vector(&rows, &generated_at);
                if from_rails
                    .get("cards")
                    .and_then(Value::as_array)
                    .is_some_and(|cards| !cards.is_empty())
                {
                    return Ok(from_rails);
                }
            }
        }
    }

    let newest_cap = limit.clamp(12, 20);
    let best_cap = 12.min(limit);
    let featured_cap = 30.min(limit.max(24));

    let (newest_rows, best_rows, spotlight_pool) = if is_pokemon {
        let (newest, hot) = tokio::join!(
            react_card::with_timeout(
                2500,
                "marketplace-home-page newest",
                react_sql::read_newest_english_cards(pool, true, newest_cap),
                Ok(Vec::new()),
            ),
            react_card::with_timeout(
                2500,
                "marketplace-home-page hot",
                react_sql::read_hot_cards(pool, true, best_cap),
                Ok(Vec::new()),
            ),
        );
        (newest?, hot?, Vec::new())
    } else {
        // At most two concurrent queries: a satellite pool holds two
        // connections, so a third parallel read only queues behind the first
        // two and burns the 3 s acquire timeout ("pool timed out while waiting
        // for an open connection" -> 500 on Magic).
        let (newest, best) = tokio::join!(
            react_card::with_timeout(
                4500,
                "marketplace-home-page newest",
                react_sql::read_newest_cards_for_game(pool, false, game, newest_cap),
                Ok(Vec::new()),
            ),
            react_card::with_timeout(
                4500,
                "marketplace-home-page best_sellers",
                react_sql::read_best_seller_cards(pool, best_cap),
                Ok(Vec::new()),
            ),
        );
        let spotlight = react_card::with_timeout(
            4500,
            "marketplace-home-page spotlight",
            react_sql::read_spotlight_cards(pool, featured_cap),
            Ok(Vec::new()),
        )
        .await;
        (newest?, best?, spotlight?)
    };

    let best_id_set: std::collections::HashSet<String> = best_rows
        .iter()
        .map(|row| js::string_or_empty(js::get(row, "card_id")))
        .filter(|id| !id.is_empty())
        .collect();
    let best_name_set: std::collections::HashSet<String> = best_rows
        .iter()
        .map(react_sql::normalized_card_name)
        .filter(|name| !name.is_empty())
        .collect();
    let featured_rows: Vec<Value> = if is_pokemon {
        best_rows.clone()
    } else {
        let picked = pick_distinct_spotlight(
            &spotlight_pool,
            &best_id_set,
            &best_name_set,
            featured_cap as usize,
            4,
        );
        if picked.is_empty() {
            best_rows.clone()
        } else {
            picked
        }
    };

    let mut by_id: Vec<Value> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for row in newest_rows
        .iter()
        .chain(best_rows.iter())
        .chain(featured_rows.iter())
    {
        let id = js::string_or_empty(js::get(row, "card_id"));
        if !id.is_empty() && seen.insert(id) {
            by_id.push(row.clone());
        }
    }
    let ids: Vec<i64> = by_id
        .iter()
        .filter_map(|row| {
            let n = js::number(js::get(row, "card_id"));
            (js::is_safe_integer(n) && n > 0.0).then_some(n as i64)
        })
        .collect();
    let blueprint_ids: Vec<i64> = by_id
        .iter()
        .filter_map(|row| {
            let n = js::number(js::get(row, "ct_id"));
            (js::is_safe_integer(n) && n > 0.0).then_some(n as i64)
        })
        .collect();
    let (paths, cheapest) = tokio::join!(
        react_card::with_timeout(
            2000,
            "marketplace-home-page urls",
            react_sql::read_canonical_paths(pool, &ids),
            Ok(std::collections::HashMap::new()),
        ),
        react_card::with_timeout(
            2000,
            "marketplace-home-page cheapest",
            react_sql::read_cheapest_map(pool, is_pokemon, &ids, &blueprint_ids),
            react_sql::CheapestMap::default(),
        ),
    );
    // Third read, sequential: two connections per satellite pool, so a parallel
    // sold-trends read would only wait for one of the pair above.
    let trends = react_card::with_timeout(
        2500,
        "marketplace-home-page sold_trends",
        sold_trends::read_sold_trends(pool, &blueprint_ids),
        Ok(std::collections::HashMap::new()),
    )
    .await;
    let paths = paths?;
    let trends = trends.unwrap_or_default();
    let enriched = react_sql::apply_canonical_and_cheapest(&by_id, &paths, &cheapest);
    let mut trended = sold_trends::apply_sold_trends(&enriched, &trends);
    let quote_ids = tile_quote::collect_card_ids(&trended);
    if let Some(quotes) = react_card::with_timeout(
        1000,
        "marketplace-home-page tile_quote",
        tile_quote::read_tile_quotes(quotes_pool, &quote_ids),
        None,
    )
    .await
    {
        tile_quote::apply_tile_quotes_snake(&mut trended, &quotes);
    }
    let mut cards = react_card::to_react_cards(&trended);
    // Preserve Best-seller salesDay metadata just like Pokémon's rails.rs.
    let sales_meta: std::collections::HashMap<String, (&Value, &Value, &Value)> = best_rows
        .iter()
        .filter_map(|row| {
            let id = js::string_or_empty(js::get(row, "card_id"));
            let day = row.get("sales_day").or_else(|| row.get("salesDay"))?;
            if id.is_empty() || !day.as_str().is_some_and(|s| !s.is_empty()) {
                return None;
            }
            Some((
                id,
                (
                    day,
                    row.get("daily_sale_samples")
                        .or_else(|| row.get("dailySaleSamples"))
                        .unwrap_or(&Value::Null),
                    row.get("daily_sold_qty")
                        .or_else(|| row.get("dailySoldQty"))
                        .unwrap_or(&Value::Null),
                ),
            ))
        })
        .collect();
    if !sales_meta.is_empty() {
        for card in &mut cards {
            let id = js::string_or_empty(js::get(card, "id"));
            if let (Some((day, samples, qty)), Some(obj)) =
                (sales_meta.get(&id), card.as_object_mut())
            {
                obj.insert("salesDay".into(), (*day).clone());
                obj.insert("dailySaleSamples".into(), (*samples).clone());
                obj.insert("dailySoldQty".into(), (*qty).clone());
            }
        }
    }

    let newest_ids: Vec<String> = newest_rows
        .iter()
        .map(|row| js::string_or_empty(js::get(row, "card_id")))
        .filter(|id| !id.is_empty())
        .collect();
    let best_ids: Vec<String> = best_rows
        .iter()
        .map(|row| js::string_or_empty(js::get(row, "card_id")))
        .filter(|id| !id.is_empty())
        .collect();
    let featured_ids: Vec<String> = featured_rows
        .iter()
        .map(|row| js::string_or_empty(js::get(row, "card_id")))
        .filter(|id| !id.is_empty())
        .collect();
    // Marketplace grid seed (`spotlightIds`): distinct live chase cards from
    // featured + newest so the grid does not simply echo New cards.
    let mut spotlight_ids: Vec<String> = Vec::with_capacity(16);
    let mut seen_spot = std::collections::HashSet::new();
    for id in featured_ids
        .iter()
        .skip(6)
        .chain(newest_ids.iter())
        .chain(featured_ids.iter())
    {
        if seen_spot.insert(id.clone()) {
            spotlight_ids.push(id.clone());
            if spotlight_ids.len() >= 16 {
                break;
            }
        }
    }

    Ok(json!({
        "cards": cards,
        "sections": {
            "recentlySeenIds": [],
            "newArrivalIds": newest_ids.iter().take(20).cloned().collect::<Vec<_>>(),
            "featuredIds": featured_ids.iter().take(30).cloned().collect::<Vec<_>>(),
            "bestSellerIds": best_ids.iter().take(12).cloned().collect::<Vec<_>>(),
            "spotlightIds": spotlight_ids,
        },
    }))
}

/// `defaultLoadHomeSnapshot({ limit })` — redis generation-scoped snapshot
/// with coalescing.
async fn default_load_home_snapshot(
    pool: &sqlx::PgPool,
    quotes_pool: &sqlx::PgPool,
    is_pokemon: bool,
    game: &str,
    limit: i64,
    redis: Option<redis::aio::ConnectionManager>,
) -> Result<Value, String> {
    let base_key = cache::home_snapshot_key(game);
    let snapshot = cache::coalesce(&base_key, async {
        let mut conn = redis.clone();
        let gen = match conn.as_mut() {
            Some(conn) => home_generation(Some(conn), game).await,
            None => "0".to_string(),
        };
        let cache_key = format!("{base_key}:g{gen}");
        let cached = match conn.as_mut() {
            Some(conn) => cache::get_json(conn, &cache_key).await,
            None => None,
        };
        if let Some(cached) = cached {
            let valid = cached.is_object() && cached.get("cards").is_some_and(Value::is_array);
            if valid {
                return Ok(js::spread_with(&cached, "cacheSource", json!("redis")));
            }
        }
        let snapshot = build_home_snapshot(pool, quotes_pool, is_pokemon, game, limit)
            .await
            .map_err(|error| error.to_string())?;
        // A valid empty snapshot is cached too: it keeps a catalog hiccup
        // from turning into one uncached SQL fallback per request.
        if let Some(conn) = conn.as_mut() {
            cache::set_json(conn, &cache_key, &snapshot, SNAPSHOT_TTL_SEC).await;
        }
        Ok(js::spread_with(&snapshot, "cacheSource", json!("postgres")))
    })
    .await
    .map_err(sanitize_load_error)?;
    Ok(snapshot)
}

fn sanitize_load_error(message: String) -> String {
    if pokoin_api_common::public_error::is_pipeline_failure(&message) {
        pokoin_api_common::public_error::WORKING_MESSAGE.to_string()
    } else if message.is_empty() {
        "Marketplace home page failed.".to_string()
    } else {
        message
    }
}

/// `loadByIds` of the handler deps — candidates by ids + canonical paths +
/// cheapest, mapped to react cards.
async fn load_by_ids(
    pool: &sqlx::PgPool,
    quotes_pool: &sqlx::PgPool,
    is_pokemon: bool,
    ids: &[String],
) -> Result<Vec<Value>, sqlx::Error> {
    let numeric: Vec<i64> = ids.iter().filter_map(|id| id.parse().ok()).collect();
    let rows = react_sql::read_candidates_by_card_ids(pool, is_pokemon, &numeric).await?;
    let blueprint_ids: Vec<i64> = rows
        .iter()
        .filter_map(|row| {
            let n = js::number(js::get(row, "ct_id"));
            (js::is_safe_integer(n) && n > 0.0).then_some(n as i64)
        })
        .collect();
    let (paths, cheapest) = tokio::join!(
        react_sql::read_canonical_paths(pool, &numeric),
        react_sql::read_cheapest_map(pool, is_pokemon, &numeric, &blueprint_ids),
    );
    // Sequential: one satellite pool holds two connections, so a third parallel
    // read would only queue behind the pair and hit the acquire timeout.
    let trends = sold_trends::read_sold_trends(pool, &blueprint_ids).await;
    let paths = paths?;
    let enriched = react_sql::apply_canonical_and_cheapest(&rows, &paths, &cheapest);
    let mut trended = sold_trends::apply_sold_trends(&enriched, &trends.unwrap_or_default());
    let quote_ids = tile_quote::collect_card_ids(&trended);
    if let Some(quotes) = tile_quote::read_tile_quotes(quotes_pool, &quote_ids).await {
        tile_quote::apply_tile_quotes_snake(&mut trended, &quotes);
    }
    Ok(react_card::to_react_cards(&trended))
}

/// Route handler (GET; OPTIONS is answered by the preflight route).
pub async fn handler(
    method: Method,
    State(state): State<RouteState>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if method != Method::GET {
        return support::method_not_allowed_get_options().await;
    }
    support::timing_scope(
        "/api/marketplace-home-page",
        "GET",
        handle(state, headers, uri),
    )
    .await
}

async fn handle(state: RouteState, headers: HeaderMap, uri: Uri) -> Response {
    let q = Query::from_uri(&uri);
    // Opt-in compact encoding; the default representation is unchanged.
    let wanted = support::wanted(&headers, &q);
    let game = support::resolve_game(&headers, q.first("game"), q.first("marketplaceGame"));
    let is_pokemon = pokoin_api_common::game::is_pokemon_game(&game);
    let pool = match support::game_pool(&state, &game).await {
        Ok(pool) => pool,
        Err(response) => return response,
    };

    let recent_ids = home_recent::recent_ids_from_url(&q);
    let limit = react_card::parse_limit(q.search_param("limit"), 36, 48);
    let redis = state.api.redis().await;
    let quotes_pool = state.api.read();
    let snapshot =
        match default_load_home_snapshot(&pool, quotes_pool, is_pokemon, &game, limit, redis).await
        {
        Ok(snapshot) => snapshot,
        Err(message) => {
            let status = if pokoin_api_common::public_error::is_pipeline_failure(&message) {
                StatusCode::SERVICE_UNAVAILABLE
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            return support::json_with_cors(status, json!({ "error": message }));
        }
    };

    if !recent_ids.is_empty() {
        let existing: std::collections::HashSet<String> = snapshot
            .get("cards")
            .and_then(Value::as_array)
            .map(|cards| {
                cards
                    .iter()
                    .map(|card| js::string_or_empty(js::get(card, "id")))
                    .collect()
            })
            .unwrap_or_default();
        let missing: Vec<String> = recent_ids
            .iter()
            .filter(|id| !existing.contains(*id))
            .cloned()
            .collect();
        let mut extra: Vec<Value> = Vec::new();
        if !missing.is_empty() {
            extra = match react_card::with_timeout(
                2000,
                "marketplace-home-page recent",
                load_by_ids(&pool, quotes_pool, is_pokemon, &missing),
                Ok(Vec::new()),
            )
            .await
            {
                Ok(extra) => extra,
                Err(error) => {
                    return support::node_error_response(&error, "Marketplace home page failed.")
                }
            };
        }
        let merged = home_recent::merge_recent_into_home(&snapshot, &recent_ids, &extra);
        let mut sections = empty_sections();
        if let Some(merged_sections) = merged.get("sections").and_then(Value::as_object) {
            for (key, value) in merged_sections {
                sections.insert(key.clone(), value.clone());
            }
        }
        return support::json_with_cache_control_c1(
            wanted,
            StatusCode::OK,
            recent_body(&merged, &game, sections),
            "private, max-age=0, no-store",
        );
    }

    let sections = merged_sections(&snapshot);
    support::json_with_cache_control_c1(
        wanted,
        StatusCode::OK,
        plain_body(&snapshot, &game, sections),
        HOME_CACHE,
    )
}

/// `{ ...emptySections(), ...snapshot.sections }` with key order preserved.
pub fn merged_sections(snapshot: &Value) -> Map<String, Value> {
    let mut sections = empty_sections();
    if let Some(snapshot_sections) = snapshot.get("sections").and_then(Value::as_object) {
        for (key, value) in snapshot_sections {
            sections.insert(key.clone(), value.clone());
        }
    }
    sections
}

/// The recentCardIds response body (`private, no-store` path).
pub fn recent_body(merged: &Value, game: &str, sections: Map<String, Value>) -> Value {
    let mut body = merged.as_object().cloned().unwrap_or_default();
    body.insert("game".into(), json!(game));
    body.insert("sections".into(), Value::Object(sections));
    Value::Object(body)
}

/// The plain response body. `source` follows `snapshot.source || undefined`.
pub fn plain_body(snapshot: &Value, game: &str, sections: Map<String, Value>) -> Value {
    let mut body = snapshot.as_object().cloned().unwrap_or_default();
    body.entry("cards".to_string()).or_insert_with(|| json!([]));
    body.insert("game".into(), json!(game));
    let source = js::string_or_empty(js::get(snapshot, "source"));
    if source.is_empty() {
        body.remove("source");
    } else {
        body.insert("source".into(), json!(source));
    }
    body.insert("sections".into(), Value::Object(sections));
    Value::Object(body)
}

/// 405 for every method the reference rejects.
pub async fn method_not_allowed() -> Response {
    support::method_not_allowed_get_options().await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, name: &str, set: &str) -> Value {
        json!({ "card_id": id, "name": name, "set_name": set })
    }

    #[test]
    fn pick_distinct_spotlight_excludes_best_sellers_and_caps_per_set() {
        let best_ids: std::collections::HashSet<String> = ["1".into(), "2".into()].into();
        let best_names: std::collections::HashSet<String> = ["luffy".into(), "zoro".into()].into();
        let pool = vec![
            row("1", "Luffy", "OP-17"),
            row("3", "Luffy", "OP-16"),
            row("4", "Nami", "EB-05"),
            row("5", "Bonney", "EB-05"),
            row("6", "Sugar", "EB-05"),
            row("7", "Robin", "EB-05"),
            row("8", "Vivi", "EB-05"),
            row("9", "Kaido", "OP-17"),
        ];
        let picked = pick_distinct_spotlight(&pool, &best_ids, &best_names, 5, 4);
        let ids: Vec<String> = picked
            .iter()
            .map(|r| js::string_or_empty(js::get(r, "card_id")))
            .collect();
        // Excludes id=1 (in best_ids), id=3 (name "luffy" in best_names), and
        // takes id=9 (OP-17) over 5th EB-05 card id=8.
        assert_eq!(ids, vec!["4", "5", "6", "7", "9"]);
    }

    #[test]
    fn home_snapshot_outlives_the_edge_window_and_the_cache_header_matches() {
        // A satellite home build is a handful of queries on a two-connection
        // pool; the snapshot has to outlive the edge window it feeds so a burst
        // of misses cannot starve the pool.
        assert_eq!(SNAPSHOT_TTL_SEC, 600);
        assert_eq!(
            HOME_CACHE,
            "public, max-age=60, s-maxage=300, stale-while-revalidate=3600"
        );
        // The snapshot TTL still covers the shared-cache window, so a revalidation
        // never lands on an expired snapshot.
        const { assert!(SNAPSHOT_TTL_SEC >= 300) };
    }

    fn stored_page(head: Value, rows: Vec<Value>) -> page_snapshot::Page {
        page_snapshot::Page {
            head,
            rows: rows.iter().map(page_snapshot::text).collect(),
            row_count: rows.len(),
            c1: None,
        }
    }

    fn one_card() -> Vec<Value> {
        vec![json!({ "id": "1", "name": "Lightning Bolt" })]
    }

    #[test]
    fn a_stored_home_snapshot_is_reassembled_into_the_route_body() {
        let page = stored_page(
            json!({
                "game": "magic",
                "sections": { "bestSellerIds": ["1", "2"], "featuredIds": ["3"] },
            }),
            one_card(),
        );
        let snapshot = home_snapshot_body(&page).expect("a stored home is served");
        assert_eq!(snapshot["cards"], json!(one_card()));
        assert_eq!(snapshot["sections"]["bestSellerIds"], json!(["1", "2"]));
        assert_eq!(snapshot["source"], json!("snapshot"));
        // `plain_body` keeps a non-empty `source` and overlays the sections.
        let body = plain_body(&snapshot, "magic", merged_sections(&snapshot));
        assert_eq!(body["source"], json!("snapshot"));
        assert_eq!(body["game"], json!("magic"));
        assert!(body["sections"]["recentlySeenIds"].is_array());
    }

    #[test]
    fn a_malformed_home_snapshot_falls_back_to_the_live_build() {
        let body = |head: Value| home_snapshot_body(&stored_page(head, one_card())).is_none();
        // No `sections` in the head at all.
        assert!(body(json!({ "game": "magic" })));
        // `sections` is not an object.
        assert!(body(json!({ "sections": [] })));
        // No cards to serve.
        let empty = page_snapshot::Page {
            head: json!({ "sections": {} }),
            rows: Vec::new(),
            row_count: 0,
            c1: None,
        };
        assert!(home_snapshot_body(&empty).is_none());
        // Every stored row is unreadable.
        let broken = page_snapshot::Page {
            head: json!({ "sections": { "bestSellerIds": [] } }),
            rows: vec!["not json".to_string()],
            row_count: 1,
            c1: None,
        };
        assert!(home_snapshot_body(&broken).is_none());
    }
}
