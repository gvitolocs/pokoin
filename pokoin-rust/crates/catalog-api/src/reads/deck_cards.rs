//! `GET /api/deck-cards?game=<id>` — compact playable card list for the deck
//! builder, built once per game and cached in memory until the row count or
//! `max(updated_at)` changes (checked at most once a minute) or six hours pass.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, Method, StatusCode, Uri};
use axum::response::Response;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use pokoin_api_common::{game, http, RouteState};
use serde_json::{json, Map, Number, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

use super::util;

const CACHE_CONTROL: &str = "public, max-age=300, s-maxage=3600";
const CHECK_INTERVAL: Duration = Duration::from_secs(60);
const MAX_AGE: Duration = Duration::from_secs(6 * 60 * 60);
const MAX_PRINTINGS: usize = 24;
const CDN_PREFIX: &str = "https://cdn.pokoin.com/";

const FIELDS: [&str; 11] = [
    "key",
    "name",
    "kind",
    "cost",
    "colors",
    "stats",
    "cardId",
    "number",
    "set",
    "image",
    "printings",
];

const META_SQL: &str = "
  select count(*)::bigint, max(updated_at)
  from public.deck_card_facts
  where game_id = $1";

const FACTS_SQL: &str = "
  select card_id, rule_key, rule_name, kind, cost::text as cost, colors, stats::text as stats
  from public.deck_card_facts
  where game_id = $1
  order by rule_key asc, card_id desc";

const CATALOG_SQL: &str = "
  select card_id,
         coalesce(card_number, '') as card_number,
         coalesce(product_variant, '') as product_variant,
         coalesce(set_name, '') as set_name,
         coalesce(nullif(homepage_image_url, ''),
                  nullif(preview_image_url, ''),
                  nullif(cdn_image_url, ''),
                  nullif(image_url, ''),
                  '') as image_url
  from public.marketplace_search_candidates
  where card_id = any($1::bigint[])";

#[derive(Clone)]
struct CachedPayload {
    built_at: Instant,
    checked_at: Instant,
    row_count: i64,
    updated_at: Option<DateTime<Utc>>,
    etag: String,
    body: Bytes,
}

/// One list is built at a time, whatever the game: that bounds what a cold start takes.
static BUILDING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

type CacheMap = HashMap<String, CachedPayload>;
type LockMap = HashMap<String, Arc<tokio::sync::Mutex<()>>>;

fn cache() -> &'static RwLock<CacheMap> {
    static CACHE: OnceLock<RwLock<CacheMap>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn build_lock(game_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<RwLock<LockMap>> = OnceLock::new();
    let map = LOCKS.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(read) = map.read() {
        if let Some(lock) = read.get(game_id) {
            return lock.clone();
        }
    }
    let mut write = map.write().expect("build locks poisoned");
    write
        .entry(game_id.to_string())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

type FactTuple = (
    i64,
    String,
    String,
    String,
    Option<String>,
    Vec<String>,
    String,
);
type CatalogTuple = (i64, String, String, String, String);

struct FactRow {
    card_id: i64,
    rule_key: String,
    rule_name: String,
    kind: String,
    cost: Option<String>,
    colors: Vec<String>,
    stats: String,
}

#[derive(Clone)]
struct CatalogRow {
    card_number: String,
    product_variant: String,
    set_name: String,
    image_url: String,
}

#[derive(Debug)]
enum BuildError {
    CatalogUnavailable,
    Db(sqlx::Error),
}

pub async fn handler(
    State(state): State<RouteState>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if method != Method::GET {
        return util::method_not_allowed("GET");
    }
    let q = http::Query::from_uri(&uri);
    let raw_game = q.search_param("game").unwrap_or("").trim();
    let game_id = game::normalize_ingest_game(raw_game);
    if game_id.is_empty() {
        return http::json(StatusCode::NOT_FOUND, json!({ "error": "Unknown game." }));
    }

    let payload = match load_cached(state.api.read(), &state, &game_id).await {
        Ok(payload) => payload,
        Err(BuildError::CatalogUnavailable) => {
            return http::json(
                StatusCode::SERVICE_UNAVAILABLE,
                json!({ "error": "Game catalog is unavailable." }),
            );
        }
        Err(BuildError::Db(error)) => {
            return util::db_error("deck-cards", &error, "Deck cards lookup failed.");
        }
    };

    respond(&headers, &payload)
}

fn respond(headers: &HeaderMap, payload: &CachedPayload) -> Response {
    let mut response_headers = http::READ_CORS.to_vec();
    response_headers.push(("cache-control", CACHE_CONTROL));
    response_headers.push(("etag", &payload.etag));

    if if_none_match_has(headers, &payload.etag) {
        return http::raw(
            StatusCode::NOT_MODIFIED,
            "application/json; charset=utf-8",
            Body::empty(),
            &response_headers,
        );
    }

    http::raw(
        StatusCode::OK,
        "application/json; charset=utf-8",
        Body::from(payload.body.clone()),
        &response_headers,
    )
}

fn needs_rebuild(
    entry: &CachedPayload,
    row_count: i64,
    updated_at: Option<DateTime<Utc>>,
    now: Instant,
) -> bool {
    entry.row_count != row_count
        || entry.updated_at != updated_at
        || now.duration_since(entry.built_at) >= MAX_AGE
}

fn get_cached(game_id: &str) -> Option<CachedPayload> {
    cache()
        .read()
        .ok()
        .and_then(|map| map.get(game_id).cloned())
}

fn set_cached(game_id: &str, entry: CachedPayload) {
    if let Ok(mut map) = cache().write() {
        map.insert(game_id.to_string(), entry);
    }
}

async fn load_cached(
    facts_pool: &PgPool,
    state: &RouteState,
    game_id: &str,
) -> Result<CachedPayload, BuildError> {
    let cached = get_cached(game_id);
    let now = Instant::now();
    if let Some(entry) = cached.as_ref() {
        if now.duration_since(entry.checked_at) < CHECK_INTERVAL
            && now.duration_since(entry.built_at) < MAX_AGE
        {
            return Ok(entry.clone());
        }
    }

    let meta: Result<(i64, Option<DateTime<Utc>>), sqlx::Error> = sqlx::query_as(META_SQL)
        .bind(game_id)
        .fetch_one(facts_pool)
        .await;
    let (row_count, updated_at) = match meta {
        Ok(pair) => pair,
        Err(error) => {
            if let Some(stale) = cached {
                return Ok(stale);
            }
            return Err(BuildError::Db(error));
        }
    };

    if let Some(mut entry) = cached.clone() {
        if !needs_rebuild(&entry, row_count, updated_at, now) {
            entry.checked_at = now;
            set_cached(game_id, entry.clone());
            return Ok(entry);
        }
    }

    let lock = build_lock(game_id);
    // When a previous good list exists, serve it immediately if another request
    // is already rebuilding. On a cold cache, wait and reuse the built entry.
    let _guard = if let Some(stale) = cached.as_ref() {
        match lock.try_lock() {
            Ok(guard) => guard,
            Err(_) => return Ok(stale.clone()),
        }
    } else {
        let guard = lock.lock().await;
        if let Some(fresh) = get_cached(game_id) {
            if !needs_rebuild(&fresh, row_count, updated_at, Instant::now()) {
                return Ok(fresh);
            }
        }
        guard
    };

    let catalog_pool = if row_count > 0 {
        match state.api.game_pool(game_id).await {
            Some(pool) => Some(pool),
            None => {
                if let Some(stale) = cached {
                    return Ok(stale);
                }
                return Err(BuildError::CatalogUnavailable);
            }
        }
    } else {
        None
    };

    let turn = BUILDING.acquire().await;
    let built = build_payload(facts_pool, catalog_pool.as_ref(), game_id).await;
    drop(turn);
    match built {
        Ok((body, etag)) => {
            let built_at = Instant::now();
            let entry = CachedPayload {
                built_at,
                checked_at: built_at,
                row_count,
                updated_at,
                etag,
                body,
            };
            set_cached(game_id, entry.clone());
            Ok(entry)
        }
        Err(error) => {
            if let Some(stale) = cached {
                return Ok(stale);
            }
            Err(BuildError::Db(error))
        }
    }
}

/// Build the serialized response body and strong ETag for `game_id`.
async fn build_payload(
    facts_pool: &PgPool,
    catalog_pool: Option<&PgPool>,
    game_id: &str,
) -> Result<(Bytes, String), sqlx::Error> {
    let raw_facts: Vec<FactTuple> = sqlx::query_as(FACTS_SQL)
        .bind(game_id)
        .fetch_all(facts_pool)
        .await?;
    let facts: Vec<FactRow> = raw_facts
        .into_iter()
        .map(
            |(card_id, rule_key, rule_name, kind, cost, colors, stats)| FactRow {
                card_id,
                rule_key,
                rule_name,
                kind,
                cost,
                colors,
                stats,
            },
        )
        .collect();

    let mut catalog: HashMap<i64, CatalogRow> = HashMap::new();
    if !facts.is_empty() {
        let Some(pool) = catalog_pool else {
            return Err(sqlx::Error::Protocol(
                "missing catalog pool for non-empty facts".to_string(),
            ));
        };
        let ids: Vec<i64> = facts.iter().map(|r| r.card_id).collect();
        let rows: Vec<CatalogTuple> = sqlx::query_as(CATALOG_SQL)
            .bind(&ids)
            .fetch_all(pool)
            .await?;
        for (card_id, card_number, product_variant, set_name, image_url) in rows {
            catalog.insert(
                card_id,
                CatalogRow {
                    card_number,
                    product_variant,
                    set_name,
                    image_url,
                },
            );
        }
    }

    Ok(assemble_payload(game_id, facts, &catalog))
}

/// Writes the document card by card: the largest games have over 100,000 printings, and a tree of the whole list would take
/// several hundred megabytes for a moment.
fn assemble_payload(
    game_id: &str,
    facts: Vec<FactRow>,
    catalog: &HashMap<i64, CatalogRow>,
) -> (Bytes, String) {
    let mut grouped: BTreeMap<String, Vec<FactRow>> = BTreeMap::new();
    for mut fact in facts {
        let key = std::mem::take(&mut fact.rule_key);
        grouped.entry(key).or_default().push(fact);
    }

    let count = grouped.len();
    let mut cards: Vec<u8> = vec![b'['];
    for (key, mut group) in grouped {
        group.sort_by_key(|row| lead_rank(row.card_id, catalog.get(&row.card_id)));

        let lead = &group[0];
        let (lead_number, lead_set, lead_image) = printed(catalog.get(&lead.card_id));
        let printings: Vec<Value> = group
            .iter()
            .take(MAX_PRINTINGS)
            .map(|row| {
                let (number, set, image) = printed(catalog.get(&row.card_id));
                encode_printing(
                    &row.card_id.to_string(),
                    number,
                    set,
                    image,
                    lead_number,
                    lead_set,
                    lead_image,
                )
            })
            .collect();

        if cards.len() > 1 {
            cards.push(b',');
        }
        let stats = serde_json::from_str(&lead.stats).unwrap_or(Value::Null);
        let card = json!([
            key,
            lead.rule_name,
            lead.kind,
            parse_cost(lead.cost.as_deref()),
            lead.colors,
            clean_stats(&stats),
            lead.card_id.to_string(),
            lead_number,
            lead_set,
            lead_image,
            printings,
        ]);
        cards.extend_from_slice(card.to_string().as_bytes());
    }
    cards.push(b']');

    let version = hex::encode(&Sha256::digest(&cards)[..8]);
    let etag = format!("\"dc-{game_id}-{version}\"");
    let head = format!(
        "{{\"game\":{},\"version\":\"{version}\",\"count\":{count},\"fields\":{},\"cards\":",
        json!(game_id),
        json!(FIELDS),
    );
    let mut body = Vec::with_capacity(head.len() + cards.len() + 1);
    body.extend_from_slice(head.as_bytes());
    body.extend_from_slice(&cards);
    body.push(b'}');
    (Bytes::from(body), etag)
}

/// Number, set and picture path of a printing.
fn printed(cat: Option<&CatalogRow>) -> (&str, &str, &str) {
    cat.map_or(("", "", ""), |c| {
        (
            c.card_number.as_str(),
            c.set_name.as_str(),
            strip_cdn_prefix(&c.image_url),
        )
    })
}

/// Plain printings lead: no `product_variant`, no `|` in number, has a picture;
/// newest `card_id` breaks ties.
fn lead_rank(card_id: i64, cat: Option<&CatalogRow>) -> (bool, bool, bool, Reverse<i64>) {
    let has_variant = cat.is_some_and(|c| !c.product_variant.trim().is_empty());
    let has_bar = cat.is_some_and(|c| c.card_number.contains('|'));
    let missing_image = cat.is_none_or(|c| strip_cdn_prefix(&c.image_url).is_empty());
    (has_variant, has_bar, missing_image, Reverse(card_id))
}

/// Drop empty keys (`null`, `""`, `[]`, `{}`) from `stats` to keep payloads small.
fn clean_stats(value: &Value) -> Value {
    let Some(obj) = value.as_object() else {
        return Value::Object(Map::new());
    };
    let mut out = Map::new();
    for (k, v) in obj {
        let empty = match v {
            Value::Null => true,
            Value::String(s) => s.trim().is_empty(),
            Value::Array(a) => a.is_empty(),
            Value::Object(m) => m.is_empty(),
            _ => false,
        };
        if !empty {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

/// Encode a printing tuple omitting `number`/`set`/`image` when they equal
/// the lead and trimming trailing empty strings.
fn encode_printing(
    card_id: &str,
    number: &str,
    set_name: &str,
    image: &str,
    lead_number: &str,
    lead_set: &str,
    lead_image: &str,
) -> Value {
    let num = if number == lead_number { "" } else { number };
    let set = if set_name == lead_set { "" } else { set_name };
    let img = if image == lead_image { "" } else { image };
    let mut parts = vec![card_id, num, set, img];
    while parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    Value::Array(
        parts
            .into_iter()
            .map(|s| Value::String(s.to_string()))
            .collect(),
    )
}

fn strip_cdn_prefix(url: &str) -> &str {
    let trimmed = url.trim();
    trimmed
        .strip_prefix(CDN_PREFIX)
        .or_else(|| trimmed.strip_prefix("http://cdn.pokoin.com/"))
        .unwrap_or(trimmed)
}

fn parse_cost(raw: Option<&str>) -> Value {
    let Some(text) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Value::Null;
    };
    if let Ok(n) = text.parse::<i64>() {
        return Value::Number(Number::from(n));
    }
    if let Ok(f) = text.parse::<f64>() {
        if f.is_finite() {
            if f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
                return Value::Number(Number::from(f as i64));
            }
            if let Some(n) = Number::from_f64(f) {
                return Value::Number(n);
            }
        }
    }
    Value::Null
}

fn if_none_match_has(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .any(|candidate| candidate == "*" || candidate.trim_start_matches("W/").trim() == etag)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::header::{CACHE_CONTROL as HDR_CACHE, ETAG, IF_NONE_MATCH};
    use http_body_util::BodyExt;
    use sqlx::postgres::PgPoolOptions;

    #[test]
    fn helpers_strip_cdn_prefix_and_parse_cost() {
        assert_eq!(
            strip_cdn_prefix("https://cdn.pokoin.com/42_card_homepage.webp"),
            "42_card_homepage.webp"
        );
        assert_eq!(strip_cdn_prefix("42.webp"), "42.webp");
        assert_eq!(strip_cdn_prefix(""), "");

        assert_eq!(parse_cost(Some("3")), json!(3));
        assert_eq!(parse_cost(Some("2.0")), json!(2));
        assert_eq!(parse_cost(Some("1.5")), json!(1.5));
        assert_eq!(parse_cost(None), Value::Null);
        assert_eq!(parse_cost(Some("")), Value::Null);

        let mut headers = HeaderMap::new();
        headers.insert(IF_NONE_MATCH, "W/\"dc-one_piece-abc\"".parse().unwrap());
        assert!(if_none_match_has(&headers, "\"dc-one_piece-abc\""));
        assert!(!if_none_match_has(&headers, "\"dc-one_piece-xyz\""));
    }

    #[test]
    fn ranks_plain_with_image_ahead_of_variants_and_bars() {
        let plain_old = CatalogRow {
            card_number: "OP01-016".into(),
            product_variant: "".into(),
            set_name: "Romance Dawn".into(),
            image_url: "10.webp".into(),
        };
        let plain_new = CatalogRow {
            card_number: "OP01-016".into(),
            product_variant: "".into(),
            set_name: "Romance Dawn".into(),
            image_url: "20.webp".into(),
        };
        let alt_art = CatalogRow {
            card_number: "OP01-016".into(),
            product_variant: "Alternate Art".into(),
            set_name: "Romance Dawn".into(),
            image_url: "30.webp".into(),
        };
        let bar = CatalogRow {
            card_number: "Holo | OP01-016".into(),
            product_variant: "".into(),
            set_name: "Romance Dawn".into(),
            image_url: "40.webp".into(),
        };
        let no_img = CatalogRow {
            card_number: "OP01-016".into(),
            product_variant: "".into(),
            set_name: "Romance Dawn".into(),
            image_url: "".into(),
        };

        let mut ids = [
            (10, &plain_old),
            (20, &plain_new),
            (30, &alt_art),
            (40, &bar),
            (50, &no_img),
        ];
        ids.sort_by_key(|(id, cat)| lead_rank(*id, Some(cat)));
        let order: Vec<i64> = ids.iter().map(|(id, _)| *id).collect();
        assert_eq!(order, vec![20, 10, 50, 40, 30]);
    }

    #[test]
    fn refreshes_on_count_change_updated_at_or_six_hour_age() {
        let built = Instant::now();
        let entry = CachedPayload {
            built_at: built,
            checked_at: built,
            row_count: 100,
            updated_at: None,
            etag: "\"e\"".into(),
            body: Bytes::new(),
        };
        assert!(!needs_rebuild(
            &entry,
            100,
            None,
            built + Duration::from_secs(60)
        ));
        assert!(needs_rebuild(
            &entry,
            99,
            None,
            built + Duration::from_secs(60)
        ));
        assert!(needs_rebuild(&entry, 100, None, built + MAX_AGE));
    }

    #[test]
    fn compacts_stats_and_shortens_matching_printings_and_measures_size() {
        assert_eq!(
            clean_stats(&json!({"power": 2000, "empty": "", "nil": null, "arr": [], "obj": {}})),
            json!({"power": 2000})
        );
        assert_eq!(
            encode_printing("10", "OP01-016", "Set A", "10.webp", "OP01-016", "Set A", "10.webp"),
            json!(["10"])
        );
        assert_eq!(
            encode_printing("11", "OP01-016", "Set A", "11.webp", "OP01-016", "Set A", "10.webp"),
            json!(["11", "", "", "11.webp"])
        );
        assert_eq!(
            encode_printing(
                "12",
                "OP01-016a",
                "Set A",
                "10.webp",
                "OP01-016",
                "Set A",
                "10.webp"
            ),
            json!(["12", "OP01-016a"])
        );

        let mut facts = Vec::with_capacity(2000);
        let mut catalog = HashMap::with_capacity(2000);
        for i in 0..1000 {
            let lead_id = (i * 2 + 1) as i64;
            let alt_id = lead_id + 1;
            let key = format!("OP01-{:03}", i + 1);
            let num = key.clone();
            facts.push(FactRow {
                card_id: lead_id,
                rule_key: key.clone(),
                rule_name: format!("Card {}", i + 1),
                kind: "character".into(),
                cost: Some("2".into()),
                colors: vec!["Red".into()],
                stats: json!({"power": 3000, "empty": "", "nil": null}).to_string(),
            });
            facts.push(FactRow {
                card_id: alt_id,
                rule_key: key,
                rule_name: format!("Card {}", i + 1),
                kind: "character".into(),
                cost: Some("2".into()),
                colors: vec!["Red".into()],
                stats: json!({"power": 3000}).to_string(),
            });
            catalog.insert(
                lead_id,
                CatalogRow {
                    card_number: num.clone(),
                    product_variant: "".into(),
                    set_name: "Romance Dawn".into(),
                    image_url: format!("{lead_id}_card_homepage.webp"),
                },
            );
            catalog.insert(
                alt_id,
                CatalogRow {
                    card_number: num,
                    product_variant: "Alternate Art".into(),
                    set_name: "Romance Dawn".into(),
                    image_url: format!("{alt_id}_card_homepage.webp"),
                },
            );
        }
        let (bytes, _) = assemble_payload("one_piece", facts, &catalog);
        eprintln!(
            "deck-cards compact payload for 1000 cards (2 printings each): {} bytes",
            bytes.len()
        );
        assert!(
            bytes.len() < 200_000,
            "unexpectedly large payload: {}",
            bytes.len()
        );
    }

    #[tokio::test]
    async fn endpoint_returns_cards_etag_304_empty_and_404() {
        let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
            eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
            return;
        };

        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect test db");

        sqlx::query("drop table if exists public.deck_card_facts")
            .execute(&pool)
            .await
            .expect("drop facts");
        sqlx::query(
            "create table public.deck_card_facts (
               game_id text not null,
               card_id bigint not null,
               rule_key text not null,
               rule_name text not null,
               kind text not null default '',
               cost numeric,
               colors text[] not null default '{}',
               stats jsonb not null default '{}'::jsonb,
               source text not null default '',
               updated_at timestamptz not null default now(),
               primary key (game_id, card_id)
             )",
        )
        .execute(&pool)
        .await
        .expect("create facts");
        sqlx::query(
            "create index deck_card_facts_game_rule_key_idx
             on public.deck_card_facts (game_id, rule_key)",
        )
        .execute(&pool)
        .await
        .expect("create index");
        sqlx::query("drop table if exists public.marketplace_search_candidates")
            .execute(&pool)
            .await
            .expect("drop candidates");
        sqlx::query(
            "create table public.marketplace_search_candidates (
               card_id bigint primary key,
               card_number text,
               product_variant text,
               set_name text,
               homepage_image_url text,
               preview_image_url text,
               cdn_image_url text,
               image_url text
             )",
        )
        .execute(&pool)
        .await
        .expect("create candidates");

        sqlx::query(
            "insert into public.marketplace_search_candidates
               (card_id, card_number, product_variant, set_name, homepage_image_url)
             values
               (10, 'OP01-016', '', 'Romance Dawn', 'https://cdn.pokoin.com/10_nami.webp'),
               (11, 'OP01-016', 'Alternate Art', 'Romance Dawn', 'https://cdn.pokoin.com/11_nami.webp')",
        )
        .execute(&pool)
        .await
        .expect("seed candidates");
        sqlx::query(
            "insert into public.deck_card_facts
               (game_id, card_id, rule_key, rule_name, kind, cost, colors, stats, source)
             values
               ('pokemon', 10, 'OP01-016', 'Nami', 'character', 1, array['Red'], '{\"power\":2000}'::jsonb, 'link'),
               ('pokemon', 11, 'OP01-016', 'Nami', 'character', 1, array['Red'], '{\"power\":2000}'::jsonb, 'number_name')",
        )
        .execute(&pool)
        .await
        .expect("seed facts");

        let api = pokoin_api_common::ApiState::new(pool.clone(), pool.clone(), None, 2);
        let state = RouteState::new(api, pokoin_accounts::DomainState::from_env());

        let unknown = handler(
            State(state.clone()),
            Method::GET,
            HeaderMap::new(),
            "/api/deck-cards?game=not_a_game".parse().unwrap(),
        )
        .await;
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);

        let empty = handler(
            State(state.clone()),
            Method::GET,
            HeaderMap::new(),
            "/api/deck-cards?game=lorcana".parse().unwrap(),
        )
        .await;
        assert_eq!(empty.status(), StatusCode::OK);
        let empty_bytes = empty.into_body().collect().await.unwrap().to_bytes();
        let empty_json: Value = serde_json::from_slice(&empty_bytes).unwrap();
        assert_eq!(empty_json["count"], json!(0));
        assert_eq!(empty_json["cards"], json!([]));

        let ok = handler(
            State(state.clone()),
            Method::GET,
            HeaderMap::new(),
            "/api/deck-cards?game=pokemon".parse().unwrap(),
        )
        .await;
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(
            ok.headers().get(HDR_CACHE).and_then(|v| v.to_str().ok()),
            Some(CACHE_CONTROL)
        );
        let etag = ok
            .headers()
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .expect("etag")
            .to_string();
        let body_bytes = ok.into_body().collect().await.unwrap().to_bytes();
        let doc: Value = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(doc["count"], json!(1));
        assert_eq!(doc["fields"], json!(FIELDS));
        let row = &doc["cards"][0];
        assert_eq!(row[0], json!("OP01-016"));
        assert_eq!(row[1], json!("Nami"));
        assert_eq!(
            row[6],
            json!("10"),
            "plain printing wins over alternate art"
        );
        assert_eq!(row[9], json!("10_nami.webp"));
        assert_eq!(row[10].as_array().map(Vec::len), Some(2));

        let mut inm = HeaderMap::new();
        inm.insert(IF_NONE_MATCH, etag.parse().unwrap());
        let not_modified = handler(
            State(state),
            Method::GET,
            inm,
            "/api/deck-cards?game=pokemon".parse().unwrap(),
        )
        .await;
        assert_eq!(not_modified.status(), StatusCode::NOT_MODIFIED);
    }

    #[tokio::test]
    async fn concurrent_requests_build_once_and_stale_answers_while_building() {
        let same = build_lock("r218-lock");
        assert!(
            Arc::ptr_eq(&same, &build_lock("r218-lock")),
            "one lock per game"
        );
        assert!(
            !Arc::ptr_eq(&same, &build_lock("r218-other")),
            "games build independently"
        );

        let held = same.try_lock().expect("free lock");
        assert!(
            same.try_lock().is_err(),
            "a second builder finds the lock held and answers the stale list"
        );
        drop(held);
        assert!(
            same.try_lock().is_ok(),
            "the lock is released after a build"
        );

        let now = Instant::now();
        let entry = CachedPayload {
            built_at: now,
            checked_at: now,
            row_count: 100,
            updated_at: None,
            etag: "\"e\"".into(),
            body: Bytes::new(),
        };
        let newer = DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z")
            .expect("fixed date")
            .with_timezone(&Utc);
        assert!(
            needs_rebuild(&entry, 100, Some(newer), now),
            "a newer max(updated_at) renews the list"
        );
        assert!(
            needs_rebuild(&entry, 101, None, now),
            "appearing rows renew the list"
        );
    }

    #[tokio::test]
    async fn unreachable_db_answers_last_good_list_or_error_and_stores_neither() {
        let dead = PgPoolOptions::new()
            .max_connections(2)
            .acquire_timeout(Duration::from_millis(300))
            .connect_lazy("postgresql://nobody@localhost:1/nodb")
            .expect("lazy pool");
        let api = pokoin_api_common::ApiState::new(dead.clone(), dead.clone(), None, 2);
        let state = RouteState::new(api, pokoin_accounts::DomainState::from_env());

        let built_at = Instant::now() - Duration::from_secs(2 * 60);
        let good = CachedPayload {
            built_at,
            checked_at: built_at,
            row_count: 7,
            updated_at: None,
            etag: "\"good\"".into(),
            body: Bytes::from_static(b"{\"good\":true}"),
        };
        set_cached("r218-down", good.clone());

        let served = load_cached(&dead, &state, "r218-down")
            .await
            .expect("last good list");
        assert_eq!(served.body.as_ref(), b"{\"good\":true}");
        let kept = get_cached("r218-down").expect("entry kept");
        assert_eq!(kept.checked_at, built_at, "the failed check stored nothing");

        let cold = load_cached(&dead, &state, "r218-cold").await;
        assert!(
            matches!(cold, Err(BuildError::Db(_))),
            "cold cache without facts answers an error"
        );
        assert!(
            get_cached("r218-cold").is_none(),
            "a failed build is never kept"
        );
    }
}
