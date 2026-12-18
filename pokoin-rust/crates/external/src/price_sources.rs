//! The `sources` block of a price-check comp: CardTrader sold, Pokoin's own
//! sold, Cardmarket's price guide, Cardmarket's scanned seller offers and
//! TCGplayer quotes — one independent feed each, all games, all three comp
//! builders (`read_prices`, `game_comp`, `store_game_comp`).
//!
//! ```jsonc
//! "sources": {
//!   "cardtrader": { "sold": { "<key>": { "grossPkn": 123.4, "pkn": 110.2 } } },
//!   "pokoin":     { "sold": { "<key>": { "grossPkn": 300, "pkn": 300, "sales": 4 } } },
//!   "cardmarket": { "asOf": "2026-11-06",
//!                   "trend": { "<key>": { "eur": 1.23, "grossPkn": 246, "pkn": 246 } },
//!                   "low": { … }, "avg1": { … }, "avg7": { … }, "avg30": { … } },
//!   "cardmarketoffers": { "asOf": "2026-11-10",
//!                   "pro":     { "<key>": { "eur": 20.0, "grossPkn": 4000, "pkn": 4000,
//!                                          "condition": "NM", "language": "IT", … } },
//!                   "private": { "<key>": { … } } },
//!   "tcgplayer":  { "asOf": "2026-11-06", "rateDay": "2026-11-06", "usdPerEur": 1.0812,
//!                   "market": { "<key>": { "usd": 1.5, "grossPkn": 277.47, "pkn": 277.47 } },
//!                   "low": { … }, "mid": { … } }
//! }
//! ```
//!
//! `<key>` is `Match::key()` (`C`, `L`, `F`, `E` in that order, `""` = any
//! copy) restricted to the letters the source honours: CardTrader sold and
//! Cardmarket offers all 16, Pokoin sold `C`/`L`, Cardmarket `F`, TCGplayer
//! `F`/`E`. Only keys with a value are present; a source with no value at all
//! is omitted and its `sourceStatus` is `empty`. A one-of-a-kind item
//! (graded/signed/altered) gets only the `""` key in every source.
//!
//! Every feed is independent: a query error, a missing table, a missing env
//! var or stale data never fails the price check — the source is omitted with
//! status `unavailable` (or `unconfigured` when not configured). All queries
//! are bulk, one per feed per page, run concurrently with the existing ones.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CM_FLOORS_CACHE_TTL: Duration = Duration::from_secs(30);
const CM_PRODUCTS_CACHE_TTL: Duration = Duration::from_secs(600);
const RUN_CACHE_TTL: Duration = Duration::from_secs(60);
const CM_ENGINE_MISSING_RECHECK_SECS: u64 = 300;
const MAX_CACHED_PRODUCTS: usize = 50_000;

fn unix_secs_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn cm_engine_missing_at() -> &'static AtomicU64 {
    static MISSING_AT: AtomicU64 = AtomicU64::new(0);
    &MISSING_AT
}

type RunCacheMap = HashMap<String, (Instant, Option<String>)>;
type CmProductsCacheMap = HashMap<(String, i64), (Instant, Vec<i64>)>;
type CmFloorsCacheMap = HashMap<i64, (Instant, Vec<CmFloor>)>;

fn cm_run_cache() -> &'static RwLock<RunCacheMap> {
    static CACHE: OnceLock<RwLock<RunCacheMap>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn tcgnotify_run_cache() -> &'static RwLock<RunCacheMap> {
    static CACHE: OnceLock<RwLock<RunCacheMap>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cm_products_cache() -> &'static RwLock<CmProductsCacheMap> {
    static CACHE: OnceLock<RwLock<CmProductsCacheMap>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn cm_floors_cache() -> &'static RwLock<CmFloorsCacheMap> {
    static CACHE: OnceLock<RwLock<CmFloorsCacheMap>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Immediately evict newly probed Cardmarket product IDs from the in-memory
/// floor cache so the very next price-check reads the freshly upserted rows.
pub fn invalidate_cm_floors(product_ids: &[i64]) {
    if product_ids.is_empty() {
        return;
    }
    let mut guard = cm_floors_cache()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    for pid in product_ids {
        guard.remove(pid);
    }
}

use serde_json::{json, Map, Value};

use crate::ct_fees::Channel;
use crate::db::DbPools;
use crate::error::ApiError;
use crate::pokoin_sold::PokoinSale;
use crate::price_check::{Match, PriceItem};
use crate::tcgcsv::{self, TcgRow};

/// Round to 2 decimals, half away from zero. Exact decimal halves (1.005,
/// stored as 1.00499…) are nudged away from zero first, so they round up.
pub fn round2(value: f64) -> f64 {
    if !value.is_finite() {
        return value;
    }
    let scaled = value * 100.0;
    let nudge = scaled.abs().max(1.0) * 1e-9;
    (scaled + value.signum() * nudge).round() / 100.0
}

/// `percentile_cont(0.5)` semantics: sort; odd count → the middle value,
/// even → the mean of the two middle values.
pub fn percentile_median(values: &[f64]) -> Option<f64> {
    let mut sorted: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(|a, b| a.total_cmp(b));
    let n = sorted.len();
    if n % 2 == 1 {
        Some(sorted[n / 2])
    } else {
        Some((sorted[n / 2 - 1] + sorted[n / 2]) / 2.0)
    }
}

fn int(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => n.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

fn float(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|n| n.is_finite())
}

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// The item's finish facet: Pokémon's only finish is reverse; the other
/// games' is foil (the sold job stores a game's foil in `reverse`).
pub fn item_finish(item: &PriceItem, game: &str) -> bool {
    if game == "pokemon" { item.reverse } else { item.foil || item.reverse }
}

// ---------------------------------------------------------------- CardTrader

/// One rows query over the last 30 days of `cardtrader_sold_daily` (every
/// CardTrader game database has the table), replacing the old aggregate.
pub const CT_SOLD_SQL: &str = "select blueprint_id, condition, language, reverse, first_edition, graded, \
       median_pkn::float8 as median_pkn \
     from public.cardtrader_sold_daily \
     where blueprint_id = any($1::bigint[]) and observed_day >= current_date - 30 \
       and sold_qty > 0 and median_pkn > 0 \
       and not ((median_pkn between 1999800 and 2001000) or median_pkn >= 19999800)";

/// One decoded row of [`CT_SOLD_SQL`].
#[derive(Clone, Debug, PartialEq)]
pub struct CtSoldRow {
    pub blueprint_id: i64,
    pub condition: String,
    pub language: String,
    pub reverse: bool,
    pub first_edition: bool,
    pub graded: bool,
    pub median_pkn: f64,
}

pub fn ct_sold_row(value: &Value) -> Option<CtSoldRow> {
    Some(CtSoldRow {
        blueprint_id: int(value.get("blueprint_id"))?,
        condition: text(value.get("condition")).trim().to_uppercase(),
        language: text(value.get("language")).trim().to_uppercase(),
        reverse: value.get("reverse") == Some(&Value::Bool(true)),
        first_edition: value.get("first_edition") == Some(&Value::Bool(true)),
        graded: value.get("graded") == Some(&Value::Bool(true)),
        median_pkn: float(value.get("median_pkn"))
            .filter(|pkn| !crate::ct_fees::is_placeholder_pkn(*pkn))?,
    })
}

/// The page's sold rows of one game, or `None` when the query failed (the
/// source is then `unavailable`; a missing table included).
pub async fn fetch_ct_sold(db: &DbPools, game: &str, ct_ids: &[i64]) -> Option<Vec<CtSoldRow>> {
    if ct_ids.is_empty() {
        return Some(Vec::new());
    }
    match db.query(game, CT_SOLD_SQL, &[json!(ct_ids)]).await {
        Ok(rows) => Some(rows.iter().filter_map(ct_sold_row).collect()),
        Err(error) => {
            if error.is_table_missing() {
                tracing::warn!(game, "cardtrader_sold_daily is not migrated in this game; sold source unavailable");
            } else {
                tracing::warn!(game, error = %error, "cardtrader sold query failed; sold source unavailable");
            }
            None
        }
    }
}

/// Does an ungraded sold row share the attributes `m` asks for with the item?
/// Pokémon matches its condition exactly; the other games match that
/// condition or a better one (NM > SP > MP > PL > Poor, as the offers side
/// does). An attribute the item does not state matches any row.
fn ct_row_matches(row: &CtSoldRow, item: &PriceItem, game: &str, m: Match) -> bool {
    if m.condition && !item.condition.is_empty() {
        if game == "pokemon" {
            if row.condition != item.condition {
                return false;
            }
        } else {
            match (
                crate::price_book::condition_index(&row.condition),
                crate::price_book::condition_index(&item.condition),
            ) {
                (Some(row_index), Some(item_index)) if row_index <= item_index => {}
                _ => return false,
            }
        }
    }
    if m.language && !item.language.is_empty() && row.language != item.language {
        return false;
    }
    if m.finish && row.reverse != item_finish(item, game) {
        return false;
    }
    if m.first_edition && row.first_edition != item.first_edition {
        return false;
    }
    true
}

/// The `sources.cardtrader.sold` map of one item: every `Match` key (all 16).
/// `""` is the median over ALL the blueprint's rows (graded included) — the
/// value that also feeds `soldMedianGrossPkn`; every other key uses only
/// ungraded rows. `pkn` is net of CardTrader's fees at `channel`.
pub fn ct_sold_map(rows: &[CtSoldRow], blueprint_id: i64, item: &PriceItem, game: &str, channel: Channel) -> Map<String, Value> {
    let rule = crate::ct_fees::rule();
    let of_card: Vec<&CtSoldRow> = rows.iter().filter(|row| row.blueprint_id == blueprint_id).collect();
    let mut map = Map::new();
    for m in Match::all() {
        if m != Match::ANY && item.one_of_a_kind() {
            continue;
        }
        let values: Vec<f64> = of_card
            .iter()
            .filter(|row| m == Match::ANY || (!row.graded && ct_row_matches(row, item, game, m)))
            .map(|row| row.median_pkn)
            .collect();
        let Some(median) = percentile_median(&values).filter(|v| *v > 0.0) else { continue };
        let gross = round2(median);
        let pkn = rule.net_pkn(gross, channel).map(round2);
        map.insert(m.key(), json!({ "grossPkn": gross, "pkn": pkn }));
    }
    map
}

/// The `""` median over all the blueprint's rows (graded included): today's
/// `soldMedianGrossPkn`, computed in Rust from the rows query.
pub fn sold_median_of(rows: &[CtSoldRow], blueprint_id: i64) -> Option<f64> {
    let values: Vec<f64> = rows
        .iter()
        .filter(|row| row.blueprint_id == blueprint_id)
        .map(|row| row.median_pkn)
        .collect();
    percentile_median(&values).filter(|v| *v > 0.0)
}

// ------------------------------------------------------------------- Pokoin

/// Does a Pokoin sale share the attributes `m` asks for with the item? Exact
/// equality for condition and language; an attribute the item does not state
/// matches any sale.
fn sale_matches(sale: &PokoinSale, item: &PriceItem, m: Match) -> bool {
    if m.condition && !item.condition.is_empty() && sale.condition != item.condition {
        return false;
    }
    if m.language && !item.language.is_empty() && sale.language != item.language {
        return false;
    }
    true
}

/// The `sources.pokoin.sold` map of one item: keys over `C`/`L` only
/// (`""`, `C`, `L`, `CL`), the median price of the matching sales and their
/// count. `pkn == grossPkn` (no CardTrader fee on Pokoin's own sales).
pub fn pokoin_sold_map(sales: &[PokoinSale], item: &PriceItem) -> Map<String, Value> {
    let of_card: Vec<&PokoinSale> = sales.iter().filter(|sale| sale.card_id == item.card_id).collect();
    let mut map = Map::new();
    for m in Match::all() {
        if m.finish || m.first_edition {
            continue; // Pokoin sold honours C and L only
        }
        if m != Match::ANY && item.one_of_a_kind() {
            continue;
        }
        let matching: Vec<&PokoinSale> = of_card.iter().copied().filter(|sale| sale_matches(sale, item, m)).collect();
        if matching.is_empty() {
            continue;
        }
        let Some(gross) = percentile_median(&matching.iter().map(|sale| sale.price_pkn).collect::<Vec<_>>())
            .filter(|v| *v > 0.0)
            .map(round2)
        else {
            continue;
        };
        map.insert(m.key(), json!({ "grossPkn": gross, "pkn": gross, "sales": matching.len() }));
    }
    map
}

// --------------------------------------------------------------- Cardmarket

/// The game's last price-guide run, fresh only while its day is within 4 days
/// of today; `asOf` of the source. Runs in the `"pokemon"` pool.
pub const CM_RUN_SQL: &str =
    "select max(day)::text as day from public.cardmarket_price_guide_runs where game = $1 and day >= current_date - 4";

/// The blueprint's Cardmarket products (`card_market_ids`, a jsonb array of
/// numeric strings) from the game's catalog table, in the game's own pool.
pub fn cm_products_sql(table: &str) -> String {
    format!(
        "select b.id as blueprint_id, cm.id as id_product from {table} b \
         cross join lateral jsonb_array_elements_text(\
             case when jsonb_typeof(b.card_market_ids) = 'array' \
                  then b.card_market_ids else '[]'::jsonb end\
           ) cm(id) where b.id = any($1::bigint[])"
    )
}

/// The newest guide row per product (change-only history: the newest row of a
/// product is its current guide), numeric columns as float8. Runs in the
/// `"pokemon"` pool.
pub const CM_GUIDE_SQL: &str = "select g.id_product, g.day::text as day, \
       g.avg::float8 as avg, g.low::float8 as low, g.trend::float8 as trend, \
       g.avg1::float8 as avg1, g.avg7::float8 as avg7, g.avg30::float8 as avg30, \
       g.avg_foil::float8 as avg_foil, g.low_foil::float8 as low_foil, g.trend_foil::float8 as trend_foil, \
       g.avg1_foil::float8 as avg1_foil, g.avg7_foil::float8 as avg7_foil, g.avg30_foil::float8 as avg30_foil \
     from unnest($2::bigint[]) p(id) \
     cross join lateral (\
       select * from public.cardmarket_price_guide g \
       where g.game = $1 and g.id_product = p.id order by g.day desc limit 1\
     ) g";

/// The guide bases, `(name, regular column, foil column)`.
pub const CM_BASES: [(&str, &str, &str); 5] = [
    ("trend", "trend", "trend_foil"),
    ("low", "low", "low_foil"),
    ("avg1", "avg1", "avg1_foil"),
    ("avg7", "avg7", "avg7_foil"),
    ("avg30", "avg30", "avg30_foil"),
];

/// One product's newest guide row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GuideRow {
    pub day: String,
    pub trend: Option<f64>,
    pub trend_foil: Option<f64>,
    pub low: Option<f64>,
    pub low_foil: Option<f64>,
    pub avg1: Option<f64>,
    pub avg1_foil: Option<f64>,
    pub avg7: Option<f64>,
    pub avg7_foil: Option<f64>,
    pub avg30: Option<f64>,
    pub avg30_foil: Option<f64>,
}

impl GuideRow {
    /// `(regular, foil)` of one basis.
    pub fn basis(&self, name: &str) -> (Option<f64>, Option<f64>) {
        match name {
            "trend" => (self.trend, self.trend_foil),
            "low" => (self.low, self.low_foil),
            "avg1" => (self.avg1, self.avg1_foil),
            "avg7" => (self.avg7, self.avg7_foil),
            "avg30" => (self.avg30, self.avg30_foil),
            _ => (None, None),
        }
    }
}

pub fn guide_row(value: &Value) -> Option<GuideRow> {
    Some(GuideRow {
        day: text(value.get("day")),
        trend: float(value.get("trend")),
        trend_foil: float(value.get("trend_foil")),
        low: float(value.get("low")),
        low_foil: float(value.get("low_foil")),
        avg1: float(value.get("avg1")),
        avg1_foil: float(value.get("avg1_foil")),
        avg7: float(value.get("avg7")),
        avg7_foil: float(value.get("avg7_foil")),
        avg30: float(value.get("avg30")),
        avg30_foil: float(value.get("avg30_foil")),
    })
}

/// The Cardmarket feed of one page.
#[derive(Debug, Default)]
pub struct CardmarketFeed {
    /// The run's day (`asOf`).
    pub as_of: String,
    pub products_by_blueprint: HashMap<i64, Vec<i64>>,
    pub guide_by_product: HashMap<i64, GuideRow>,
}

/// Cardmarket's state for a page: a feed, or `Unavailable` (query error,
/// missing table, or a run older than 4 days).
pub enum CardmarketOutcome {
    Feed(CardmarketFeed),
    Unavailable,
}

/// The game's last fresh guide run day, or `None` (stale, missing or error).
pub async fn fetch_cm_run(db: &DbPools, game: &str) -> Option<String> {
    fetch_cm_run_inner(db, game, false).await
}

pub async fn fetch_cm_run_cached(db: &DbPools, game: &str) -> Option<String> {
    fetch_cm_run_inner(db, game, true).await
}

async fn fetch_cm_run_inner(db: &DbPools, game: &str, use_cache: bool) -> Option<String> {
    if use_cache {
        if let Ok(guard) = cm_run_cache().read() {
            if let Some((at, val)) = guard.get(game) {
                if at.elapsed() < RUN_CACHE_TTL {
                    return val.clone();
                }
            }
        }
    }
    let out = match db.query("pokemon", CM_RUN_SQL, &[json!(game)]).await {
        Ok(rows) => match rows
            .first()
            .and_then(|row| row.get("day"))
            .and_then(Value::as_str)
        {
            Some(day) if !day.is_empty() => Some(day.to_string()),
            _ => {
                tracing::warn!(
                    game,
                    "cardmarket price guide run is stale or missing; source unavailable"
                );
                None
            }
        },
        Err(error) => {
            if error.is_table_missing() {
                tracing::warn!(
                    "cardmarket_price_guide_runs is not migrated; cardmarket source unavailable"
                );
            } else {
                tracing::warn!(game, error = %error, "cardmarket run query failed; source unavailable");
            }
            None
        }
    };
    if use_cache {
        if let Ok(mut guard) = cm_run_cache().write() {
            guard.insert(game.to_string(), (Instant::now(), out.clone()));
        }
    }
    out
}

/// Blueprint → Cardmarket products of the page, in the game's own pool.
pub async fn fetch_cm_products(
    db: &DbPools,
    game: &str,
    table: &str,
    ct_ids: &[i64],
) -> Option<HashMap<i64, Vec<i64>>> {
    fetch_cm_products_inner(db, game, table, ct_ids, false).await
}

pub async fn fetch_cm_products_cached(
    db: &DbPools,
    game: &str,
    table: &str,
    ct_ids: &[i64],
) -> Option<HashMap<i64, Vec<i64>>> {
    fetch_cm_products_inner(db, game, table, ct_ids, true).await
}

async fn fetch_cm_products_inner(
    db: &DbPools,
    game: &str,
    table: &str,
    ct_ids: &[i64],
    use_cache: bool,
) -> Option<HashMap<i64, Vec<i64>>> {
    if ct_ids.is_empty() {
        return Some(HashMap::new());
    }
    let mut map: HashMap<i64, Vec<i64>> = HashMap::with_capacity(ct_ids.len());
    let mut missing: Vec<i64> = Vec::new();
    if use_cache {
        if let Ok(guard) = cm_products_cache().read() {
            for &ct in ct_ids {
                if let Some((at, pids)) = guard.get(&(game.to_string(), ct)) {
                    if at.elapsed() < CM_PRODUCTS_CACHE_TTL {
                        if !pids.is_empty() {
                            map.insert(ct, pids.clone());
                        }
                        continue;
                    }
                }
                missing.push(ct);
            }
        } else {
            missing.extend_from_slice(ct_ids);
        }
    } else {
        missing.extend_from_slice(ct_ids);
    }
    if missing.is_empty() {
        return Some(map);
    }
    match db
        .query(game, &cm_products_sql(table), &[json!(&missing)])
        .await
    {
        Ok(rows) => {
            let mut fetched: HashMap<i64, Vec<i64>> = HashMap::new();
            for row in &rows {
                if let (Some(blueprint), Some(product)) = (int(row.get("blueprint_id")), int(row.get("id_product"))) {
                    let entry = fetched.entry(blueprint).or_default();
                    if !entry.contains(&product) {
                        entry.push(product);
                    }
                }
            }
            let now = Instant::now();
            if use_cache {
                if let Ok(mut guard) = cm_products_cache().write() {
                    if guard.len() > MAX_CACHED_PRODUCTS {
                        guard.clear();
                    }
                    for &ct in &missing {
                        let pids = fetched.get(&ct).cloned().unwrap_or_default();
                        if !pids.is_empty() {
                            map.insert(ct, pids.clone());
                        }
                        guard.insert((game.to_string(), ct), (now, pids));
                    }
                } else {
                    for (bp, pids) in fetched {
                        map.insert(bp, pids);
                    }
                }
            } else {
                for (bp, pids) in fetched {
                    map.insert(bp, pids);
                }
            }
            Some(map)
        }
        Err(error) => {
            if error.is_table_missing() {
                tracing::warn!(game, "the catalog table is missing; cardmarket products unavailable");
            } else {
                tracing::warn!(game, error = %error, "cardmarket products query failed; source unavailable");
            }
            None
        }
    }
}

/// The newest guide row per product, in the `"pokemon"` pool.
pub async fn fetch_cm_guide(db: &DbPools, game: &str, product_ids: &[i64]) -> Option<HashMap<i64, GuideRow>> {
    if product_ids.is_empty() {
        return Some(HashMap::new());
    }
    match db.query("pokemon", CM_GUIDE_SQL, &[json!(game), json!(product_ids)]).await {
        Ok(rows) => Some(
            rows.iter()
                .filter_map(|row| Some((int(row.get("id_product"))?, guide_row(row)?)))
                .collect(),
        ),
        Err(error) => {
            if error.is_table_missing() {
                tracing::warn!("cardmarket_price_guide is not migrated; cardmarket source unavailable");
            } else {
                tracing::warn!(game, error = %error, "cardmarket guide query failed; source unavailable");
            }
            None
        }
    }
}

/// TCGNotify's last fresh run day, or `None`. Independent of the official
/// guide's run: either feed being stale leaves the other in place.
pub const TCGNOTIFY_RUN_SQL: &str =
    "select max(day)::text as day from public.tcgnotify_price_guide_runs where game = $1 and day >= current_date - 4";

/// The newest ask per product (change-only history), in the `"pokemon"` pool.
pub const TCGNOTIFY_LOW_SQL: &str = "select g.id_product, g.min_price::float8 as min_price \
     from unnest($2::bigint[]) p(id) \
     cross join lateral ( \
       select * from public.tcgnotify_price_guide g \
       where g.game = $1 and g.id_product = p.id order by g.day desc limit 1 \
     ) g";

/// TCGNotify's cheapest ask wins the `low` basis; the official guide keeps
/// every other basis and all foil values, which TCGNotify does not publish.
/// A missing table, a stale run or a query error leaves the guide untouched.
/// `asOf` stays the guide's run day — this overrides a basis, not the feed.
pub async fn overlay_tcgnotify_low(
    db: &DbPools,
    game: &str,
    product_ids: &[i64],
    guide: &mut HashMap<i64, GuideRow>,
) {
    overlay_tcgnotify_low_inner(db, game, product_ids, guide, false).await;
}

pub async fn overlay_tcgnotify_low_cached(
    db: &DbPools,
    game: &str,
    product_ids: &[i64],
    guide: &mut HashMap<i64, GuideRow>,
) {
    overlay_tcgnotify_low_inner(db, game, product_ids, guide, true).await;
}

async fn overlay_tcgnotify_low_inner(
    db: &DbPools,
    game: &str,
    product_ids: &[i64],
    guide: &mut HashMap<i64, GuideRow>,
    use_cache: bool,
) {
    if product_ids.is_empty() {
        return;
    }
    let cached_run = if use_cache {
        tcgnotify_run_cache().read().ok().and_then(|g| {
            g.get(game)
                .filter(|(at, _)| at.elapsed() < RUN_CACHE_TTL)
                .map(|(_, v)| v.clone())
        })
    } else {
        None
    };
    let day = match cached_run {
        Some(Some(d)) => d,
        Some(None) => return,
        None => match db.query("pokemon", TCGNOTIFY_RUN_SQL, &[json!(game)]).await {
            Ok(rows) => {
                let found = rows
                    .first()
                    .and_then(|row| row.get("day"))
                    .and_then(Value::as_str)
                    .filter(|d| !d.is_empty())
                    .map(str::to_string);
                if use_cache {
                    if let Ok(mut g) = tcgnotify_run_cache().write() {
                        g.insert(game.to_string(), (Instant::now(), found.clone()));
                    }
                }
                match found {
                    Some(d) => d,
                    None => return,
                }
            }
            Err(error) => {
                if error.is_table_missing() {
                    if use_cache {
                        if let Ok(mut g) = tcgnotify_run_cache().write() {
                            g.insert(game.to_string(), (Instant::now(), None));
                        }
                    }
                } else {
                    tracing::warn!(game, error = %error, "tcgnotify run query failed; keeping the official guide");
                }
                return;
            }
        },
    };
    let rows = match db.query("pokemon", TCGNOTIFY_LOW_SQL, &[json!(game), json!(product_ids)]).await {
        Ok(rows) => rows,
        Err(error) => {
            if !error.is_table_missing() {
                tracing::warn!(game, error = %error, "tcgnotify ask query failed; keeping the official guide");
            }
            return;
        }
    };
    for row in &rows {
        let (Some(product), Some(price)) = (int(row.get("id_product")), float(row.get("min_price"))) else {
            continue;
        };
        if price <= 0.0 {
            continue;
        }
        let entry = guide.entry(product).or_default();
        entry.low = Some(price);
        if entry.day.is_empty() {
            entry.day = day.clone();
        }
    }
}

/// The `sources.cardmarket` value of one item, or `None` (status `empty`).
/// Per basis: `regular` = min positive value over the card's products, `foil`
/// = min positive foil value; key `"F"` is the foil value for a foil item,
/// else the regular one; key `""` = min of what exists. `grossPkn = eur × 200`.
pub fn cardmarket_source(feed: &CardmarketFeed, blueprint_id: Option<i64>, item: &PriceItem, game: &str) -> Option<Value> {
    let products = feed.products_by_blueprint.get(&blueprint_id?)?;
    let rows: Vec<&GuideRow> = products.iter().filter_map(|p| feed.guide_by_product.get(p)).collect();
    if rows.is_empty() {
        return None;
    }
    let foil_item = item_finish(item, game);
    let mut out = Map::new();
    out.insert("asOf".into(), json!(feed.as_of));
    for (name, _, _) in CM_BASES {
        let regular = rows
            .iter()
            .filter_map(|row| row.basis(name).0)
            .filter(|v| *v > 0.0)
            .fold(f64::INFINITY, f64::min);
        let foil = rows
            .iter()
            .filter_map(|row| row.basis(name).1)
            .filter(|v| *v > 0.0)
            .fold(f64::INFINITY, f64::min);
        let mut map = Map::new();
        if !item.one_of_a_kind() {
            let finish_value = if foil_item { foil } else { regular };
            if finish_value.is_finite() {
                let eur = finish_value;
                let gross = round2(eur * 200.0);
                map.insert("F".into(), json!({ "eur": eur, "grossPkn": gross, "pkn": gross }));
            }
        }
        let any = [regular, foil].into_iter().filter(|v| v.is_finite()).fold(f64::INFINITY, f64::min);
        if any.is_finite() {
            let eur = any;
            let gross = round2(eur * 200.0);
            map.insert(String::new(), json!({ "eur": eur, "grossPkn": gross, "pkn": gross }));
        }
        if !map.is_empty() {
            out.insert(name.into(), Value::Object(map));
        }
    }
    if out.len() <= 1 {
        return None; // only asOf: no basis had a value
    }
    Some(Value::Object(out))
}

// ------------------------------------------------- Cardmarket scanned offers

/// One facet minimum, read off Cardmarket's listing page by the price engine's
/// weekly walk (`cm_prices.current_minimums`) or by a CTCMDeals scan someone
/// loaded by hand (`cardmarket_offer_minimums`, migration 141). A listing page
/// is filtered by worst acceptable condition, language, finish, first edition
/// and seller type, so a facet answers exactly one question — "what is the
/// cheapest offer from this kind of seller that is at least this good" — and is
/// not an answer to any other.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CmFloor {
    /// `pro` (professional or powerseller) or `private`.
    pub seller_type: String,
    /// Cardmarket's `minCondition` facet: `NM`, `SP`, `MP`, `PL`, `Poor` or
    /// `*` (unfiltered, so a mix of grades).
    pub condition: String,
    /// Pokoin's language key, or `*`.
    pub language: String,
    /// `Y`, `N` or `*`: Pokémon reverse holo, the other games' foil.
    pub finish: String,
    pub first_edition: String,
    /// EUR cents at 2 PKN per cent.
    pub min_pkn: f64,
    pub offers: i64,
    /// False when the scan stopped on a full page, so offers it never reached
    /// could be cheaper.
    pub counts_complete: Option<bool>,
    /// The day the source saw it.
    pub day: String,
}

/// A page's floors and the crosswalk they join through. They live apart from
/// the guide feed because they age per facet, not per daily run: a scan done
/// on Tuesday is not made wrong by a guide download that failed on Wednesday.
#[derive(Debug, Default)]
pub struct CmFloorGroups {
    pub products_by_blueprint: HashMap<i64, Vec<i64>>,
    pub minimums_by_product: HashMap<i64, Vec<CmFloor>>,
}

/// How old a hand-loaded scanned facet may be to still be quoted. The
/// `cm-offers` load is run by hand, one harvest at a time, so a facet in this
/// table can be weeks old and still be the newest answer anyone has; 7 days is
/// as long as that is worth quoting. The price engine's own freshness rules are
/// `CM_SNAPSHOT_MAX_AGE_DAYS` and `CM_SNAPSHOT_FACET_MAX_AGE_DAYS`.
pub const CM_FLOOR_MAX_AGE_DAYS: i64 = 7;

/// How old the price engine's published snapshot may be. The engine collects
/// all week and publishes one snapshot on Monday, so during the week the
/// published one *is* the answer; 8 days is that week plus a day of slack for
/// a publish that lands a little late.
pub const CM_SNAPSHOT_MAX_AGE_DAYS: i64 = 8;

/// How old a facet inside the published snapshot may be. A walk starts the day
/// after a publish and finishes before the next one, so a facet is up to 14
/// days old by the time the following week's snapshot is read: 15 keeps that
/// facet alive for its whole week without quoting a price two walks old.
pub const CM_SNAPSHOT_FACET_MAX_AGE_DAYS: i64 = 15;

/// Both seller types: the number the guide's `low` and TCGNotify's ask cannot
/// give, because neither separates who is selling. The price engine's published
/// snapshot, `cm_prices.current_minimums`: what its weekly walk saw, kept while
/// the snapshot is the current one and the facet was seen in a walk less than
/// `CM_SNAPSHOT_FACET_MAX_AGE_DAYS` ago. `observed_epoch` is only the merge
/// stamp, never a quoted number.
pub fn cm_engine_floor_sql() -> String {
    format!(
        "select m.cm_product_id, m.seller_type, m.condition, m.language, m.finish, m.first_edition, \
         m.min_cents::float8 * 2 as min_pkn, coalesce(m.offers, 0)::int as offers, \
         m.counts_complete, m.observed_at::date::text as day, \
         extract(epoch from m.observed_at)::bigint as observed_epoch \
       from cm_prices.current_minimums m \
       where m.cm_product_id = any($1::bigint[]) \
         and m.published_at::date >= current_date - {CM_SNAPSHOT_MAX_AGE_DAYS} \
         and m.observed_at::date >= current_date - {CM_SNAPSHOT_FACET_MAX_AGE_DAYS}"
    )
}

/// The same facets from the hand-loaded table, filled by the manual `cm-offers`
/// harvest load: rows a scan wrote and nothing has refreshed since.
pub fn cm_floor_sql() -> String {
    format!(
        "select m.cm_product_id, m.seller_type, m.condition, m.language, m.finish, m.first_edition, \
         m.min_cents::float8 * 2 as min_pkn, coalesce(m.offers, 0)::int as offers, \
         m.counts_complete, m.observed_at::date::text as day, \
         extract(epoch from m.observed_at)::bigint as observed_epoch \
       from public.cardmarket_offer_minimums m \
       where m.cm_product_id = any($1::bigint[]) \
         and m.observed_at >= (current_date - {CM_FLOOR_MAX_AGE_DAYS})::timestamptz"
    )
}

/// One quoted floor and the instant its facet was observed — the stamp the two
/// sources are merged on, which `CmFloor` deliberately does not carry.
#[derive(Clone, Debug, PartialEq)]
struct QuotedFloor {
    product: i64,
    observed: i64,
    floor: CmFloor,
}

fn quoted_floors(rows: &[Value]) -> Vec<QuotedFloor> {
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(product) = int(row.get("cm_product_id")) else { continue };
        out.push(QuotedFloor {
            product,
            observed: int(row.get("observed_epoch")).unwrap_or_default(),
            floor: CmFloor {
                seller_type: text(row.get("seller_type")),
                condition: text(row.get("condition")),
                language: text(row.get("language")),
                finish: text(row.get("finish")),
                first_edition: text(row.get("first_edition")),
                min_pkn: float(row.get("min_pkn")).unwrap_or_default(),
                offers: int(row.get("offers")).unwrap_or_default(),
                counts_complete: row.get("counts_complete").and_then(Value::as_bool),
                day: text(row.get("day")),
            },
        });
    }
    out
}

/// A facet: product, seller type and the four listing filters.
type FloorKey = (i64, String, String, String, String, String);

fn floor_key(row: &QuotedFloor) -> FloorKey {
    (
        row.product,
        row.floor.seller_type.clone(),
        row.floor.condition.clone(),
        row.floor.language.clone(),
        row.floor.finish.clone(),
        row.floor.first_edition.clone(),
    )
}

/// The floors to quote: the engine's published snapshot first, the hand-loaded
/// table behind it. A facet both sources have is quoted from whichever observed
/// it later; at the same instant the engine's row stands, because it is the
/// answer the weekly walk agreed on.
fn merge_quoted_floors(engine: &[QuotedFloor], legacy: &[QuotedFloor]) -> HashMap<i64, Vec<CmFloor>> {
    let mut best: HashMap<FloorKey, (i64, CmFloor)> = HashMap::new();
    for row in engine.iter().chain(legacy) {
        let key = floor_key(row);
        // The engine went in first, so an equal observation keeps its row.
        if let Some((seen, _)) = best.get(&key) {
            if *seen >= row.observed {
                continue;
            }
        }
        best.insert(key, (row.observed, row.floor.clone()));
    }
    let mut out: HashMap<i64, Vec<CmFloor>> = HashMap::new();
    for ((product, _, _, _, _, _), (_, floor)) in best {
        out.entry(product).or_default().push(floor);
    }
    for floors in out.values_mut() {
        floors.sort_by(|a, b| {
            (&a.seller_type, &a.condition, &a.language, &a.finish, &a.first_edition).cmp(&(
                &b.seller_type,
                &b.condition,
                &b.language,
                &b.finish,
                &b.first_edition,
            ))
        });
    }
    out
}

/// What one floor source's query gave back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FloorQuery {
    Rows,
    /// The source is not installed: no schema, no view, no table.
    Missing,
    /// Any other failure.
    Failed,
}

/// A missing `cm_prices` schema arrives as `relation "cm_prices.current_minimums"
/// does not exist` (42P01); `schema … does not exist` (3F000) is the same state
/// reached another way. Both are "this source was never installed", which is
/// what `is_table_missing` already reports.
fn floor_query_outcome(error: &ApiError) -> FloorQuery {
    if error.is_table_missing() {
        FloorQuery::Missing
    } else {
        FloorQuery::Failed
    }
}

/// The value for the page: `None` when a query failed — half a picture is worse
/// than none — or when neither source is installed; the merged floors otherwise.
fn cm_floor_outcome(
    engine: FloorQuery,
    legacy: FloorQuery,
    floors: HashMap<i64, Vec<CmFloor>>,
) -> Option<HashMap<i64, Vec<CmFloor>>> {
    match (engine, legacy) {
        (FloorQuery::Failed, _) | (_, FloorQuery::Failed) => None,
        (FloorQuery::Missing, FloorQuery::Missing) => None,
        _ => Some(floors),
    }
}

/// The newest facet minimum per Cardmarket product, `"pokemon"` pool: the price
/// engine's published snapshot merged with the hand-loaded scan table. The two
/// queries run apart so that a database with only one of them still gives the
/// floors it has.
pub async fn fetch_cm_floors(
    db: &DbPools,
    game: &str,
    product_ids: &[i64],
) -> Option<HashMap<i64, Vec<CmFloor>>> {
    fetch_cm_floors_inner(db, game, product_ids, false).await
}

pub async fn fetch_cm_floors_cached(
    db: &DbPools,
    game: &str,
    product_ids: &[i64],
) -> Option<HashMap<i64, Vec<CmFloor>>> {
    fetch_cm_floors_inner(db, game, product_ids, true).await
}

async fn fetch_cm_floors_inner(
    db: &DbPools,
    game: &str,
    product_ids: &[i64],
    use_cache: bool,
) -> Option<HashMap<i64, Vec<CmFloor>>> {
    if product_ids.is_empty() {
        return Some(HashMap::new());
    }
    let mut out: HashMap<i64, Vec<CmFloor>> = HashMap::with_capacity(product_ids.len());
    let mut missing: Vec<i64> = Vec::new();
    if use_cache {
        if let Ok(guard) = cm_floors_cache().read() {
            for &pid in product_ids {
                if let Some((at, floors)) = guard.get(&pid) {
                    if at.elapsed() < CM_FLOORS_CACHE_TTL {
                        if !floors.is_empty() {
                            out.insert(pid, floors.clone());
                        }
                        continue;
                    }
                }
                missing.push(pid);
            }
        } else {
            missing.extend_from_slice(product_ids);
        }
    } else {
        missing.extend_from_slice(product_ids);
    }
    if missing.is_empty() {
        return Some(out);
    }

    let now_secs = unix_secs_now();
    let engine_missing_recently = use_cache && {
        let ts = cm_engine_missing_at().load(Ordering::Relaxed);
        ts > 0 && now_secs.saturating_sub(ts) < CM_ENGINE_MISSING_RECHECK_SECS
    };
    let engine_fut = async {
        if engine_missing_recently {
            return (FloorQuery::Missing, Vec::new());
        }
        match db
            .query("pokemon", &cm_engine_floor_sql(), &[json!(&missing)])
            .await
        {
            Ok(rows) => {
                cm_engine_missing_at().store(0, Ordering::Relaxed);
                (FloorQuery::Rows, quoted_floors(&rows))
            }
            Err(error) => {
                let outcome = floor_query_outcome(&error);
                if outcome == FloorQuery::Missing {
                    cm_engine_missing_at().store(now_secs, Ordering::Relaxed);
                    tracing::warn!("cm_prices.current_minimums is not published; cardmarket offer floors use the hand-loaded table only");
                } else {
                    tracing::warn!(game, error = %error, "cardmarket price engine floors query failed; offer floors unavailable");
                }
                (outcome, Vec::new())
            }
        }
    };
    let legacy_fut = async {
        match db
            .query("pokemon", &cm_floor_sql(), &[json!(&missing)])
            .await
        {
            Ok(rows) => (FloorQuery::Rows, quoted_floors(&rows)),
            Err(error) => {
                let outcome = floor_query_outcome(&error);
                if outcome == FloorQuery::Missing {
                    tracing::warn!("cardmarket_offer_minimums is not migrated; cardmarket offer floors unavailable");
                } else {
                    tracing::warn!(game, error = %error, "cardmarket offer minimums query failed; offer floors unavailable");
                }
                (outcome, Vec::new())
            }
        }
    };
    let ((engine, engine_floors), (legacy, legacy_floors)) = tokio::join!(engine_fut, legacy_fut);
    let merged = cm_floor_outcome(
        engine,
        legacy,
        merge_quoted_floors(&engine_floors, &legacy_floors),
    )?;
    let now = Instant::now();
    if use_cache {
        if let Ok(mut guard) = cm_floors_cache().write() {
            if guard.len() > MAX_CACHED_PRODUCTS {
                guard.clear();
            }
            for &pid in &missing {
                let floors = merged.get(&pid).cloned().unwrap_or_default();
                if !floors.is_empty() {
                    out.insert(pid, floors.clone());
                }
                guard.insert(pid, (now, floors));
            }
        } else {
            for (pid, floors) in merged {
                out.insert(pid, floors);
            }
        }
    } else {
        for (pid, floors) in merged {
            out.insert(pid, floors);
        }
    }
    Some(out)
}

/// Whether a captured facet answers the question the item asks. An item that
/// does not name a condition or language accepts any facet; one that names it
/// accepts only a facet filtered the same way, since `minCondition` is the
/// *worst* grade acceptable and a `*` facet is a mix of grades.
fn facet_agrees(captured: &str, wanted: Option<&str>) -> bool {
    match wanted {
        None => true,
        Some(want) => captured.eq_ignore_ascii_case(want),
    }
}

/// The same for a yes-or-no facet. A `*` facet mixed both copies, so it
/// answers neither a reverse nor a regular one.
fn flag_agrees(captured: &str, wanted: bool) -> bool {
    captured != "*" && (captured == "Y") == wanted
}

/// One floor as a comp: the price and the facet it was filtered at, so a
/// reader can tell what question the number answers.
fn cm_floor_value(floor: &CmFloor) -> Value {
    json!({
        "eur": round2(floor.min_pkn / 200.0),
        "grossPkn": floor.min_pkn,
        "pkn": floor.min_pkn,
        "offers": floor.offers,
        "countsComplete": floor.counts_complete,
        "condition": floor.condition,
        "language": floor.language,
        "finish": floor.finish,
        "firstEdition": floor.first_edition,
    })
}

/// The cheapest of a set of facets, by PKN.
fn lowest_floor<'a>(rows: impl IntoIterator<Item = &'a CmFloor>) -> Option<&'a CmFloor> {
    rows.into_iter().min_by(|a, b| a.min_pkn.total_cmp(&b.min_pkn))
}

/// Does a captured facet answer `m`'s question about this item? A toggle that
/// is off asks nothing, so a `*` facet answers it; a toggle that is on needs a
/// facet filtered the same way. An item that names no condition or language
/// cannot be contradicted by either.
fn floor_matches(floor: &CmFloor, item: &PriceItem, game: &str, m: Match) -> bool {
    let condition = (!item.condition.is_empty()).then_some(item.condition.as_str());
    let language = (!item.language.is_empty()).then_some(item.language.as_str());
    (!m.condition || facet_agrees(&floor.condition, condition))
        && (!m.language || facet_agrees(&floor.language, language))
        && (!m.finish || flag_agrees(&floor.finish, item_finish(item, game)))
        && (!m.first_edition || flag_agrees(&floor.first_edition, item.first_edition))
}

/// One seller type's map: every `Match` key, each the cheapest fresh facet
/// that answers it. A graded, signed or altered copy is no scanned facet's
/// copy, so like the other sources it gets only `""`.
fn cm_floor_map(floors: &[&CmFloor], item: &PriceItem, game: &str, seller: &str) -> Map<String, Value> {
    let of_seller: Vec<&CmFloor> = floors.iter().copied().filter(|floor| floor.seller_type == seller).collect();
    let mut map = Map::new();
    for m in Match::all() {
        if m != Match::ANY && item.one_of_a_kind() {
            continue;
        }
        let answering = of_seller
            .iter()
            .copied()
            .filter(|floor| m == Match::ANY || floor_matches(floor, item, game, m));
        let Some(best) = lowest_floor(answering) else { continue };
        map.insert(m.key(), cm_floor_value(best));
    }
    map
}

/// The `sources.cardmarketoffers` value of one item, or `None` (status
/// `empty`): nothing fresh was scanned for this card's products. `pro` and
/// `private` are the two seller types Cardmarket separates, each holding every
/// `Match` key: `""` is the cheapest facet scanned at all, `"CLFE"` the
/// cheapest facet agreeing with the item on all four attributes. Every value
/// carries the facet it came from, so a mixed `*` scan is never mistaken for
/// an exact one.
pub fn cm_offers_source(groups: &CmFloorGroups, blueprint_id: Option<i64>, item: &PriceItem, game: &str) -> Option<Value> {
    let products = groups.products_by_blueprint.get(&blueprint_id?)?;
    let floors: Vec<&CmFloor> = products
        .iter()
        .filter_map(|product| groups.minimums_by_product.get(product))
        .flatten()
        .filter(|floor| floor.min_pkn > 0.0)
        .collect();
    if floors.is_empty() {
        return None;
    }
    let mut out = Map::new();
    out.insert(
        "asOf".into(),
        json!(floors.iter().map(|floor| floor.day.as_str()).max().unwrap_or("")),
    );
    for seller in ["pro", "private"] {
        let map = cm_floor_map(&floors, item, game, seller);
        if !map.is_empty() {
            out.insert(seller.into(), Value::Object(map));
        }
    }
    if out.len() <= 1 {
        return None; // only asOf: no facet had a price
    }
    Some(Value::Object(out))
}

// ----------------------------------------------------------------- TCGplayer

/// The newest EUR→USD reference rate, fresh only within 10 days. Runs in the
/// `"pokemon"` pool.
pub const FX_SQL: &str = "select day::text as day, rate::float8 as rate from public.fx_rates_daily \
     where base = 'EUR' and quote = 'USD' and day >= current_date - 10 order by day desc limit 1";

/// The newest EUR→`$1` reference rate for the pricer's display currency
/// (`pricerSettings.currency`), fresh only within 10 days. `"pokemon"` pool.
pub const CURRENCY_RATE_SQL: &str = "select day::text as day, rate::float8 as rate from public.fx_rates_daily \
     where base = 'EUR' and quote = $1 and day >= current_date - 10 order by day desc limit 1";

/// The TCGplayer feed of one page.
#[derive(Debug)]
pub struct TcgFeed {
    pub rows_by_card: HashMap<i64, Vec<TcgRow>>,
    pub rate: f64,
    pub rate_day: String,
    /// The newest snapshot day of the page's rows.
    pub as_of: String,
}

/// TCGplayer's state for a page.
pub enum TcgOutcome {
    Feed(TcgFeed),
    Unavailable,
    Unconfigured,
}

/// The page's TCGplayer rows plus the FX rate: the FX query and the TCGCSV
/// query are independent, so they run together.
pub async fn fetch_tcg(db: &DbPools, game: &str, card_ids: &[i64]) -> TcgOutcome {
    if tcgcsv::pool().is_none() {
        return TcgOutcome::Unconfigured;
    }
    let fx = db.query("pokemon", FX_SQL, &[]).await;
    let (rate_day, rate) = match fx {
        Ok(rows) => match rows.first().and_then(|row| {
            Some((
                text(row.get("day")),
                float(row.get("rate")).filter(|r| *r > 0.0)?,
            ))
        }) {
            Some((day, rate)) if !day.is_empty() => (day, rate),
            _ => {
                tracing::warn!("no fresh EUR→USD fx rate; tcgplayer source unavailable");
                return TcgOutcome::Unavailable;
            }
        },
        Err(error) => {
            if error.is_table_missing() {
                tracing::warn!("fx_rates_daily is not migrated; tcgplayer source unavailable");
            } else {
                tracing::warn!(error = %error, "fx rate query failed; tcgplayer source unavailable");
            }
            return TcgOutcome::Unavailable;
        }
    };
    if card_ids.is_empty() {
        return TcgOutcome::Feed(TcgFeed {
            rows_by_card: HashMap::new(),
            rate,
            rate_day,
            as_of: String::new(),
        });
    }
    match tcgcsv::fetch(game, card_ids).await {
        Ok(rows) => {
            let mut rows_by_card: HashMap<i64, Vec<TcgRow>> = HashMap::new();
            let mut as_of = String::new();
            for row in rows {
                if row.as_of > as_of {
                    as_of = row.as_of.clone();
                }
                rows_by_card.entry(row.card_id).or_default().push(row);
            }
            TcgOutcome::Feed(TcgFeed { rows_by_card, rate, rate_day, as_of })
        }
        Err(error) => {
            tracing::warn!(game, error = %error, "tcgcsv query failed; tcgplayer source unavailable");
            TcgOutcome::Unavailable
        }
    }
}

/// Does a TCGplayer row share the attributes `m` asks for with the item?
/// Pokémon matches on `reverse` only (a "Holofoil" is the base printing of a
/// holo card); the other games match on `foil`.
fn tcg_row_matches(row: &TcgRow, item: &PriceItem, game: &str, m: Match) -> bool {
    let subtype = tcgcsv::classify_subtype(&row.subtype);
    if m.finish {
        let row_finish = if game == "pokemon" { subtype.reverse } else { subtype.foil };
        if row_finish != item_finish(item, game) {
            return false;
        }
    }
    if m.first_edition && subtype.first_edition != item.first_edition {
        return false;
    }
    true
}

/// The raw quote of one row, for the comp's existing `"tcgplayer"` array.
pub fn tcg_quote(row: &TcgRow) -> Value {
    json!({
        "productId": row.product_id,
        "categoryId": row.category_id,
        "subtype": row.subtype,
        "marketUsd": row.market,
        "lowUsd": row.low,
        "midUsd": row.mid,
        "asOf": row.as_of,
    })
}

/// The `sources.tcgplayer` bases (`market`, `low`, `mid`) of one item: per
/// basis, per key (`""`, `F`, `E`, `FE`), the min positive USD over the
/// matching rows of all the card's products; `grossPkn = usd / rate × 200`.
pub fn tcg_bases(feed: &TcgFeed, rows: &[TcgRow], item: &PriceItem, game: &str) -> Map<String, Value> {
    let mut out = Map::new();
    for basis in ["market", "low", "mid"] {
        let mut map = Map::new();
        for m in Match::all() {
            if m.condition || m.language {
                continue; // TCGplayer honours F and E only
            }
            if m != Match::ANY && item.one_of_a_kind() {
                continue;
            }
            let usd = rows
                .iter()
                .filter(|row| tcg_row_matches(row, item, game, m))
                .filter_map(|row| row.price(basis))
                .filter(|v| *v > 0.0)
                .fold(f64::INFINITY, f64::min);
            if usd.is_finite() {
                let gross = round2(usd / feed.rate * 200.0);
                map.insert(m.key(), json!({ "usd": usd, "grossPkn": gross, "pkn": gross }));
            }
        }
        if !map.is_empty() {
            out.insert(basis.into(), Value::Object(map));
        }
    }
    out
}

// ------------------------------------------------------------------ assembly

/// Everything the per-item comp builders need, fetched once per page.
pub struct PageSources<'a> {
    pub game: String,
    /// Public card id → CardTrader blueprint id (via the game's own
    /// `marketplace_search_candidates`).
    pub blueprint_by_card: HashMap<String, i64>,
    pub ct_sold: Option<Vec<CtSoldRow>>,
    pub pokoin_sales: Option<&'a [PokoinSale]>,
    pub cardmarket: CardmarketOutcome,
    /// What Cardmarket sellers asked, per facet and seller type, as the
    /// CTCMDeals scans saw it. `None` when that query could not answer.
    pub cm_floors: Option<CmFloorGroups>,
    pub tcg: TcgOutcome,
}

impl<'a> PageSources<'a> {
    /// A page with no feeds at all (every status `unavailable`/`unconfigured`).
    pub fn empty(game: &str) -> Self {
        PageSources {
            game: game.to_string(),
            blueprint_by_card: HashMap::new(),
            ct_sold: None,
            pokoin_sales: None,
            cardmarket: CardmarketOutcome::Unavailable,
            cm_floors: None,
            tcg: TcgOutcome::Unconfigured,
        }
    }
}

/// Attach `sources` and `sourceStatus` to one comp (and the existing
/// `"tcgplayer"` array / `"tcgplayerStatus"`). Never fails; a feed that
/// cannot answer is omitted with its status.
pub fn attach(comp: &mut Value, item: &PriceItem, channel: Channel, src: &PageSources) {
    let game = src.game.as_str();
    let blueprint_id = src.blueprint_by_card.get(&item.card_id).copied();
    let mut sources = Map::new();
    let mut status = Map::new();

    // CardTrader sold.
    let ct_status = match &src.ct_sold {
        None => "unavailable",
        Some(rows) => {
            let map = match blueprint_id {
                Some(id) => ct_sold_map(rows, id, item, game, channel),
                None => Map::new(),
            };
            if map.is_empty() {
                "empty"
            } else {
                sources.insert("cardtrader".into(), json!({ "sold": Value::Object(map) }));
                "available"
            }
        }
    };
    status.insert("cardtraderSold".into(), json!(ct_status));

    // Pokoin's own sold.
    let pokoin_status = match src.pokoin_sales {
        None => "unavailable",
        Some(sales) => {
            let map = pokoin_sold_map(sales, item);
            if map.is_empty() {
                "empty"
            } else {
                sources.insert("pokoin".into(), json!({ "sold": Value::Object(map) }));
                "available"
            }
        }
    };
    status.insert("pokoinSold".into(), json!(pokoin_status));

    // Cardmarket price guide.
    let cm_status = match &src.cardmarket {
        CardmarketOutcome::Unavailable => "unavailable",
        CardmarketOutcome::Feed(feed) => match cardmarket_source(feed, blueprint_id, item, game) {
            Some(value) => {
                sources.insert("cardmarket".into(), value);
                "available"
            }
            None => "empty",
        },
    };
    status.insert("cardmarket".into(), json!(cm_status));

    // Cardmarket's scanned offers: what the last walk of the listing page saw
    // professional and private sellers ask. Independent of the guide, which
    // cannot say who is selling.
    let floor_status = match &src.cm_floors {
        None => "unavailable",
        Some(groups) => match cm_offers_source(groups, blueprint_id, item, game) {
            Some(value) => {
                sources.insert("cardmarketoffers".into(), value);
                "available"
            }
            None => "empty",
        },
    };
    status.insert("cardmarketoffers".into(), json!(floor_status));

    // TCGplayer. The raw quotes array and the status are always set (the
    // array empty when the feed cannot answer).
    let card_id: Option<i64> = item.card_id.parse().ok();
    let (tcg_status, tcg_source, quotes) = match &src.tcg {
        TcgOutcome::Unconfigured => ("unconfigured", None, Vec::new()),
        TcgOutcome::Unavailable => ("unavailable", None, Vec::new()),
        TcgOutcome::Feed(feed) => {
            let rows = card_id.and_then(|id| feed.rows_by_card.get(&id)).map(Vec::as_slice).unwrap_or(&[]);
            let quotes: Vec<Value> = rows.iter().map(tcg_quote).collect();
            let bases = tcg_bases(feed, rows, item, game);
            if bases.is_empty() {
                ("empty", None, quotes)
            } else {
                let mut value = Map::new();
                value.insert("asOf".into(), json!(feed.as_of));
                value.insert("rateDay".into(), json!(feed.rate_day));
                value.insert("usdPerEur".into(), json!(feed.rate));
                for (basis, map) in bases {
                    value.insert(basis, map);
                }
                ("available", Some(Value::Object(value)), quotes)
            }
        }
    };
    comp["tcgplayer"] = json!(quotes);
    comp["tcgplayerStatus"] = json!(tcg_status);
    if let Some(value) = tcg_source {
        sources.insert("tcgplayer".into(), value);
    }
    status.insert("tcgplayer".into(), json!(tcg_status));

    // Always present on a new answer (even empty), so it is never read as an
    // answer from before the block (`pricing::strategy_comp`).
    comp["sources"] = Value::Object(sources);
    comp["sourceStatus"] = Value::Object(status);
}
