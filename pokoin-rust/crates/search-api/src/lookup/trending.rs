//! `GET /api/searchbar-trending` — real daily trending searches and card lookups
//! per TCG, computed from human activity in `marketplace_card_events` and
//! `marketplace_ux_events` (crawler views filtered out, per-actor score capped,
//! cached in-process per game).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{Method, StatusCode, Uri};
use axum::response::Response;
use pokoin_api_common::pg::{self, Bind};
use pokoin_api_common::{http, RouteState};
use pokoin_catalog_api::reads::util;
use pokoin_catalog_api::shared::js;
use serde_json::{json, Value};
use tokio::sync::Mutex;

const CACHE_TTL: Duration = Duration::from_secs(180);
const MAX_CACHE_GAMES: usize = 64;
const DEFAULT_LIMIT: i64 = 5;
const MAX_LIMIT: i64 = 10;
const QUERY_MIN_CHARS: usize = 2;
const QUERY_MAX_CHARS: usize = 36;

#[derive(Clone, Debug, PartialEq)]
pub struct TrendingItem {
    pub query: String,
    pub score: f64,
    pub actors: i64,
    pub window: &'static str,
}

#[derive(Clone)]
struct CacheEntry {
    items: Arc<Vec<TrendingItem>>,
    created: Instant,
}

static CACHE: Mutex<Option<HashMap<String, CacheEntry>>> = Mutex::const_new(None);

/// Normalize `game` query param into canonical underscore id (`pokemon`, `one_piece`, ...).
pub fn normalize_game_id(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase().replace('-', "_");
    if trimmed.is_empty()
        || trimmed.len() > 48
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return "pokemon".to_owned();
    }
    trimmed
}

/// Convert canonical game id into its URL route slug (`""` for pokemon, `"one-piece"` for `one_piece`).
pub fn game_slug(game_id: &str) -> String {
    if game_id == "pokemon" {
        String::new()
    } else {
        game_id.replace('_', "-")
    }
}

/// Validate and normalize a trending chip label so emails, URLs, control chars,
/// or pathological strings never leak into public search suggestions.
pub fn clean_trending_query(raw: &str) -> Option<String> {
    if raw.chars().any(char::is_control) {
        return None;
    }
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let len = collapsed.chars().count();
    if !(QUERY_MIN_CHARS..=QUERY_MAX_CHARS).contains(&len) {
        return None;
    }
    let lower = collapsed.to_ascii_lowercase();
    if lower.contains('@')
        || lower.contains("http://")
        || lower.contains("https://")
        || lower.contains("www.")
    {
        return None;
    }
    // Reject bare digits like "12" or "2024", while still allowing collector numbers like "199/165" or "OP05-119".
    if collapsed.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(collapsed)
}

/// Case-insensitively deduplicate candidate items while preserving rank order and limit.
pub fn dedupe_trending_items(items: Vec<TrendingItem>, limit: usize) -> Vec<TrendingItem> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(limit);
    for item in items {
        let Some(clean) = clean_trending_query(&item.query) else {
            continue;
        };
        let key = clean.to_lowercase();
        if !seen.insert(key) {
            continue;
        }
        out.push(TrendingItem {
            query: clean,
            ..item
        });
        if out.len() >= limit {
            break;
        }
    }
    out
}

const POKEMON_TRENDING_SQL: &str = r#"
WITH
card_actor_terms AS (
  SELECT
    lower(trim(coalesce(nullif(c.name, ''), e.metadata->>'name'))) AS norm_q,
    trim(coalesce(nullif(c.name, ''), e.metadata->>'name')) AS display_q,
    coalesce(e.user_uid, e.metadata->>'visitorId', e.metadata->>'sessionId', 'anon:' || e.id::text) AS actor_key,
    max(e.occurred_at) AS latest_at,
    bool_or(e.occurred_at >= now() - interval '24 hours') AS is_24h,
    least(sum(
      (CASE e.event_type
        WHEN 'sale' THEN 12.0
        WHEN 'reserve' THEN 10.0
        WHEN 'cart_add' THEN 8.0
        WHEN 'search' THEN 6.0
        WHEN 'click' THEN 4.0
        ELSE 2.0
      END) * (CASE WHEN e.occurred_at >= now() - interval '24 hours' THEN 4.0 ELSE 1.0 END)
    ), 24.0) AS actor_score
  FROM public.marketplace_card_events e
  LEFT JOIN public.marketplace_search_candidates c ON c.card_id = e.card_id
  WHERE e.occurred_at >= now() - interval '7 days'
    AND (
      e.user_uid IS NOT NULL
      OR e.metadata ? 'sessionId'
      OR e.metadata ? 'visitorId'
      OR e.event_type IN ('click', 'search', 'cart_add', 'reserve', 'sale')
    )
    AND (
      coalesce(e.metadata->>'path', '') LIKE '/marketplace%'
      OR coalesce(e.metadata->>'path', '') LIKE '/pokemon/marketplace%'
    )
    AND coalesce(e.metadata->>'imageUrl', '') NOT LIKE '/card-images/%/%'
    AND length(trim(coalesce(nullif(c.name, ''), e.metadata->>'name', ''))) BETWEEN 2 AND 36
  GROUP BY 1, 2, 3
),
search_actor_terms AS (
  SELECT
    lower(trim(regexp_replace(metadata->>'query', '\s+', ' ', 'g'))) AS norm_q,
    trim(regexp_replace(metadata->>'query', '\s+', ' ', 'g')) AS display_q,
    coalesce(visitor_id, session_id, 'anon:' || id::text) AS actor_key,
    max(occurred_at) AS latest_at,
    bool_or(occurred_at >= now() - interval '24 hours') AS is_24h,
    least(sum(
      CASE WHEN occurred_at >= now() - interval '24 hours' THEN 20.0 ELSE 5.0 END
    ), 24.0) AS actor_score
  FROM public.marketplace_ux_events
  WHERE event_type = 'search_submitted'
    AND occurred_at >= now() - interval '7 days'
    AND coalesce((metadata->>'zeroResults')::boolean, false) = false
    AND coalesce((metadata->>'resultCount')::int, 1) > 0
    AND coalesce(metadata->>'tab', '') NOT IN ('users', 'user', 'sellers', 'seller', 'account', 'profile')
    AND (
      coalesce(path, '') LIKE '/marketplace%'
      OR coalesce(path, '') LIKE '/pokemon/marketplace%'
    )
    AND length(trim(coalesce(metadata->>'query', ''))) BETWEEN 2 AND 36
  GROUP BY 1, 2, 3
),
combined AS (
  SELECT norm_q, display_q, actor_key, latest_at, is_24h, actor_score, 1 AS prio FROM card_actor_terms
  UNION ALL
  SELECT norm_q, display_q, actor_key, latest_at, is_24h, actor_score, 2 AS prio FROM search_actor_terms
),
ranked AS (
  SELECT
    norm_q,
    (array_agg(display_q ORDER BY prio ASC, actor_score DESC, latest_at DESC))[1] AS query,
    round(sum(actor_score)::numeric, 2)::float8 AS score,
    count(DISTINCT actor_key)::bigint AS actors,
    bool_or(is_24h) AS has_24h,
    max(latest_at) AS latest_at
  FROM combined
  GROUP BY norm_q
)
SELECT query, score, actors, has_24h
FROM ranked
ORDER BY has_24h DESC, score DESC, actors DESC, latest_at DESC
LIMIT $1
"#;

const SATELLITE_TRENDING_SQL: &str = r#"
WITH
card_actor_terms AS (
  SELECT
    lower(trim(coalesce(e.metadata->>'name', ''))) AS norm_q,
    trim(coalesce(e.metadata->>'name', '')) AS display_q,
    coalesce(e.user_uid, e.metadata->>'visitorId', e.metadata->>'sessionId', 'anon:' || e.id::text) AS actor_key,
    max(e.occurred_at) AS latest_at,
    bool_or(e.occurred_at >= now() - interval '24 hours') AS is_24h,
    least(sum(
      (CASE e.event_type
        WHEN 'sale' THEN 12.0
        WHEN 'reserve' THEN 10.0
        WHEN 'cart_add' THEN 8.0
        WHEN 'search' THEN 6.0
        WHEN 'click' THEN 4.0
        ELSE 2.0
      END) * (CASE WHEN e.occurred_at >= now() - interval '24 hours' THEN 4.0 ELSE 1.0 END)
    ), 24.0) AS actor_score
  FROM public.marketplace_card_events e
  WHERE e.occurred_at >= now() - interval '7 days'
    AND (
      e.user_uid IS NOT NULL
      OR e.metadata ? 'sessionId'
      OR e.metadata ? 'visitorId'
      OR e.event_type IN ('click', 'search', 'cart_add', 'reserve', 'sale')
    )
    AND (
      coalesce(e.metadata->>'path', '') LIKE $2
      OR coalesce(e.metadata->>'imageUrl', '') LIKE $3
    )
    AND length(trim(coalesce(e.metadata->>'name', ''))) BETWEEN 2 AND 36
  GROUP BY 1, 2, 3
),
search_actor_terms AS (
  SELECT
    lower(trim(regexp_replace(metadata->>'query', '\s+', ' ', 'g'))) AS norm_q,
    trim(regexp_replace(metadata->>'query', '\s+', ' ', 'g')) AS display_q,
    coalesce(visitor_id, session_id, 'anon:' || id::text) AS actor_key,
    max(occurred_at) AS latest_at,
    bool_or(occurred_at >= now() - interval '24 hours') AS is_24h,
    least(sum(
      CASE WHEN occurred_at >= now() - interval '24 hours' THEN 20.0 ELSE 5.0 END
    ), 24.0) AS actor_score
  FROM public.marketplace_ux_events
  WHERE event_type = 'search_submitted'
    AND occurred_at >= now() - interval '7 days'
    AND coalesce((metadata->>'zeroResults')::boolean, false) = false
    AND coalesce((metadata->>'resultCount')::int, 1) > 0
    AND coalesce(metadata->>'tab', '') NOT IN ('users', 'user', 'sellers', 'seller', 'account', 'profile')
    AND coalesce(path, '') LIKE $2
    AND length(trim(coalesce(metadata->>'query', ''))) BETWEEN 2 AND 36
  GROUP BY 1, 2, 3
),
combined AS (
  SELECT norm_q, display_q, actor_key, latest_at, is_24h, actor_score, 1 AS prio FROM card_actor_terms
  UNION ALL
  SELECT norm_q, display_q, actor_key, latest_at, is_24h, actor_score, 2 AS prio FROM search_actor_terms
),
ranked AS (
  SELECT
    norm_q,
    (array_agg(display_q ORDER BY prio ASC, actor_score DESC, latest_at DESC))[1] AS query,
    round(sum(actor_score)::numeric, 2)::float8 AS score,
    count(DISTINCT actor_key)::bigint AS actors,
    bool_or(is_24h) AS has_24h,
    max(latest_at) AS latest_at
  FROM combined
  GROUP BY norm_q
)
SELECT query, score, actors, has_24h
FROM ranked
ORDER BY has_24h DESC, score DESC, actors DESC, latest_at DESC
LIMIT $1
"#;

async fn fetch_trending_rows(
    state: &RouteState,
    game_id: &str,
    limit: i64,
) -> Result<Vec<TrendingItem>, sqlx::Error> {
    let fetch_limit = (limit * 2).min(24);
    let rows = if game_id == "pokemon" {
        pg::pool_rows(
            state.api.read(),
            POKEMON_TRENDING_SQL,
            &[Bind::Int(fetch_limit)],
        )
        .await?
    } else {
        let slug = game_slug(game_id);
        let path_like = format!("/{slug}/marketplace%");
        let img_like = format!("/card-images/{slug}/%");
        pg::pool_rows(
            state.api.read(),
            SATELLITE_TRENDING_SQL,
            &[
                Bind::Int(fetch_limit),
                Bind::Text(path_like),
                Bind::Text(img_like),
            ],
        )
        .await?
    };

    let parsed = rows
        .into_iter()
        .map(|row| TrendingItem {
            query: js::string_or_empty(row.get("query")),
            score: js::number(row.get("score")),
            actors: js::number(row.get("actors")) as i64,
            window: if js::truthy(row.get("has_24h")) {
                "24h"
            } else {
                "7d"
            },
        })
        .collect();

    Ok(dedupe_trending_items(parsed, limit as usize))
}

async fn cached_trending(
    state: &RouteState,
    game_id: &str,
    limit: i64,
) -> Result<(Arc<Vec<TrendingItem>>, &'static str), sqlx::Error> {
    {
        let guard = CACHE.lock().await;
        if let Some(map) = guard.as_ref() {
            if let Some(entry) = map.get(game_id) {
                if entry.created.elapsed() < CACHE_TTL {
                    return Ok((Arc::clone(&entry.items), "cache_hit"));
                }
            }
        }
    }

    let fresh = Arc::new(fetch_trending_rows(state, game_id, MAX_LIMIT).await?);
    {
        let mut guard = CACHE.lock().await;
        let map = guard.get_or_insert_with(HashMap::new);
        if map.len() >= MAX_CACHE_GAMES && !map.contains_key(game_id) {
            if let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, entry)| entry.created)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest_key);
            }
        }
        map.insert(
            game_id.to_owned(),
            CacheEntry {
                items: Arc::clone(&fresh),
                created: Instant::now(),
            },
        );
    }

    let _ = limit;
    Ok((fresh, "live_db"))
}

pub async fn handler(State(state): State<RouteState>, method: Method, uri: Uri) -> Response {
    if method == Method::OPTIONS {
        return http::json_with(
            StatusCode::OK,
            json!({ "ok": true }),
            &[("allow", "GET, OPTIONS")],
        );
    }
    if method != Method::GET {
        return util::method_not_allowed("GET, OPTIONS");
    }

    let q = http::Query::from_uri(&uri);
    let game_id = normalize_game_id(q.search_param("game").unwrap_or("pokemon"));
    let limit = util::js_limit(q.search_param("limit"), DEFAULT_LIMIT, MAX_LIMIT);
    let started = Instant::now();

    match cached_trending(&state, &game_id, limit).await {
        Ok((all_items, source)) => {
            let items: Vec<Value> = all_items
                .iter()
                .take(limit as usize)
                .map(|item| {
                    json!({
                        "query": item.query,
                        "score": item.score,
                        "actors": item.actors,
                        "window": item.window,
                    })
                })
                .collect();
            let has_24h = all_items
                .iter()
                .take(limit as usize)
                .any(|item| item.window == "24h");
            let window = if has_24h { "24h" } else { "7d" };
            let duration = started.elapsed().as_millis();
            let timing = format!("searchbar-trending;dur={duration}");
            http::json_with(
                StatusCode::OK,
                json!({
                    "ok": true,
                    "game": game_id,
                    "window": window,
                    "source": source,
                    "items": items,
                }),
                &[
                    (
                        "cache-control",
                        "public, max-age=60, s-maxage=180, stale-while-revalidate=300",
                    ),
                    ("server-timing", &timing),
                ],
            )
        }
        Err(error) => util::db_error("searchbar-trending", &error, "Trending searches failed."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_game_ids_and_slugs() {
        assert_eq!(normalize_game_id(""), "pokemon");
        assert_eq!(normalize_game_id("Pokemon"), "pokemon");
        assert_eq!(normalize_game_id("one-piece"), "one_piece");
        assert_eq!(normalize_game_id("dragon_ball_super"), "dragon_ball_super");
        assert_eq!(normalize_game_id("../etc/passwd"), "pokemon");
        assert_eq!(game_slug("pokemon"), "");
        assert_eq!(game_slug("one_piece"), "one-piece");
        assert_eq!(game_slug("dragon_ball_super"), "dragon-ball-super");
    }

    #[test]
    fn cleans_and_validates_trending_queries() {
        assert_eq!(
            clean_trending_query("  Charizard   ex  "),
            Some("Charizard ex".to_owned())
        );
        assert_eq!(
            clean_trending_query("OP05-119"),
            Some("OP05-119".to_owned())
        );
        assert_eq!(clean_trending_query("199/165"), Some("199/165".to_owned()));
        assert_eq!(clean_trending_query("a"), None);
        assert_eq!(clean_trending_query("12345"), None);
        assert_eq!(clean_trending_query("user@example.com"), None);
        assert_eq!(clean_trending_query("https://pokoin.com"), None);
        assert_eq!(clean_trending_query("bad\nline"), None);
    }

    #[test]
    fn deduplicates_case_insensitively_and_caps_limit() {
        let items = vec![
            TrendingItem {
                query: "Charizard".into(),
                score: 55.0,
                actors: 4,
                window: "24h",
            },
            TrendingItem {
                query: "charizard".into(),
                score: 20.0,
                actors: 1,
                window: "24h",
            },
            TrendingItem {
                query: "Articuno".into(),
                score: 48.0,
                actors: 2,
                window: "24h",
            },
            TrendingItem {
                query: "bad@email.com".into(),
                score: 99.0,
                actors: 9,
                window: "24h",
            },
            TrendingItem {
                query: "Snorlax".into(),
                score: 30.0,
                actors: 2,
                window: "24h",
            },
        ];
        let deduped = dedupe_trending_items(items, 2);
        assert_eq!(deduped.len(), 2);
        assert_eq!(deduped[0].query, "Charizard");
        assert_eq!(deduped[1].query, "Articuno");
    }
}
