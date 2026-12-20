//! `/api/marketplace-price-check` — PowerTools-style pricer. Native port of
//! `marketplace-price-check.js` (pokoin + CardTrader asks + 30-day sold median
//! + bounded listed history). TCGplayer quotes come from the separate TCGCSV
//! store and are reported as `unconfigured` here. Pokémon prices CardTrader
//! from the professional-seller floor below; the other games from the
//! CardRails price file (`crate::price_book`), as the extension does.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

const SELLER_MIN_CACHE_TTL: Duration = Duration::from_secs(60);
const MAX_SELLER_MIN_CACHE_ENTRIES: usize = 50_000;

type SellerMinCacheMap = HashMap<(String, i64), (Instant, Option<f64>)>;

fn seller_min_cache() -> &'static RwLock<SellerMinCacheMap> {
    static CACHE: OnceLock<RwLock<SellerMinCacheMap>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

use futures_util::stream::{self, StreamExt};

use serde_json::{json, Map, Value};

use crate::db::DbPools;
use crate::error::{clean_text, ApiError, ApiResult};
use crate::pokoin_sold::PokoinSale;
use crate::price_sources::{self, PageSources};

pub const MAX_ITEMS: usize = 100;

pub const CT_CONDITION_SETS: [(&str, &[&str]); 5] = [
    ("NM", &["nm", "mint", "near mint", "near mint foil"]),
    ("SP", &["sp", "slightly played", "lightly played", "lp", "excellent", "ex"]),
    ("MP", &["mp", "moderately played", "played good", "good", "gd"]),
    ("PL", &["pl", "played", "poor played"]),
    ("Poor", &["poor", "po", "damaged", "dmg"]),
];

pub const CT_LANGUAGE_NAMES: [(&str, &[&str]); 13] = [
    ("EN", &["english"]),
    ("IT", &["italian"]),
    ("DE", &["german"]),
    ("FR", &["french"]),
    ("ES", &["spanish"]),
    ("JP", &["japanese"]),
    ("KO", &["korean"]),
    ("PT", &["portuguese"]),
    ("NL", &["dutch"]),
    ("PL", &["polish"]),
    ("RU", &["russian"]),
    ("ZH", &["chinese"]),
    ("ZHT", &["chinese traditional", "traditional chinese"]),
];

const CONDITION_KEY_SQL: &str = "
  case
    when lower(btrim(coalesce(condition, ''))) in ('nm', 'mint', 'near mint', 'near mint foil') then 'NM'
    when lower(btrim(coalesce(condition, ''))) in ('sp', 'slightly played', 'lightly played', 'lp', 'excellent', 'ex') then 'SP'
    when lower(btrim(coalesce(condition, ''))) in ('mp', 'moderately played', 'played good', 'good', 'gd') then 'MP'
    when lower(btrim(coalesce(condition, ''))) in ('pl', 'played', 'poor played') then 'PL'
    when lower(btrim(coalesce(condition, ''))) in ('poor', 'po', 'damaged', 'dmg') then 'Poor'
    else nullif(btrim(condition), '')
  end";

const LANGUAGE_KEY_SQL: &str = "
  case
    when lower(btrim(coalesce(language, ''))) in ('en', 'english') then 'EN'
    when lower(btrim(coalesce(language, ''))) in ('it', 'italian') then 'IT'
    when lower(btrim(coalesce(language, ''))) in ('de', 'german') then 'DE'
    when lower(btrim(coalesce(language, ''))) in ('fr', 'french') then 'FR'
    when lower(btrim(coalesce(language, ''))) in ('es', 'spanish') then 'ES'
    when lower(btrim(coalesce(language, ''))) in ('jp', 'ja', 'japanese') then 'JP'
    when lower(btrim(coalesce(language, ''))) in ('ko', 'kr', 'korean') then 'KO'
    when lower(btrim(coalesce(language, ''))) in ('pt', 'portuguese') then 'PT'
    when lower(btrim(coalesce(language, ''))) in ('nl', 'dutch') then 'NL'
    when lower(btrim(coalesce(language, ''))) in ('pl', 'polish') then 'PL'
    when lower(btrim(coalesce(language, ''))) in ('ru', 'russian') then 'RU'
    when lower(btrim(coalesce(language, ''))) in ('zh', 'zh-cn', 'zh_hans', 'zh-hans', 'chinese') then 'ZH'
    when lower(btrim(coalesce(language, ''))) in ('zh-tw', 'zht', 'zh_hant', 'zh-hant') then 'ZHT'
    else nullif(upper(btrim(language)), '')
  end";

/// `LISTED_BULK_SQL`.
fn listed_bulk_sql() -> String {
    format!(
        "select blueprint_id, observed_day as dump_day,
            (refreshed_at at time zone 'utc')::date as day,
            min_price_pkn::float8 as lowest_ask_pkn, listing_count, listed_quantity, seller_count, refreshed_at
          from public.cardtrader_blueprint_daily_analytics
          where blueprint_id = any($1::bigint[])
            and observed_day between $2::text::date - 1 and $3::text::date
            and (refreshed_at at time zone 'utc')::date between $2::text::date and $3::text::date
            and min_price_pkn > 0 and listing_count > 0
          order by refreshed_at, observed_day"
    )
}

#[derive(Clone, Debug, PartialEq)]
pub struct PriceItem {
    pub card_id: String,
    pub condition: String,
    pub language: String,
    pub reverse: bool,
    pub first_edition: bool,
    /// Foil finish of the games other than Pokémon (Pokémon's is `reverse`).
    pub foil: bool,
    pub graded: bool,
    pub signed: bool,
    pub altered: bool,
    /// Optional per-item game override (`cardId:COND:LANG:FLAGS:GAME`).
    pub game: Option<String>,
}

impl PriceItem {
    /// A graded, signed or altered copy has no CardTrader comp: those offers
    /// are left out of both floors, and a raw copy's price is not its price.
    pub fn one_of_a_kind(&self) -> bool {
        self.graded || self.signed || self.altered
    }
}

/// A listing's condition as the pricer's CardTrader condition key. Pokoin
/// stores NM, LP, SP, MP, HP, PL, PO and Poor; CardTrader groups are NM, SP
/// (Slightly Played), MP, PL (Played) and Poor. Before this, LP, HP and PO
/// matched no group and were priced from offers of any condition. The web
/// mirrors it in `pricerCondition` (market/src/inventory-price.js).
pub fn condition_key(raw: &str) -> String {
    match raw.trim().to_uppercase().as_str() {
        "" => String::new(),
        "M" | "MT" | "MINT" | "NM" | "NEAR MINT" => "NM".into(),
        "SP" | "LP" | "EX" | "EXCELLENT" | "SLIGHTLY PLAYED" | "LIGHTLY PLAYED" => "SP".into(),
        "MP" | "GD" | "GOOD" | "MODERATELY PLAYED" => "MP".into(),
        "PL" | "HP" | "PLD" | "PLAYED" | "HEAVILY PLAYED" => "PL".into(),
        "PO" | "POOR" | "DMG" | "DAMAGED" => "Poor".into(),
        other => other.to_string(),
    }
}

/// The key a comp is returned under besides the bare card id:
/// `card:CONDITION:LANGUAGE:FLAGS` (flags `R` reverse, `F` first edition, `H`
/// foil, `G` graded, `S` signed, `A` altered, in that order), so a plain and
/// a reverse copy of one card never share a comp. The web builds the same key
/// (`priceCheckKey` in market/src/inventory-price.js).
pub fn price_check_key(item: &PriceItem) -> String {
    let flags: String = [
        (item.reverse, 'R'),
        (item.first_edition, 'F'),
        (item.foil, 'H'),
        (item.graded, 'G'),
        (item.signed, 'S'),
        (item.altered, 'A'),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, flag)| *flag)
    .collect();
    format!("{}:{}:{}:{}", item.card_id, item.condition, item.language, flags)
}

/// `parseItems` — `"633380:NM:IT,713648,633380:NM:IT:RF"` → items (≤ 100,
/// de-duped). The optional fourth part holds the flags of `price_check_key`.
pub fn parse_items(raw: &str) -> Vec<PriceItem> {
    let mut items = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for chunk in raw.split(',') {
        let piece = chunk.trim();
        if piece.is_empty() {
            continue;
        }
        let mut parts = piece.split(':');
        let raw_id = parts.next().unwrap_or("").trim();
        let condition = condition_key(parts.next().unwrap_or(""));
        let language = parts.next().unwrap_or("").trim().to_uppercase();
        let flags = parts.next().unwrap_or("").trim().to_uppercase();
        let raw_game = parts.next().unwrap_or("").trim();
        let game = if raw_game.is_empty() {
            None
        } else {
            Some(crate::db::normalize_game(raw_game))
        };
        let card_id = raw_id.trim_start_matches('0').to_string();
        let valid = !card_id.is_empty()
            && card_id.len() <= 18
            && card_id.chars().all(|c| c.is_ascii_digit())
            && card_id != "0";
        let upper = piece.to_uppercase();
        if !valid || seen.contains(&upper) {
            continue;
        }
        seen.push(upper);
        items.push(PriceItem {
            card_id,
            condition,
            language,
            reverse: flags.contains('R'),
            first_edition: flags.contains('F'),
            foil: flags.contains('H'),
            graded: flags.contains('G'),
            signed: flags.contains('S'),
            altered: flags.contains('A'),
            game,
        });
        if items.len() >= MAX_ITEMS {
            break;
        }
    }
    items
}

/// Pokoin's CardTrader reference price: the cheapest current offer from a
/// professional (`pro`) CardTrader seller of the same printing, grouped by
/// condition, language, reverse and first edition. Private sellers' one-off
/// asks, offers of sellers on vacation, offers older than the blueprint's
/// latest daily dump snapshot (or older than 3 days), and graded, signed or
/// altered copies (as in the extension's price file) do not count. `$2` lists
/// CardTrader seller ids to leave out (a seller's own offers when pricing that
/// seller).
pub fn pro_floor_sql() -> String {
    pro_floor_select(
        "coalesce(blueprint_id, cardtrader_blueprint_id) = any($1::bigint[])",
        "not (coalesce(offer.seller_account_id, '') = any($2::text[]))",
        true,
    )
}

/// The same floor over every blueprint of the book, no seller left out: the
/// price store's Pokémon refill (`facet_store`), computed on the writer.
pub fn pro_floor_all_sql() -> String {
    pro_floor_select("true", "true", false)
}

/// Inline EUR/PKN ask conversion matching `marketplace_price_pkn_from_cardtrader`
/// (1 PKN = €0.005) without invoking a PL/pgSQL `EXCEPTION`-block subtransaction
/// per row.
const INLINE_CT_PKN_SQL: &str = "case
  when coalesce(price, price_cents::numeric / 100.0) is null or coalesce(price, price_cents::numeric / 100.0) <= 0 then null
  when upper(coalesce(currency, 'EUR')) in ('PKN', 'POKOIN') then coalesce(price, price_cents::numeric / 100.0)
  else coalesce(price, price_cents::numeric / 100.0) * 200.0
end";

fn pro_floor_select(
    blueprint_filter: &str,
    exclude_filter: &str,
    include_all_sellers: bool,
) -> String {
    let seller_predicate = if include_all_sellers {
        "true"
    } else {
        "offer.seller_type = 'pro'"
    };
    let extra_cols = if include_all_sellers {
        ",
           min(offer.pkn) filter (where coalesce(offer.seller_type, '') <> 'pro'
                                    and coalesce(offer.raw_metadata->'user'->>'one_day_ready', '') <> 'true'
                                    and offer.raw_metadata->'user'->>'can_sell_via_hub' = 'true')::float8 as zero_normal_min_pkn,
           count(*) filter (where coalesce(offer.seller_type, '') <> 'pro'
                              and coalesce(offer.raw_metadata->'user'->>'one_day_ready', '') <> 'true'
                              and offer.raw_metadata->'user'->>'can_sell_via_hub' = 'true')::int as zero_normal_offers,
           min(offer.pkn)::float8 as all_min_pkn,
           count(*)::int as all_offers"
    } else {
        ""
    };
    format!(
        "select
           offer.ct_id,
           {CONDITION_KEY_SQL} as condition_key,
           {LANGUAGE_KEY_SQL} as language_key,
           coalesce(offer.properties->>'pokemon_reverse', '') = 'true' as reverse,
           (coalesce(offer.properties->>'first_edition', '') = 'true' or coalesce(offer.properties->>'pokemon_first_edition', '') = 'true') as first_edition,
           min(offer.pkn) filter (where offer.seller_type = 'pro')::float8 as min_pkn,
           count(*) filter (where offer.seller_type = 'pro')::int as offers,
           -- The same floor over the sellers that ship through CardTrader Zero
           -- (`user.can_sell_via_hub` / `user.one_day_ready`, as in `ct_fees`):
           -- Zero pro / 1-Day-Ready and Zero normal (private) stay separate; null and 0 when none.
           min(offer.pkn) filter (where (offer.seller_type = 'pro'
                                         and offer.raw_metadata->'user'->>'can_sell_via_hub' = 'true')
                                     or offer.raw_metadata->'user'->>'one_day_ready' = 'true')::float8 as zero_min_pkn,
           count(*) filter (where (offer.seller_type = 'pro'
                                   and offer.raw_metadata->'user'->>'can_sell_via_hub' = 'true')
                               or offer.raw_metadata->'user'->>'one_day_ready' = 'true')::int as zero_offers{extra_cols}
         from (
           select
             coalesce(blueprint_id, cardtrader_blueprint_id) as ct_id,
             condition,
             language,
             properties,
             raw_metadata,
             ({INLINE_CT_PKN_SQL})::float8 as pkn,
             seller_type,
             seller_account_id,
             last_seen_at,
             max(last_seen_at) over (
               partition by coalesce(blueprint_id, cardtrader_blueprint_id)
             ) as bp_latest_seen
           from public.cardtrader_market_listing_snapshots
           where {blueprint_filter}
             and quantity > 0
             and last_seen_at >= now() - interval '3 days'
         ) as offer
         where offer.last_seen_at >= offer.bp_latest_seen - interval '1 hour'
           and {exclude_filter}
           and {seller_predicate}
           and coalesce(offer.raw_metadata->>'graded', '') <> 'true'
           and coalesce(offer.properties->>'signed', '') <> 'true'
           and coalesce(offer.properties->>'altered', '') <> 'true'
           and not exists (
             select 1 from public.cardtrader_seller_vacation as vacation
             where vacation.provider = 'cardtrader'
               and vacation.seller_account_id = offer.seller_account_id
               and vacation.on_vacation
           )
           and offer.pkn > 0
           and not ((offer.pkn between 1999800 and 2001000) or offer.pkn >= 19999800)
         group by 1, 2, 3, 4, 5"
    )
}

/// Blueprints per pro-floor query. A whole shop at once (~1,000 blueprints,
/// ~300k offers) ran past the Pi replica's 30 s statement timeout.
pub const PRO_FLOOR_CHUNK: usize = 60;

/// Pro-floor groups per CardTrader blueprint id: `{condition, language,
/// reverse, firstEdition, minPkn, offers, zeroMinPkn, zeroOffers}`. The
/// `zero*` pair is the same floor over the offers that ship through CardTrader
/// Zero only: `null` and 0 when the group has none, never the general floor.
/// Bounded concurrency for chunked live snapshot floor queries.
const PRO_FLOOR_CONCURRENCY: usize = 4;

/// One indexed scan over `cardtrader_market_listing_snapshots_seller_idx`
/// returning each blueprint's lowest active ask belonging to any seller in
/// `exclude_ct_sellers`. Used by the PKP3 / facet-store fast-path so only
/// cards where the calling seller is tied for or is the cheapest offer fall
/// back to a live `pro_floors` scan.
async fn seller_min_offers(
    db: &DbPools,
    exclude_ct_sellers: &[String],
    ct_ids: &[i64],
) -> Option<HashMap<i64, f64>> {
    if exclude_ct_sellers.is_empty() || ct_ids.is_empty() {
        return Some(HashMap::new());
    }
    let seller_key = exclude_ct_sellers.join(",");
    let mut map = HashMap::with_capacity(ct_ids.len());
    let mut missing: Vec<i64> = Vec::new();
    if let Ok(guard) = seller_min_cache().read() {
        for &ct_id in ct_ids {
            if let Some((at, val)) = guard.get(&(seller_key.clone(), ct_id)) {
                if at.elapsed() < SELLER_MIN_CACHE_TTL {
                    if let Some(pkn) = *val {
                        map.insert(ct_id, pkn);
                    }
                    continue;
                }
            }
            missing.push(ct_id);
        }
    } else {
        missing.extend_from_slice(ct_ids);
    }
    if missing.is_empty() {
        return Some(map);
    }
    let sql = format!(
        "select coalesce(blueprint_id, cardtrader_blueprint_id) as ct_id,
                min(({INLINE_CT_PKN_SQL})::float8) as min_pkn
         from public.cardtrader_market_listing_snapshots
         where seller_account_id <> ''
           and seller_account_id = any($1::text[])
           and coalesce(blueprint_id, cardtrader_blueprint_id) = any($2::bigint[])
           and last_seen_at >= now() - interval '3 days'
           and quantity > 0
         group by 1"
    );
    let rows = match db
        .query(
            "pokemon",
            &sql,
            &[json!(exclude_ct_sellers), json!(&missing)],
        )
        .await
    {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(error = %error, "seller_min_offers failed; falling back to live pro_floors");
            return None;
        }
    };
    let mut fetched = HashMap::with_capacity(rows.len());
    for row in &rows {
        let ct_id = row.get("ct_id").and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        });
        let min_pkn = number(row.get("min_pkn")).filter(|pkn| *pkn > 0.0);
        if let (Some(ct_id), Some(min_pkn)) = (ct_id, min_pkn) {
            fetched.insert(ct_id, min_pkn);
        }
    }
    let now = Instant::now();
    if let Ok(mut guard) = seller_min_cache().write() {
        if guard.len() > MAX_SELLER_MIN_CACHE_ENTRIES {
            guard.clear();
        }
        for &ct_id in &missing {
            let val = fetched.get(&ct_id).copied();
            if let Some(pkn) = val {
                map.insert(ct_id, pkn);
            }
            guard.insert((seller_key.clone(), ct_id), (now, val));
        }
    } else {
        for (ct_id, pkn) in fetched {
            map.insert(ct_id, pkn);
        }
    }
    Some(map)
}

pub async fn pro_floors(db: &DbPools, ct_ids: &[i64], exclude_ct_sellers: &[String]) -> ApiResult<Map<String, Value>> {
    if ct_ids.is_empty() {
        return Ok(Map::new());
    }
    let sql = pro_floor_sql();
    let exclude = json!(exclude_ct_sellers);
    let chunks: Vec<Vec<i64>> = ct_ids.chunks(PRO_FLOOR_CHUNK).map(|c| c.to_vec()).collect();
    let mut rows = Vec::new();
    let mut results = stream::iter(chunks.into_iter().map(|chunk| {
        let sql_ref = &sql;
        let exclude_ref = &exclude;
        async move {
            db.query("pokemon", sql_ref, &[json!(chunk), exclude_ref.clone()])
                .await
        }
    }))
    .buffer_unordered(PRO_FLOOR_CONCURRENCY);
    while let Some(chunk_rows) = results.next().await {
        rows.extend(chunk_rows?);
    }
    let mut groups: Map<String, Value> = Map::new();
    for row in &rows {
        let ct_id = row.get("ct_id").map(text_of).unwrap_or_default();
        let group = json!({
            "condition": row.get("condition_key").and_then(Value::as_str).unwrap_or(""),
            "language": row.get("language_key").and_then(Value::as_str).unwrap_or(""),
            "reverse": row.get("reverse") == Some(&Value::Bool(true)),
            "firstEdition": row.get("first_edition") == Some(&Value::Bool(true)),
            "minPkn": number(row.get("min_pkn"))
                .filter(|pkn| *pkn > 0.0 && !crate::ct_fees::is_placeholder_pkn(*pkn))
                .map(crate::ct_fees::strip_safeguard_pkn),
            "offers": row.get("offers").and_then(Value::as_i64).unwrap_or(0),
            "zeroMinPkn": number(row.get("zero_min_pkn"))
                .filter(|pkn| *pkn > 0.0 && !crate::ct_fees::is_placeholder_pkn(*pkn))
                .map(crate::ct_fees::strip_safeguard_pkn),
            "zeroOffers": row.get("zero_offers").and_then(Value::as_i64).unwrap_or(0),
            "zeroNormalMinPkn": number(row.get("zero_normal_min_pkn"))
                .filter(|pkn| *pkn > 0.0 && !crate::ct_fees::is_placeholder_pkn(*pkn))
                .map(crate::ct_fees::strip_safeguard_pkn),
            "zeroNormalOffers": row.get("zero_normal_offers").and_then(Value::as_i64).unwrap_or(0),
            "allMinPkn": number(row.get("all_min_pkn"))
                .filter(|pkn| *pkn > 0.0 && !crate::ct_fees::is_placeholder_pkn(*pkn))
                .map(crate::ct_fees::strip_safeguard_pkn),
            "allOffers": row.get("all_offers").and_then(Value::as_i64).unwrap_or(0),
        });
        if let Some(list) = groups.entry(ct_id).or_insert_with(|| json!([])).as_array_mut() {
            list.push(group);
        }
    }
    Ok(groups)
}

/// A CardTrader floor: the price and how many offers it counts.
type Floor = (f64, i64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FloorKind {
    Pro,
    All,
    ZeroAll,
    ZeroPro,
    ZeroNormal,
}

impl FloorKind {
    /// Every CardTrader offer tier (Pro, All, ZeroAll, ZeroPro, ZeroNormal) uses
    /// condition-or-better (NM <= SP <= MP <= PL <= Poor): a worse condition can
    /// never price above a cheaper better-condition offer or return NoComp when a
    /// better-condition offer exists, while a worse offer never leaks upward.
    fn condition_or_better(self) -> bool {
        let _ = self;
        true
    }
}

/// Condition quality rank (lower is better, matching `price_book::condition_index`):
/// NM (0) > SP (1) > MP (2) > PL (3) > Poor (4).
fn condition_rank(raw: &str) -> Option<u8> {
    let lower = raw.trim().to_ascii_lowercase();
    CT_CONDITION_SETS
        .iter()
        .position(|(key, values)| {
            key.eq_ignore_ascii_case(&lower) || values.iter().any(|entry| *entry == lower)
        })
        .map(|idx| idx as u8)
}

/// One group's CardTrader floor: `(pkn, offers)` — the general `minPkn` and
/// `offers` (professional sellers), or with `ZeroAll` / `ZeroPro` / `ZeroNormal`
/// the CardTrader Zero floor of all Zero sellers, professional Zero sellers, or
/// normal (private) Zero sellers respectively. A missing or non-positive price
/// is no floor either.
fn group_floor(group: &Value, kind: FloorKind) -> Option<Floor> {
    if kind == FloorKind::ZeroAll {
        return match (
            group_floor(group, FloorKind::ZeroPro),
            group_floor(group, FloorKind::ZeroNormal),
        ) {
            (Some((pro_pkn, pro_n)), Some((norm_pkn, norm_n))) => {
                Some((pro_pkn.min(norm_pkn), pro_n + norm_n))
            }
            (Some(pro), None) => Some(pro),
            (None, Some(norm)) => Some(norm),
            (None, None) => None,
        };
    }
    let (offers_key, pkn_key, require_offers) = match kind {
        FloorKind::Pro => ("offers", "minPkn", false),
        FloorKind::All => ("allOffers", "allMinPkn", true),
        FloorKind::ZeroPro => ("zeroOffers", "zeroMinPkn", true),
        FloorKind::ZeroNormal => ("zeroNormalOffers", "zeroNormalMinPkn", true),
        FloorKind::ZeroAll => unreachable!(),
    };
    let offers = group.get(offers_key).and_then(Value::as_i64).unwrap_or(0);
    if require_offers && offers <= 0 {
        return None;
    }
    let pkn = number(group.get(pkn_key)).filter(|pkn| *pkn > 0.0)?;
    Some((pkn, offers))
}

fn condition_matches(
    group_condition: &str,
    want_key: &str,
    want_set: Option<&[&str]>,
    or_better: bool,
) -> bool {
    let Some(set) = want_set else {
        return true;
    };
    if or_better {
        if let (Some(want_rank), Some(have_rank)) =
            (condition_rank(want_key), condition_rank(group_condition))
        {
            return have_rank <= want_rank;
        }
    }
    set.contains(&group_condition)
}

/// The floors a price check works to, rounded as the JS port did.
fn round_floor(floor: Floor) -> Floor {
    ((floor.0 * 1_000_000.0).round() / 1_000_000.0, floor.1)
}

fn matched_ct(
    groups: &[Value],
    condition: &str,
    language: &str,
    reverse: bool,
    first_edition: bool,
    kind: FloorKind,
) -> (Option<Floor>, Option<Floor>) {
    if groups.is_empty() {
        return (None, None);
    }
    let want_condition = CT_CONDITION_SETS
        .iter()
        .find(|(key, _)| *key == condition)
        .map(|(_, values)| *values);
    let want_language: Option<Vec<String>> = CT_LANGUAGE_NAMES
        .iter()
        .find(|(key, _)| *key == language)
        .map(|(_, values)| values.iter().map(|v| v.to_string()).collect())
        .or_else(|| {
            if language.is_empty() {
                None
            } else {
                Some(vec![language.to_lowercase()])
            }
        });
    let mut cheapest: Option<(f64, i64)> = None;
    let mut matched: Option<(f64, i64)> = None;
    for group in groups {
        let Some(floor) = group_floor(group, kind) else {
            continue;
        };
        if cheapest.is_none_or(|(best, _)| floor.0 < best) {
            cheapest = Some(floor);
        }
        if want_condition.is_none() && want_language.is_none() {
            continue;
        }
        let group_condition = group
            .get("condition")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let cond_ok = condition_matches(
            &group_condition,
            condition,
            want_condition,
            kind.condition_or_better(),
        );
        let group_language = group
            .get("language")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let lang_ok = want_language
            .as_ref()
            .map(|set| set.iter().any(|entry| *entry == group_language) || group_language == language.to_lowercase())
            .unwrap_or(true);
        let finish_ok = (group.get("reverse") == Some(&Value::Bool(true))) == reverse
            && (group.get("firstEdition") == Some(&Value::Bool(true))) == first_edition;
        if cond_ok && lang_ok && finish_ok && matched.is_none_or(|(best, _)| floor.0 < best) {
            matched = Some(floor);
        }
    }
    (cheapest.map(round_floor), matched.map(round_floor))
}

/// `pickMatchedCt` — cheapest group overall + cheapest group of the same
/// condition, language and finishes (reverse, first edition).
pub fn pick_matched_ct(
    groups: &[Value],
    condition: &str,
    language: &str,
    reverse: bool,
    first_edition: bool,
) -> (Option<f64>, Option<f64>) {
    let (cheapest, matched) = matched_ct(
        groups,
        condition,
        language,
        reverse,
        first_edition,
        FloorKind::Pro,
    );
    (cheapest.map(|(pkn, _)| pkn), matched.map(|(pkn, _)| pkn))
}

/// Which of a listing's attributes a CardTrader offer must share to price it
/// (a pricer strategy's toggles, `pricing::Strategy` `match`): its condition
/// (that condition or better: NM > SP > MP > PL > Poor), its
/// language, its finish (reverse / foil) and its first edition (Pokémon
/// only). All on is the exact copy (`ctMatchedPkn`); all off, the cheapest
/// copy of the card (`ctCheapestPkn`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Match {
    pub condition: bool,
    pub language: bool,
    pub finish: bool,
    pub first_edition: bool,
}

impl Match {
    pub const EXACT: Match = Match { condition: true, language: true, finish: true, first_edition: true };
    pub const ANY: Match = Match { condition: false, language: false, finish: false, first_edition: false };

    /// `C`, `L`, `F`, `E` for each attribute that must match, in that order
    /// (`""` any copy, `"CLFE"` exact): the key of a comp's `ctMatch` map.
    pub fn key(self) -> String {
        [(self.condition, 'C'), (self.language, 'L'), (self.finish, 'F'), (self.first_edition, 'E')]
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, letter)| *letter)
            .collect()
    }

    pub fn from_key(key: &str) -> Match {
        Match {
            condition: key.contains('C'),
            language: key.contains('L'),
            finish: key.contains('F'),
            first_edition: key.contains('E'),
        }
    }

    /// Every combination, `ANY` first and `EXACT` last.
    pub fn all() -> impl Iterator<Item = Match> {
        (0u8..16).map(|bits| Match {
            condition: bits & 8 != 0,
            language: bits & 4 != 0,
            finish: bits & 2 != 0,
            first_edition: bits & 1 != 0,
        })
    }
}

/// The cheapest professional floor among `groups` that shares the attributes
/// `m` asks for with the listing (the generalisation of [`pick_matched_ct`],
/// which is its `EXACT` case and is used for it). An attribute the listing
/// does not state (no condition, no language) matches any offer.
pub fn pick_ct_by(
    groups: &[Value],
    condition: &str,
    language: &str,
    reverse: bool,
    first_edition: bool,
    m: Match,
) -> Option<f64> {
    ct_floor_by(
        groups,
        condition,
        language,
        reverse,
        first_edition,
        m,
        FloorKind::Pro,
    )
    .map(|(pkn, _)| pkn)
}

/// [`pick_ct_by`] with the number of offers behind the floor it chose.
pub fn pick_ct_floor_by(
    groups: &[Value],
    condition: &str,
    language: &str,
    reverse: bool,
    first_edition: bool,
    m: Match,
) -> Option<Floor> {
    ct_floor_by(
        groups,
        condition,
        language,
        reverse,
        first_edition,
        m,
        FloorKind::Pro,
    )
}

/// [`pick_ct_by`] over ALL offers that ship through CardTrader Zero (pro +
/// normal sellers combined), using this condition or better: the cheapest Zero
/// floor and combined offer count behind it, `None` when none.
pub fn pick_ct_zero_all_by(
    groups: &[Value],
    condition: &str,
    language: &str,
    reverse: bool,
    first_edition: bool,
    m: Match,
) -> Option<Floor> {
    ct_floor_by(
        groups,
        condition,
        language,
        reverse,
        first_edition,
        m,
        FloorKind::ZeroAll,
    )
}

/// [`pick_ct_by`] over the professional offers that ship through CardTrader Zero:
/// the floor and the count of pro Zero offers behind it, `None` when none.
pub fn pick_ct_zero_by(
    groups: &[Value],
    condition: &str,
    language: &str,
    reverse: bool,
    first_edition: bool,
    m: Match,
) -> Option<Floor> {
    ct_floor_by(
        groups,
        condition,
        language,
        reverse,
        first_edition,
        m,
        FloorKind::ZeroPro,
    )
}

/// [`pick_ct_by`] over the normal (non-pro) offers that ship through CardTrader Zero:
/// the floor and the count of normal Zero offers behind it, `None` when none.
pub fn pick_ct_all_by(
    groups: &[Value],
    condition: &str,
    language: &str,
    reverse: bool,
    first_edition: bool,
    m: Match,
) -> Option<Floor> {
    ct_floor_by(
        groups,
        condition,
        language,
        reverse,
        first_edition,
        m,
        FloorKind::All,
    )
}

pub fn pick_ct_zero_normal_by(
    groups: &[Value],
    condition: &str,
    language: &str,
    reverse: bool,
    first_edition: bool,
    m: Match,
) -> Option<Floor> {
    ct_floor_by(
        groups,
        condition,
        language,
        reverse,
        first_edition,
        m,
        FloorKind::ZeroNormal,
    )
}

fn ct_floor_by(
    groups: &[Value],
    condition: &str,
    language: &str,
    reverse: bool,
    first_edition: bool,
    m: Match,
    kind: FloorKind,
) -> Option<Floor> {
    if m == Match::EXACT {
        return matched_ct(groups, condition, language, reverse, first_edition, kind).1;
    }
    if m == Match::ANY {
        return matched_ct(groups, condition, language, reverse, first_edition, kind).0;
    }
    let want_condition = CT_CONDITION_SETS.iter().find(|(key, _)| *key == condition).map(|(_, values)| *values);
    let want_language: Option<Vec<String>> = CT_LANGUAGE_NAMES
        .iter()
        .find(|(key, _)| *key == language)
        .map(|(_, values)| values.iter().map(|v| v.to_string()).collect())
        .or_else(|| (!language.is_empty()).then(|| vec![language.to_lowercase()]));
    let mut best: Option<(f64, i64)> = None;
    for group in groups {
        let Some(floor) = group_floor(group, kind) else {
            continue;
        };
        let group_condition = group
            .get("condition")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let group_language = group
            .get("language")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let cond_ok = !m.condition
            || condition_matches(
                &group_condition,
                condition,
                want_condition,
                kind.condition_or_better(),
            );
        let lang_ok = !m.language
            || want_language
                .as_ref()
                .is_none_or(|set| set.iter().any(|entry| *entry == group_language) || group_language == language.to_lowercase());
        let finish_ok = !m.finish || (group.get("reverse") == Some(&Value::Bool(true))) == reverse;
        let first_ok = !m.first_edition
            || (group.get("firstEdition") == Some(&Value::Bool(true))) == first_edition;
        if cond_ok
            && lang_ok
            && finish_ok
            && first_ok
            && best.is_none_or(|(known, _)| floor.0 < known)
        {
            best = Some(floor);
        }
    }
    best.map(round_floor)
}

/// The 16 toggle keys of one CardTrader map: for every combination of toggles
/// (`Match::key`), the CardTrader ask that prices it (`grossPkn`) and what the
/// seller nets at it (`pkn`, after `channel`'s commission) — plus `offers`, the
/// count behind that ask, when `ask` knows it. `ask(m)` is the ask for one
/// combination; a one-of-a-kind copy (graded, signed, altered) has none but the
/// cheapest copy, as `ctMatchedPkn`.
fn ct_match_map(
    item: &PriceItem,
    channel: crate::ct_fees::Channel,
    ask: impl Fn(Match) -> Option<(f64, Option<i64>)>,
) -> Value {
    let rule = crate::ct_fees::rule();
    let mut map = Map::new();
    for m in Match::all() {
        let got = if m != Match::ANY && item.one_of_a_kind() {
            None
        } else {
            ask(m)
        };
        if let Some((gross, offers)) = got {
            let mut entry = json!({ "grossPkn": gross, "pkn": rule.net_pkn(gross, channel) });
            if let Some(offers) = offers {
                entry["offers"] = json!(offers);
            }
            map.insert(m.key(), entry);
        }
    }
    Value::Object(map)
}

pub fn set_ct_matches(
    comp: &mut Value,
    item: &PriceItem,
    channel: crate::ct_fees::Channel,
    ask: impl Fn(Match) -> Option<f64>,
) {
    comp["ctMatch"] = ct_match_map(item, channel, |m| ask(m).map(|gross| (gross, None)));
}

/// [`set_ct_matches`] with the number of offers behind each ask: the live book
/// knows it, a price-store row does not.
pub fn set_ct_matches_counted(
    comp: &mut Value,
    item: &PriceItem,
    channel: crate::ct_fees::Channel,
    ask: impl Fn(Match) -> Option<Floor>,
) {
    comp["ctMatch"] = ct_match_map(item, channel, |m| {
        ask(m).map(|(gross, offers)| (gross, Some(offers)))
    });
}

/// A comp's `ctMatchAll` map: [`set_ct_matches`]'s 16 toggle keys over ALL
/// active CardTrader offers (Zero + non-Zero, pro + normal, condition-or-better),
/// net at the Direct channel (or renetted to the seller's own channel).
pub fn set_ct_matches_all(
    comp: &mut Value,
    item: &PriceItem,
    ask: impl Fn(Match) -> Option<Floor>,
) {
    comp["ctMatchAll"] = ct_match_map(item, crate::ct_fees::Channel::Direct, |m| {
        ask(m).map(|(gross, offers)| (gross, Some(offers)))
    });
}

/// A comp's `ctMatchZeroAll` map: [`set_ct_matches`]'s 16 toggle keys over ALL
/// offers that ship through CardTrader Zero (pro + normal sellers combined,
/// condition-or-better), net at the Zero channel.
pub fn set_ct_matches_zero_all(
    comp: &mut Value,
    item: &PriceItem,
    ask: impl Fn(Match) -> Option<Floor>,
) {
    comp["ctMatchZeroAll"] = ct_match_map(item, crate::ct_fees::Channel::Zero, |m| {
        ask(m).map(|(gross, offers)| (gross, Some(offers)))
    });
}

/// A comp's `ctMatchZero` map: [`set_ct_matches`]'s 16 toggle keys over only
/// the offers that ship through CardTrader Zero (each group's `zeroMinPkn`),
/// net at the Zero channel. A group with no Zero offer has no entry, so a
/// Zero-only strategy reads no price where there is no Zero offer.
pub fn set_ct_matches_zero(
    comp: &mut Value,
    item: &PriceItem,
    ask: impl Fn(Match) -> Option<Floor>,
) {
    comp["ctMatchZero"] = ct_match_map(item, crate::ct_fees::Channel::Zero, |m| {
        ask(m).map(|(gross, offers)| (gross, Some(offers)))
    });
}

/// A comp's `ctMatchZeroNormal` map: the same 16 toggle keys over normal
/// (non-professional) sellers that ship through CardTrader Zero.
pub fn set_ct_matches_zero_normal(
    comp: &mut Value,
    item: &PriceItem,
    ask: impl Fn(Match) -> Option<Floor>,
) {
    comp["ctMatchZeroNormal"] = ct_match_map(item, crate::ct_fees::Channel::Zero, |m| {
        ask(m).map(|(gross, offers)| (gross, Some(offers)))
    });
}

fn day(value: &Value) -> String {
    match value {
        Value::String(text) => text.get(..10).unwrap_or("").to_string(),
        _ => String::new(),
    }
}

fn count(value: &Value) -> i64 {
    value.as_i64().unwrap_or(0).max(0)
}

/// `cardtraderSource`.
pub fn cardtrader_source(rows: &[Value], status: Option<&str>) -> Value {
    let days: Vec<Value> = rows
        .iter()
        .map(|row| {
            json!({
                "day": day(row.get("day").unwrap_or(&Value::Null)),
                "dumpDay": day(row.get("dump_day").unwrap_or(&Value::Null)),
                "lowestAskPkn": number(row.get("lowest_ask_pkn")).unwrap_or(0.0),
                "listingCount": count(row.get("listing_count").unwrap_or(&Value::Null)),
                "listedQuantity": count(row.get("listed_quantity").unwrap_or(&Value::Null)),
                "sellerCount": count(row.get("seller_count").unwrap_or(&Value::Null)),
                "sourceTimestamp": row.get("refreshed_at").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();
    let resolved = status.map(|s| s.to_string()).unwrap_or_else(|| {
        if rows.is_empty() { "empty".into() } else { "available".into() }
    });
    json!({
        "source": "cardtrader_listed",
        "currency": "PKN",
        "metric": "lowestAsk",
        "status": resolved,
        "conditionSpecific": false,
        "languageSpecific": false,
        "days": days,
    })
}

/// A price cell as `f64`. The shared row decoder returns `numeric` and `int8`
/// as strings (the Node shape), so `as_f64` alone read every `numeric` price
/// as missing: CardTrader and Pokoin comps were always empty in production.
fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|n| n.is_finite())
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}

fn unique_card_ids(items: &[PriceItem]) -> Vec<String> {
    let mut seen: HashSet<&str> = HashSet::with_capacity(items.len());
    let mut ids: Vec<String> = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.card_id.as_str()) {
            ids.push(item.card_id.clone());
        }
    }
    ids
}

/// Cheapest active Pokoin listing per card of one game, the caller's own
/// listings left out. Card ids are per game, so the game is part of the key.
const POKOIN_CHEAPEST_SQL: &str = "
    select card_id, min(price_pkn)::float8 as min_pkn
    from public.marketplace_user_listings
    where card_id = any($1::text[])
      and status = 'active'
      and quantity_available > 0
      and price_pkn > 0
      and ($2::text = '' or seller_uid is distinct from $2::text)
      and coalesce(nullif(btrim(marketplace_game), ''), 'pokemon') = $3::text
    group by card_id";

fn pokoin_cheapest_map(rows: &[Value]) -> HashMap<String, f64> {
    let mut out = HashMap::with_capacity(rows.len());
    for row in rows {
        let card_id = row.get("card_id").map(text_of).unwrap_or_default();
        if !card_id.is_empty() {
            if let Some(pkn) = number(row.get("min_pkn")) {
                out.insert(card_id, pkn);
            }
        }
    }
    out
}

/// Which external market feeds `read_prices_with` queries. Bulk pricing passes
/// only the source the chosen strategy actually reads, skipping unused DB and
/// Firestore round trips; `/api/marketplace-price-check` uses [`ReadSources::ALL`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadSources {
    pub ct_offers: bool,
    pub ct_sold: bool,
    pub ct_listed: bool,
    pub pokoin_offers: bool,
    pub pokoin_sold: bool,
    pub cardmarket: bool,
    pub tcgplayer: bool,
}

impl ReadSources {
    pub const ALL: Self = Self {
        ct_offers: true,
        ct_sold: true,
        ct_listed: true,
        pokoin_offers: true,
        pokoin_sold: true,
        cardmarket: true,
        tcgplayer: true,
    };

    pub const NONE: Self = Self {
        ct_offers: false,
        ct_sold: false,
        ct_listed: false,
        pokoin_offers: false,
        pokoin_sold: false,
        cardmarket: false,
        tcgplayer: false,
    };

    /// Minimum feed set needed to evaluate one pricing strategy.
    pub fn for_strategy(source: &str, basis: &str) -> Self {
        match (source, basis) {
            ("cardtrader", "offers") => Self {
                ct_offers: true,
                ..Self::NONE
            },
            ("cardtrader", "sold") => Self {
                ct_sold: true,
                ..Self::NONE
            },
            ("cardmarket", _) => Self {
                cardmarket: true,
                ..Self::NONE
            },
            ("tcgplayer", _) => Self {
                tcgplayer: true,
                ..Self::NONE
            },
            ("pokoin", "offers") => Self {
                pokoin_offers: true,
                ..Self::NONE
            },
            ("pokoin", "sold") => Self {
                pokoin_sold: true,
                ..Self::NONE
            },
            _ => Self::ALL,
        }
    }
}

impl Default for ReadSources {
    fn default() -> Self {
        Self::ALL
    }
}

/// How a price check reads a page's CardTrader offers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadOpts {
    /// Price only from the offers that ship through CardTrader Zero (a
    /// strategy's `zeroOnly`). Pokémon then ignores the price store, which
    /// holds no per-offer Zero data, and answers from the live book (or the
    /// in-memory PKP3 price book when `use_price_book` is set).
    pub zero_only: bool,
    /// Include the all-CardTrader-sellers minimum (`ctMatchAll`: Zero + non-Zero,
    /// pro + normal) by bypassing `cardtrader_facet_prices` (reading the live
    /// snapshot book on Pokémon and PKP3 source 9 on every other TCG).
    pub all_sellers: bool,
    /// CardTrader seller account ids to leave out of the floor (the calling
    /// seller's own CardTrader account, so an undercut strategy never
    /// undercuts the seller's own listings).
    pub exclude_ct_sellers: Vec<String>,
    /// Allow the bulk pricer to answer Pokémon CardTrader offers from the
    /// in-memory PKP3 price book (and `cardtrader_facet_prices` for Pro direct)
    /// while falling back to live `pro_floors` only for 1st-edition copies,
    /// cards missing from the book, or cards where the calling seller's own
    /// CardTrader ask is at or below the book's floor.
    pub use_price_book: bool,
    /// Which market feeds to query (`ReadSources::ALL` by default).
    pub sources: ReadSources,
    /// Return a unified comp carrying every strategy baseline in one payload:
    /// PKP3 Zero (`ctMatchZero*`) + All-sellers (`ctMatchAll`) + Pro direct
    /// (`ctMatch` from the facet store when available), plus Cardmarket/TCG/Pokoin.
    pub unified: bool,
}

/// `readPrices` — per-item comps keyed by public card id, for one game. The
/// comp's `sources` block (CardTrader sold, Pokoin sold, Cardmarket,
/// TCGplayer) is attached from the page's feeds; `pokoin_sales` is Pokoin's
/// own sold feed (loaded by the caller, `None` = unavailable).
pub async fn read_prices(
    db: &DbPools,
    game: &str,
    items: &[PriceItem],
    exclude_seller_uid: &str,
    pokoin_sales: Option<&[PokoinSale]>,
) -> ApiResult<Value> {
    read_prices_with(
        db,
        game,
        items,
        exclude_seller_uid,
        pokoin_sales,
        ReadOpts::default(),
    )
    .await
    .map_err(|error| *error)
}

/// Resolve the true game of `card_ids` that were missing from their initially
/// requested catalog. Checks the indexed multi-game `cardtrader_facet_prices`
/// table first (1 query across all games), then falls back to the Pokémon and
/// satellite `marketplace_search_candidates` tables for OOS cards.
async fn resolve_unmatched_card_games(
    db: &DbPools,
    card_ids: &[String],
    tried_by_card: &HashMap<String, String>,
) -> HashMap<String, String> {
    let mut resolved: HashMap<String, String> = HashMap::new();
    let numeric: Vec<i64> = card_ids
        .iter()
        .filter_map(|id| id.parse::<i64>().ok())
        .collect();
    if numeric.is_empty() {
        return resolved;
    }
    let params = [json!(numeric)];
    if let Ok(rows) = db
        .query(
            "pokemon",
            "select distinct card_id, game from public.cardtrader_facet_prices where card_id = any($1::bigint[])",
            &params,
        )
        .await
    {
        for row in rows {
            let cid = row.get("card_id").map(text_of).unwrap_or_default();
            let g = row
                .get("game")
                .and_then(Value::as_str)
                .map(crate::db::normalize_game)
                .unwrap_or_default();
            if !cid.is_empty() && !g.is_empty() {
                resolved.entry(cid).or_insert(g);
            }
        }
    }
    let remaining = |res: &HashMap<String, String>| -> Vec<i64> {
        card_ids
            .iter()
            .filter(|id| !res.contains_key(*id))
            .filter_map(|id| id.parse::<i64>().ok())
            .collect()
    };
    let rem = remaining(&resolved);
    if rem.is_empty() {
        return resolved;
    }
    let poke_candidates: Vec<i64> = rem
        .iter()
        .copied()
        .filter(|id| tried_by_card.get(&id.to_string()).map(String::as_str) != Some("pokemon"))
        .collect();
    if !poke_candidates.is_empty() {
        let p = [json!(poke_candidates)];
        if let Ok(rows) = db
            .query(
                "pokemon",
                "select card_id from public.marketplace_search_candidates where card_id = any($1::bigint[])",
                &p,
            )
            .await
        {
            for row in rows {
                let cid = row.get("card_id").map(text_of).unwrap_or_default();
                if !cid.is_empty() {
                    resolved.entry(cid).or_insert_with(|| "pokemon".to_string());
                }
            }
        }
    }
    let rem = remaining(&resolved);
    if rem.is_empty() {
        return resolved;
    }
    let mut probes = tokio::task::JoinSet::new();
    for (sat_game, _) in crate::powertools_games::catalogs() {
        if sat_game == "pokemon" {
            continue;
        }
        let sat_ids: Vec<i64> = rem
            .iter()
            .copied()
            .filter(|id| {
                tried_by_card.get(&id.to_string()).map(String::as_str) != Some(sat_game.as_str())
            })
            .collect();
        if sat_ids.is_empty() {
            continue;
        }
        let db = db.clone();
        probes.spawn(async move {
            let p = [json!(sat_ids)];
            let rows = db
                .query(
                    &sat_game,
                    "select card_id from public.marketplace_search_candidates where card_id = any($1::bigint[])",
                    &p,
                )
                .await
                .unwrap_or_default();
            let hits: Vec<String> = rows
                .into_iter()
                .filter_map(|row| row.get("card_id").map(text_of).filter(|s| !s.is_empty()))
                .collect();
            (sat_game, hits)
        });
    }
    while let Some(Ok((sat_game, hits))) = probes.join_next().await {
        for cid in hits {
            resolved.entry(cid).or_insert_with(|| sat_game.clone());
        }
    }
    resolved
}

/// [`read_prices`] with the reading options.
///
/// Prices every item against its own TCG (`item.game` when provided, else the
/// request's `game`), and automatically resolves any card whose `card_id` is
/// absent from the requested catalog to its true TCG so mixed-game or
/// wrong-game batches never lose prices.
///
/// The error is boxed because an unboxed `ApiError` makes this signature result
/// large enough for clippy's `result_large_err`; every call site unboxes it.
pub async fn read_prices_with(
    db: &DbPools,
    game: &str,
    items: &[PriceItem],
    exclude_seller_uid: &str,
    pokoin_sales: Option<&[PokoinSale]>,
    opts: ReadOpts,
) -> Result<Value, Box<ApiError>> {
    if items.is_empty() {
        return Ok(json!({}));
    }
    let default_game = crate::db::normalize_game(game);
    let mut by_game: Vec<(String, Vec<PriceItem>)> = Vec::new();
    for item in items {
        let g = item
            .game
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(crate::db::normalize_game)
            .unwrap_or_else(|| default_game.clone());
        if let Some((_, bucket)) = by_game.iter_mut().find(|(k, _)| k == &g) {
            bucket.push(item.clone());
        } else {
            by_game.push((g, vec![item.clone()]));
        }
    }

    let mut prices = Map::new();
    let mut unmatched: Vec<(String, PriceItem)> = Vec::new();
    for (g, group_items) in &by_game {
        let (group_prices, matched_ids) =
            read_single_game_prices(db, g, group_items, exclude_seller_uid, pokoin_sales, &opts)
                .await?;
        for (k, v) in group_prices {
            prices.insert(k, v);
        }
        for item in group_items {
            if !matched_ids.contains(&item.card_id) {
                unmatched.push((g.clone(), item.clone()));
            }
        }
    }

    if !unmatched.is_empty() {
        let mut tried_by_card: HashMap<String, String> = HashMap::new();
        let mut unmatched_ids: Vec<String> = Vec::new();
        for (tried_game, item) in &unmatched {
            tried_by_card
                .entry(item.card_id.clone())
                .or_insert_with(|| tried_game.clone());
            if !unmatched_ids.contains(&item.card_id) {
                unmatched_ids.push(item.card_id.clone());
            }
        }
        let resolved = resolve_unmatched_card_games(db, &unmatched_ids, &tried_by_card).await;
        let mut retry_by_game: Vec<(String, Vec<PriceItem>)> = Vec::new();
        for (tried_game, item) in unmatched {
            if let Some(actual_game) = resolved.get(&item.card_id) {
                if actual_game != &tried_game {
                    if let Some((_, bucket)) =
                        retry_by_game.iter_mut().find(|(k, _)| k == actual_game)
                    {
                        bucket.push(item);
                    } else {
                        retry_by_game.push((actual_game.clone(), vec![item]));
                    }
                }
            }
        }
        for (actual_game, retry_items) in &retry_by_game {
            if let Ok((retry_prices, _)) = read_single_game_prices(
                db,
                actual_game,
                retry_items,
                exclude_seller_uid,
                pokoin_sales,
                &opts,
            )
            .await
            {
                for (k, v) in retry_prices {
                    prices.insert(k, v);
                }
            }
        }
    }

    Ok(Value::Object(prices))
}

/// Conservative upper-bound gross PKN across the PKP3 tiers that `opts` might
/// read for one Pokémon item. Uses `Match::EXACT` (the highest floor any toggle
/// combination can pick for this facet) so a seller whose own offer sits at the
/// `IT NM` floor still triggers `seller_threat` even when `EN NM` is cheaper.
fn pkp3_min_tier_pkn(
    asks: &crate::price_book::CtAsks,
    card: u32,
    item: &PriceItem,
    opts: &ReadOpts,
) -> Option<f64> {
    let finish = item.reverse;
    let mut highest: Option<u32> = None;
    let mut consider = |slice: &[crate::price_book::Ask]| {
        if let Some(cents) = crate::price_book::facet_cents_by(
            slice,
            &item.language,
            &item.condition,
            finish,
            Match::EXACT,
        ) {
            highest = Some(highest.map_or(cents, |prev| prev.max(cents)));
        }
    };
    if opts.zero_only {
        consider(asks.card_zero_pro(card));
        consider(asks.card_zero_normal(card));
        consider(asks.card(card));
    }
    if opts.all_sellers {
        consider(asks.card_all(card));
    }
    highest.map(crate::price_book::pkn_from_cents)
}

fn pkp3_has_card(asks: &crate::price_book::CtAsks, card: u32) -> bool {
    !asks.card(card).is_empty()
        || !asks.card_all(card).is_empty()
        || !asks.card_zero_pro(card).is_empty()
        || !asks.card_zero_normal(card).is_empty()
}

async fn read_single_game_prices(
    db: &DbPools,
    game: &str,
    items: &[PriceItem],
    exclude_seller_uid: &str,
    pokoin_sales: Option<&[PokoinSale]>,
    opts: &ReadOpts,
) -> Result<(Map<String, Value>, HashSet<String>), Box<ApiError>> {
    if game != "pokemon" {
        return read_game_prices(db, game, items, exclude_seller_uid, pokoin_sales, opts).await;
    }
    let ids = unique_card_ids(items);
    if ids.is_empty() {
        return Ok((Map::new(), HashSet::new()));
    }
    let numeric_ids: Vec<i64> = ids.iter().filter_map(|id| id.parse::<i64>().ok()).collect();
    let src_mask = opts.sources;
    let want_pkp3_pokemon = src_mask.ct_offers
        && opts.use_price_book
        && (opts.unified || opts.zero_only || opts.all_sellers);
    let want_store_with_excl = src_mask.ct_offers
        && opts.use_price_book
        && (opts.unified || (!opts.zero_only && !opts.all_sellers));
    let skip_store = !src_mask.ct_offers
        || (!opts.unified && (opts.zero_only || opts.all_sellers))
        || (!opts.use_price_book && !opts.exclude_ct_sellers.is_empty());
    let need_mapping =
        src_mask.ct_offers || src_mask.ct_sold || src_mask.ct_listed || src_mask.cardmarket;
    let need_seller_mins =
        (want_pkp3_pokemon || want_store_with_excl) && !opts.exclude_ct_sellers.is_empty();

    let mapping_params = [json!(numeric_ids)];
    let pokoin_params = [json!(ids), json!(exclude_seller_uid), json!("pokemon")];

    let mapping_fut = async {
        if need_mapping {
            db.query(
                "pokemon",
                "select card_id, ct_id from public.marketplace_search_candidates where card_id = any($1::bigint[])",
                &mapping_params,
            )
            .await
        } else {
            Ok(Vec::new())
        }
    };
    let pokoin_fut = async {
        if src_mask.pokoin_offers {
            db.query("pokemon", POKOIN_CHEAPEST_SQL, &pokoin_params)
                .await
        } else {
            Ok(Vec::new())
        }
    };
    let cm_run_fut = async {
        if src_mask.cardmarket {
            if opts.use_price_book {
                price_sources::fetch_cm_run_cached(db, "pokemon").await
            } else {
                price_sources::fetch_cm_run(db, "pokemon").await
            }
        } else {
            None
        }
    };
    let pkp3_fut = async {
        if want_pkp3_pokemon {
            crate::price_book::ct_asks("pokemon").await
        } else {
            None
        }
    };
    let (mapping, pokoin_rows, store, cm_run, pkp3_asks) = tokio::join!(
        mapping_fut,
        pokoin_fut,
        store_lookup(db, "pokemon", &numeric_ids, skip_store),
        cm_run_fut,
        pkp3_fut,
    );
    let (mapping, pokoin_rows) = (mapping?, pokoin_rows?);

    let mut ct_str_by_card: HashMap<String, String> = HashMap::with_capacity(mapping.len());
    let mut blueprint_map: HashMap<String, i64> = HashMap::with_capacity(mapping.len());
    let mut ct_id_set: HashSet<i64> = HashSet::with_capacity(mapping.len());
    let mut ct_ids: Vec<i64> = Vec::with_capacity(mapping.len());
    for row in &mapping {
        if let (Some(card_id), Some(ct_id)) = (
            row.get("card_id").map(text_of),
            row.get("ct_id").filter(|value| !value.is_null()).map(text_of),
        ) {
            if !ct_id.is_empty() {
                if let Ok(number) = ct_id.parse::<i64>() {
                    blueprint_map.insert(card_id.clone(), number);
                    if ct_id_set.insert(number) {
                        ct_ids.push(number);
                    }
                }
                ct_str_by_card.insert(card_id, ct_id);
            }
        }
    }
    let seller_mins = if need_seller_mins {
        seller_min_offers(db, &opts.exclude_ct_sellers, &ct_ids).await
    } else {
        Some(HashMap::new())
    };

    // Decide which items can be answered in RAM (PKP3 or facet store) and which
    // small subset needs a live `pro_floors` DB scan (1st Ed, cards missing from
    // the book/store, or cards where the calling seller's own CT offer is at or
    // below the floor so excluding them could raise it).
    let mut pkp3_answered: HashSet<String> = HashSet::new();
    let mut store_answered: HashSet<String> = HashSet::new();
    let mut live_ct_ids: Vec<i64> = Vec::new();
    if src_mask.ct_offers {
        let mut live_ct_set: HashSet<i64> = HashSet::new();
        if let (Some(asks), Some(s_mins)) = (pkp3_asks.as_deref(), seller_mins.as_ref()) {
            for item in items {
                let card_u32 = item.card_id.parse::<u32>().ok();
                let bp = blueprint_map.get(&item.card_id).copied();
                let has_book =
                    !item.first_edition && card_u32.is_some_and(|cid| pkp3_has_card(asks, cid));
                let seller_threat = if !opts.exclude_ct_sellers.is_empty() {
                    match (bp.and_then(|id| s_mins.get(&id).copied()), card_u32) {
                        (Some(my_pkn), Some(cid)) => {
                            let floor = pkp3_min_tier_pkn(asks, cid, item, opts);
                            floor.is_none_or(|f| my_pkn <= f + 0.02)
                        }
                        _ => false,
                    }
                } else {
                    false
                };
                if has_book && !seller_threat {
                    pkp3_answered.insert(price_check_key(item));
                } else if let Some(bp_id) = bp {
                    if live_ct_set.insert(bp_id) {
                        live_ct_ids.push(bp_id);
                    }
                }
            }
        } else if let Some(hit) = store.as_ref() {
            if !opts.exclude_ct_sellers.is_empty() {
                if let Some(s_mins) = seller_mins.as_ref() {
                    for item in items {
                        let bp = blueprint_map.get(&item.card_id).copied();
                        let (_, matched) = hit.comp(item);
                        let seller_threat = match bp.and_then(|id| s_mins.get(&id).copied()) {
                            Some(my_pkn) => matched.is_none_or(|f| {
                                crate::ct_fees::strip_safeguard_pkn(my_pkn) <= f + 0.02
                            }),
                            None => false,
                        };
                        if !seller_threat {
                            store_answered.insert(price_check_key(item));
                        } else if let Some(bp_id) = bp {
                            if live_ct_set.insert(bp_id) {
                                live_ct_ids.push(bp_id);
                            }
                        }
                    }
                } else {
                    live_ct_ids = ct_ids.clone();
                }
            } else {
                for item in items {
                    store_answered.insert(price_check_key(item));
                }
            }
        } else {
            live_ct_ids = ct_ids.clone();
        }
    }

    let to = crate::time_util::iso_from_ms(crate::time_util::now_ms())
        .get(..10)
        .unwrap_or("")
        .to_string();
    let from = {
        let ms = crate::time_util::now_ms() - 29 * 86_400_000;
        crate::time_util::iso_from_ms(ms).get(..10).unwrap_or("").to_string()
    };

    let listed_sql = listed_bulk_sql();
    let listed_params = [json!(ct_ids), json!(from), json!(to)];
    let table = if src_mask.cardmarket {
        crate::powertools_games::catalogs()
            .into_iter()
            .find(|(g, _)| g == "pokemon")
            .map(|(_, table)| table)
            .unwrap_or_else(|| "public.cardtrader_pokemon_blueprints".to_string())
    } else {
        String::new()
    };

    // Run live `pro_floors` (for only the fallback blueprints!) concurrently with
    // whichever secondary feeds `opts.sources` actually requested.
    let pro_fut = async {
        if live_ct_ids.is_empty() {
            Ok(Map::new())
        } else {
            pro_floors(db, &live_ct_ids, &opts.exclude_ct_sellers).await
        }
    };
    let ct_sold_fut = async {
        if src_mask.ct_sold {
            price_sources::fetch_ct_sold(db, "pokemon", &ct_ids).await
        } else {
            None
        }
    };
    let listed_fut = async {
        if src_mask.ct_listed && !ct_ids.is_empty() {
            db.query("pokemon", &listed_sql, &listed_params)
                .await
                .unwrap_or_default()
        } else {
            Vec::new()
        }
    };
    let cm_products_fut = async {
        if src_mask.cardmarket {
            if opts.use_price_book {
                price_sources::fetch_cm_products_cached(db, "pokemon", &table, &ct_ids).await
            } else {
                price_sources::fetch_cm_products(db, "pokemon", &table, &ct_ids).await
            }
        } else {
            None
        }
    };
    let tcg_fut = async {
        if src_mask.tcgplayer {
            price_sources::fetch_tcg(db, "pokemon", &numeric_ids).await
        } else {
            price_sources::TcgOutcome::Unconfigured
        }
    };

    let (ct_groups_res, ct_sold, listed_rows, cm_products, tcg) =
        tokio::join!(pro_fut, ct_sold_fut, listed_fut, cm_products_fut, tcg_fut,);
    let ct_groups = ct_groups_res?;

    let (cm_floors, cardmarket) = if src_mask.cardmarket {
        let mut product_ids: Vec<i64> = cm_products
            .iter()
            .flat_map(|products| products.values().flatten().copied())
            .collect();
        product_ids.sort_unstable();
        product_ids.dedup();
        let (cm_floor_mins, cm_guide_res) = tokio::join!(
            async {
                if opts.use_price_book {
                    price_sources::fetch_cm_floors_cached(db, "pokemon", &product_ids).await
                } else {
                    price_sources::fetch_cm_floors(db, "pokemon", &product_ids).await
                }
            },
            async {
                if cm_run.is_some() && cm_products.is_some() {
                    price_sources::fetch_cm_guide(db, "pokemon", &product_ids).await
                } else {
                    None
                }
            }
        );
        let floors = match (&cm_products, cm_floor_mins) {
            (Some(products), Some(minimums)) => Some(price_sources::CmFloorGroups {
                products_by_blueprint: products.clone(),
                minimums_by_product: minimums,
            }),
            _ => None,
        };
        let cm = match (cm_run, cm_products, cm_guide_res) {
            (Some(as_of), Some(products), Some(mut guide)) => {
                if opts.use_price_book {
                    price_sources::overlay_tcgnotify_low_cached(
                        db,
                        "pokemon",
                        &product_ids,
                        &mut guide,
                    )
                    .await;
                } else {
                    price_sources::overlay_tcgnotify_low(db, "pokemon", &product_ids, &mut guide)
                        .await;
                }
                price_sources::CardmarketOutcome::Feed(price_sources::CardmarketFeed {
                    as_of,
                    products_by_blueprint: products,
                    guide_by_product: guide,
                })
            }
            _ => price_sources::CardmarketOutcome::Unavailable,
        };
        (floors, cm)
    } else {
        (None, price_sources::CardmarketOutcome::Unavailable)
    };

    let pokoin_by_card = pokoin_cheapest_map(&pokoin_rows);
    let mut listed_by_bp: HashMap<String, Vec<Value>> = HashMap::new();
    for row in listed_rows {
        let bp = row.get("blueprint_id").map(text_of).unwrap_or_default();
        if !bp.is_empty() {
            listed_by_bp.entry(bp).or_default().push(row);
        }
    }

    let sources = PageSources {
        game: "pokemon".to_string(),
        blueprint_by_card: blueprint_map,
        ct_sold,
        pokoin_sales: if src_mask.pokoin_sold {
            pokoin_sales
        } else {
            None
        },
        cardmarket,
        cm_floors,
        tcg,
    };

    let mut matched_ids: HashSet<String> = ct_str_by_card.keys().cloned().collect();
    let mut prices = Map::new();
    for item in items {
        let key = price_check_key(item);
        let pokoin_cheapest_val = pokoin_by_card.get(&item.card_id).copied();

        if pkp3_answered.contains(&key) {
            if let Some(asks) = pkp3_asks.as_deref() {
                let mut comp = game_comp(item, Some(asks), pokoin_cheapest_val, &sources);
                if opts.zero_only {
                    comp["ctZeroSource"] = json!("price_book");
                }
                if opts.unified {
                    if let Some(hit) = store.as_ref() {
                        let (pro_cheapest, pro_matched) = hit.comp(item);
                        let pro_matched = pro_matched.filter(|_| !item.one_of_a_kind());
                        if pro_cheapest.is_some() || pro_matched.is_some() {
                            comp["ctBasis"] = json!("pro");
                            comp["ctAsOf"] = json!(hit.refreshed_at.clone());
                            ct_fields(
                                &mut comp,
                                pro_cheapest,
                                pro_matched,
                                crate::ct_fees::Channel::Direct,
                            );
                            set_ct_matches(&mut comp, item, crate::ct_fees::Channel::Direct, |m| {
                                hit.comp_by(item, m)
                            });
                        }
                    }
                }
                matched_ids.insert(item.card_id.clone());
                prices.insert(key, comp.clone());
                prices.insert(item.card_id.clone(), comp);
                continue;
            }
        }

        let ct_id = ct_str_by_card.get(&item.card_id);
        let use_store_row = store_answered.contains(&key);
        let groups = if use_store_row {
            Vec::new()
        } else {
            ct_id
                .and_then(|id| ct_groups.get(id))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
        };
        let (ct_cheapest, ct_matched) = if use_store_row {
            store.as_ref().map_or((None, None), |hit| hit.comp(item))
        } else {
            pick_matched_ct(
                &groups,
                &item.condition,
                &item.language,
                item.reverse,
                item.first_edition,
            )
        };
        let ct_matched = ct_matched.filter(|_| !item.one_of_a_kind());
        let sold_median = ct_id.and_then(|id| id.parse::<i64>().ok()).and_then(|bp| {
            sources
                .ct_sold
                .as_ref()
                .and_then(|rows| price_sources::sold_median_of(rows, bp))
        });
        let listed_days: &[Value] = ct_id
            .and_then(|id| listed_by_bp.get(id))
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut comp = json!({
            "pokoinCheapestPkn": pokoin_cheapest_val,
            "ctBasis": "pro",
            "ctAsOf": if use_store_row { store.as_ref().map(|hit| hit.refreshed_at.clone()) } else { None },
            "cardtraderListed": cardtrader_source(listed_days, None),
        });
        ct_fields(&mut comp, ct_cheapest, ct_matched, crate::ct_fees::Channel::Direct);
        if use_store_row {
            if let Some(hit) = store.as_ref() {
                set_ct_matches(&mut comp, item, crate::ct_fees::Channel::Direct, |m| {
                    hit.comp_by(item, m)
                });
            }
        } else if src_mask.ct_offers {
            set_ct_matches_counted(&mut comp, item, crate::ct_fees::Channel::Direct, |m| {
                pick_ct_floor_by(
                    &groups,
                    &item.condition,
                    &item.language,
                    item.reverse,
                    item.first_edition,
                    m,
                )
            });
            set_ct_matches_all(&mut comp, item, |m| {
                pick_ct_all_by(
                    &groups,
                    &item.condition,
                    &item.language,
                    item.reverse,
                    item.first_edition,
                    m,
                )
            });
            set_ct_matches_zero_all(&mut comp, item, |m| {
                pick_ct_zero_all_by(
                    &groups,
                    &item.condition,
                    &item.language,
                    item.reverse,
                    item.first_edition,
                    m,
                )
            });
            set_ct_matches_zero(&mut comp, item, |m| {
                pick_ct_zero_by(
                    &groups,
                    &item.condition,
                    &item.language,
                    item.reverse,
                    item.first_edition,
                    m,
                )
            });
            set_ct_matches_zero_normal(&mut comp, item, |m| {
                pick_ct_zero_normal_by(
                    &groups,
                    &item.condition,
                    &item.language,
                    item.reverse,
                    item.first_edition,
                    m,
                )
            });
            if opts.zero_only {
                comp["ctZeroSource"] = json!("live");
            }
        }
        // CardTrader sales: what their sellers netted.
        comp["soldMedianGrossPkn"] = json!(sold_median);
        comp["soldMedianPkn"] = json!(sold_median.and_then(|pkn| crate::ct_fees::rule().net_pkn(pkn, crate::ct_fees::Channel::Direct)));
        price_sources::attach(&mut comp, item, crate::ct_fees::Channel::Direct, &sources);
        prices.insert(key, comp.clone());
        prices.insert(item.card_id.clone(), comp);
    }
    Ok((prices, matched_ids))
}

/// The CardTrader fields of a comp. `ctMatchedPkn` / `ctCheapestPkn` are what
/// a seller nets on CardTrader at those asks, after CardTrader's commission
/// and its VAT (`ct_fees`); the asks themselves stay in `ctMatchedGrossPkn` /
/// `ctCheapestGrossPkn`, and `ctFee` names the rule.
pub fn ct_fields(comp: &mut Value, cheapest: Option<f64>, matched: Option<f64>, channel: crate::ct_fees::Channel) {
    let rule = crate::ct_fees::rule();
    let net = |gross: Option<f64>| gross.and_then(|pkn| rule.net_pkn(pkn, channel));
    comp["ctCheapestPkn"] = json!(net(cheapest));
    comp["ctMatchedPkn"] = json!(net(matched));
    comp["ctCheapestGrossPkn"] = json!(cheapest);
    comp["ctMatchedGrossPkn"] = json!(matched);
    comp["ctFee"] = rule.describe(channel);
}

/// One comp of a game other than Pokémon. CardTrader asks come from the
/// game's price file: the cheapest CardTrader Zero copy of the listing's
/// language and finish in its condition or better (`price_book::facet_cents`).
/// The `sources` block comes from the page's feeds (`sources`).
pub fn game_comp(
    item: &PriceItem,
    asks: Option<&crate::price_book::CtAsks>,
    pokoin_cheapest: Option<f64>,
    sources: &PageSources,
) -> Value {
    let card = item.card_id.parse::<u32>().ok();
    let (cheapest, matched) = match (asks, card) {
        (Some(asks), Some(card)) => crate::price_book::facet_cents(
            asks.card(card),
            &item.language,
            &item.condition,
            item.foil || item.reverse,
        ),
        _ => (None, None),
    };
    let matched = matched.filter(|_| !item.one_of_a_kind());
    let mut comp = json!({
        "pokoinCheapestPkn": pokoin_cheapest,
        "ctBasis": "zero",
        "cardtraderListed": cardtrader_source(&[], Some(if asks.is_some() { "empty" } else { "unavailable" })),
    });
    ct_fields(
        &mut comp,
        cheapest.map(crate::price_book::seller_ask_pkn_from_cents),
        matched.map(crate::price_book::seller_ask_pkn_from_cents),
        crate::ct_fees::Channel::Zero,
    );
    set_ct_matches(&mut comp, item, crate::ct_fees::Channel::Zero, |m| match (asks, card) {
        (Some(asks), Some(card)) => crate::price_book::facet_cents_by(asks.card(card), &item.language, &item.condition, item.foil || item.reverse, m)
            .map(crate::price_book::seller_ask_pkn_from_cents),
        _ => None,
    });
    // Source 7 = all CardTrader Zero (`ctMatchZeroAll`);
    // Source 10 = CardTrader Zero pro / 1-Day-Ready (`ctMatchZero`, fallback to source 7 on legacy files);
    // Source 11 = CardTrader Zero normal / private (`ctMatchZeroNormal`);
    // Source 9 = all active CardTrader sellers, Zero + non-Zero, pro + normal (`ctMatchAll`, fallback to source 7).
    comp["ctMatchZeroAll"] = comp["ctMatch"].clone();
    comp["ctMatchZero"] = ct_match_map(item, crate::ct_fees::Channel::Zero, |m| {
        match (asks, card) {
            (Some(asks), Some(card)) => crate::price_book::facet_cents_by(
                asks.card_zero_pro(card),
                &item.language,
                &item.condition,
                item.foil || item.reverse,
                m,
            )
            .map(|cents| (crate::price_book::seller_ask_pkn_from_cents(cents), None)),
            _ => None,
        }
    });
    if asks.is_some_and(|a| a.has_zero_tiers()) {
        comp["ctMatchZeroNormal"] = ct_match_map(item, crate::ct_fees::Channel::Zero, |m| {
            match (asks, card) {
                (Some(asks), Some(card)) => crate::price_book::facet_cents_by(
                    asks.card_zero_normal(card),
                    &item.language,
                    &item.condition,
                    item.foil || item.reverse,
                    m,
                )
                .map(|cents| (crate::price_book::seller_ask_pkn_from_cents(cents), None)),
                _ => None,
            }
        });
    }
    comp["ctMatchAll"] = ct_match_map(item, crate::ct_fees::Channel::Direct, |m| {
        match (asks, card) {
            (Some(asks), Some(card)) => crate::price_book::facet_cents_by(
                asks.card_all(card),
                &item.language,
                &item.condition,
                item.foil || item.reverse,
                m,
            )
            .map(|cents| (crate::price_book::seller_ask_pkn_from_cents(cents), None)),
            _ => None,
        }
    });
    // CardTrader sales of this game's blueprint, net of the Zero fee.
    let sold_median = sources.ct_sold.as_ref().and_then(|rows| {
        sources
            .blueprint_by_card
            .get(&item.card_id)
            .copied()
            .and_then(|bp| price_sources::sold_median_of(rows, bp))
    });
    comp["soldMedianGrossPkn"] = json!(sold_median);
    comp["soldMedianPkn"] = json!(sold_median.and_then(|pkn| crate::ct_fees::rule().net_pkn(pkn, crate::ct_fees::Channel::Zero)));
    price_sources::attach(&mut comp, item, crate::ct_fees::Channel::Zero, sources);
    comp
}

async fn read_game_prices(
    db: &DbPools,
    game: &str,
    items: &[PriceItem],
    exclude_seller_uid: &str,
    pokoin_sales: Option<&[PokoinSale]>,
    opts: &ReadOpts,
) -> Result<(Map<String, Value>, HashSet<String>), Box<ApiError>> {
    let ids = unique_card_ids(items);
    if ids.is_empty() {
        return Ok((Map::new(), HashSet::new()));
    }
    let src_mask = opts.sources;
    let numeric_ids: Vec<i64> = ids.iter().filter_map(|id| id.parse::<i64>().ok()).collect();
    let skip_store =
        !src_mask.ct_offers || opts.all_sellers || opts.zero_only || opts.use_price_book;
    let need_mapping = src_mask.ct_sold || src_mask.cardmarket || !opts.use_price_book;

    let pokoin_params = [json!(ids), json!(exclude_seller_uid), json!(game)];
    let mapping_params = [json!(numeric_ids)];

    let pokoin_fut = async {
        if src_mask.pokoin_offers {
            db.query("pokemon", POKOIN_CHEAPEST_SQL, &pokoin_params)
                .await
        } else {
            Ok(Vec::new())
        }
    };
    let mapping_fut = async {
        if need_mapping {
            db.query(
                game,
                "select card_id, ct_id from public.marketplace_search_candidates where card_id = any($1::bigint[])",
                &mapping_params,
            )
            .await
            .unwrap_or_default()
        } else {
            Vec::new()
        }
    };
    let cm_run_fut = async {
        if src_mask.cardmarket {
            price_sources::fetch_cm_run(db, game).await
        } else {
            None
        }
    };
    let asks_fut = async {
        if src_mask.ct_offers && skip_store {
            crate::price_book::ct_asks(game).await
        } else {
            None
        }
    };

    let (pokoin_rows, store, mapping, cm_run, prefetched_asks) = tokio::join!(
        pokoin_fut,
        store_lookup(db, game, &numeric_ids, skip_store),
        mapping_fut,
        cm_run_fut,
        asks_fut,
    );
    let pokoin_rows = pokoin_rows?;
    let mut blueprint_by_card: HashMap<String, i64> = HashMap::with_capacity(mapping.len());
    for row in &mapping {
        if let (Some(card_id), Some(ct_id)) = (
            row.get("card_id").map(text_of),
            row.get("ct_id").filter(|value| !value.is_null()).map(text_of),
        ) {
            if let Ok(blueprint) = ct_id.parse::<i64>() {
                blueprint_by_card.insert(card_id, blueprint);
            }
        }
    }
    let mut ct_ids: Vec<i64> = blueprint_by_card.values().copied().collect();
    ct_ids.sort_unstable();
    ct_ids.dedup();
    let table = if src_mask.cardmarket {
        crate::powertools_games::catalogs()
            .into_iter()
            .find(|(g, _)| g == game)
            .map(|(_, table)| table)
            .unwrap_or_default()
    } else {
        String::new()
    };

    let ct_sold_fut = async {
        if src_mask.ct_sold {
            price_sources::fetch_ct_sold(db, game, &ct_ids).await
        } else {
            None
        }
    };
    let cm_products_fut = async {
        if src_mask.cardmarket {
            price_sources::fetch_cm_products(db, game, &table, &ct_ids).await
        } else {
            None
        }
    };
    let tcg_fut = async {
        if src_mask.tcgplayer {
            price_sources::fetch_tcg(db, game, &numeric_ids).await
        } else {
            price_sources::TcgOutcome::Unconfigured
        }
    };
    let (ct_sold, cm_products, tcg) = tokio::join!(ct_sold_fut, cm_products_fut, tcg_fut);

    let (cm_floors, cardmarket) = if src_mask.cardmarket {
        let mut product_ids: Vec<i64> = cm_products
            .iter()
            .flat_map(|products| products.values().flatten().copied())
            .collect();
        product_ids.sort_unstable();
        product_ids.dedup();
        let (cm_floor_mins, cm_guide_res) = tokio::join!(
            price_sources::fetch_cm_floors(db, game, &product_ids),
            async {
                if cm_run.is_some() && cm_products.is_some() {
                    price_sources::fetch_cm_guide(db, game, &product_ids).await
                } else {
                    None
                }
            }
        );
        let floors = match (&cm_products, cm_floor_mins) {
            (Some(products), Some(minimums)) => Some(price_sources::CmFloorGroups {
                products_by_blueprint: products.clone(),
                minimums_by_product: minimums,
            }),
            _ => None,
        };
        let cm = match (cm_run, cm_products, cm_guide_res) {
            (Some(as_of), Some(products), Some(mut guide)) => {
                price_sources::overlay_tcgnotify_low(db, game, &product_ids, &mut guide).await;
                price_sources::CardmarketOutcome::Feed(price_sources::CardmarketFeed {
                    as_of,
                    products_by_blueprint: products,
                    guide_by_product: guide,
                })
            }
            _ => price_sources::CardmarketOutcome::Unavailable,
        };
        (floors, cm)
    } else {
        (None, price_sources::CardmarketOutcome::Unavailable)
    };

    let pokoin_by_card = pokoin_cheapest_map(&pokoin_rows);
    let sources = PageSources {
        game: game.to_string(),
        blueprint_by_card,
        ct_sold,
        pokoin_sales: if src_mask.pokoin_sold {
            pokoin_sales
        } else {
            None
        },
        cardmarket,
        cm_floors,
        tcg,
    };
    let mut matched_ids: HashSet<String> = sources.blueprint_by_card.keys().cloned().collect();
    let mut prices = Map::new();
    if let Some(hit) = store {
        for item in items {
            let comp = store_game_comp(
                item,
                &hit,
                pokoin_by_card.get(&item.card_id).copied(),
                &sources,
            );
            prices.insert(price_check_key(item), comp.clone());
            prices.insert(item.card_id.clone(), comp);
        }
        return Ok((prices, matched_ids));
    }
    let asks = if prefetched_asks.is_some() {
        prefetched_asks
    } else if src_mask.ct_offers {
        crate::price_book::ct_asks(game).await
    } else {
        None
    };
    for item in items {
        if let (Some(book), Ok(cid)) = (asks.as_deref(), item.card_id.parse::<u32>()) {
            if pkp3_has_card(book, cid) {
                matched_ids.insert(item.card_id.clone());
            }
        }
        let comp = game_comp(
            item,
            asks.as_deref(),
            pokoin_by_card.get(&item.card_id).copied(),
            &sources,
        );
        prices.insert(price_check_key(item), comp.clone());
        prices.insert(item.card_id.clone(), comp);
    }
    Ok((prices, matched_ids))
}

/// The price store's rows of a page, or `None` (the live path) when the store
/// cannot answer. A store error never fails the price check. A zero-only
/// strategy is answered `None` outright: a stored facet has no per-offer Zero
/// data, so only the live book can say which sellers ship through Zero.
async fn store_lookup(
    db: &DbPools,
    game: &str,
    card_ids: &[i64],
    zero_only: bool,
) -> Option<crate::facet_store::StoreHit> {
    if zero_only {
        return None;
    }
    match crate::facet_store::lookup(db, game, card_ids).await {
        Ok(hit) => hit,
        Err(error) => {
            tracing::warn!(game, error = %error, "price store lookup failed; pricing live");
            None
        }
    }
}

/// [`game_comp`] from the price store: the same comp, plus when the store
/// was refilled (`ctAsOf`).
pub fn store_game_comp(
    item: &PriceItem,
    hit: &crate::facet_store::StoreHit,
    pokoin_cheapest: Option<f64>,
    sources: &PageSources,
) -> Value {
    let (cheapest, matched) = hit.comp(item);
    let matched = matched.filter(|_| !item.one_of_a_kind());
    let mut comp = json!({
        "pokoinCheapestPkn": pokoin_cheapest,
        "ctBasis": "zero",
        "ctAsOf": hit.refreshed_at,
        "cardtraderListed": cardtrader_source(&[], Some("empty")),
    });
    ct_fields(&mut comp, cheapest, matched, crate::ct_fees::Channel::Zero);
    set_ct_matches(&mut comp, item, crate::ct_fees::Channel::Zero, |m| hit.comp_by(item, m));
    // The store's rows for a game other than Pokémon are already the cheapest
    // CardTrader Zero offers (pro + normal, condition-or-better), so its map
    // answers both `Zero · all` and `Zero · pro`.
    comp["ctMatchZeroAll"] = comp["ctMatch"].clone();
    comp["ctMatchZero"] = comp["ctMatch"].clone();
    comp["ctMatchAll"] = comp["ctMatch"].clone();
    // CardTrader sales of this game's blueprint, net of the Zero fee.
    let sold_median = sources.ct_sold.as_ref().and_then(|rows| {
        sources
            .blueprint_by_card
            .get(&item.card_id)
            .copied()
            .and_then(|bp| price_sources::sold_median_of(rows, bp))
    });
    comp["soldMedianGrossPkn"] = json!(sold_median);
    comp["soldMedianPkn"] = json!(sold_median.and_then(|pkn| crate::ct_fees::rule().net_pkn(pkn, crate::ct_fees::Channel::Zero)));
    price_sources::attach(&mut comp, item, crate::ct_fees::Channel::Zero, sources);
    comp
}

/// A comp's net fields again with the seller's own CardTrader channel (what
/// this seller would net at those asks): the column and the pricer price a
/// seller's listing by their own commission, not the market basis's. The
/// `sources.cardtrader.sold` entries are renetted from their `grossPkn` too.
/// Every CardTrader match map (`ctMatch`, `ctMatchAll`, `ctMatchZero`,
/// `ctMatchZeroAll`, `ctMatchZeroNormal`) is renetted at this seller's own
/// CardTrader commission so a `feeExclusive` strategy round-trips cleanly back
/// to the target CardTrader ask when pushed via `ct_ask_eur`.
pub fn renet(comp: &mut Value, channel: crate::ct_fees::Channel) {
    let gross = |key: &str| comp.get(key).and_then(Value::as_f64);
    let (cheapest, matched, sold) = (gross("ctCheapestGrossPkn"), gross("ctMatchedGrossPkn"), gross("soldMedianGrossPkn"));
    ct_fields(comp, cheapest, matched, channel);
    if comp.get("soldMedianGrossPkn").is_some() {
        comp["soldMedianPkn"] = json!(sold.and_then(|pkn| crate::ct_fees::rule().net_pkn(pkn, channel)));
    }
    for map_key in [
        "ctMatch",
        "ctMatchAll",
        "ctMatchZero",
        "ctMatchZeroAll",
        "ctMatchZeroNormal",
    ] {
        if let Some(map) = comp.get_mut(map_key).and_then(Value::as_object_mut) {
            for entry in map.values_mut() {
                let gross = entry.get("grossPkn").and_then(Value::as_f64);
                entry["pkn"] =
                    json!(gross.and_then(|pkn| crate::ct_fees::rule().net_pkn(pkn, channel)));
            }
        }
    }
    if let Some(sold) = comp
        .get_mut("sources")
        .and_then(Value::as_object_mut)
        .and_then(|sources| sources.get_mut("cardtrader"))
        .and_then(|cardtrader| cardtrader.get_mut("sold"))
        .and_then(Value::as_object_mut)
    {
        for entry in sold.values_mut() {
            let gross = entry.get("grossPkn").and_then(Value::as_f64);
            entry["pkn"] = json!(gross.and_then(|pkn| crate::ct_fees::rule().net_pkn(pkn, channel)).map(price_sources::round2));
        }
    }
}

/// [`handle_for`] for a connected seller: comps net of that seller's own
/// commission (`channel`, `ct_fees::seller_channel_cached`), with Pokoin's
/// own sold feed loaded through `firestore` when given.
#[allow(clippy::result_large_err)]
pub async fn handle_for(
    db: &DbPools,
    firestore: Option<&dyn crate::firebase::FirestoreStore>,
    game: &str,
    raw_items: &str,
    exclude_seller_uid: &str,
    channel: Option<crate::ct_fees::Channel>,
) -> ApiResult<Value> {
    handle_for_with(
        db,
        firestore,
        game,
        raw_items,
        exclude_seller_uid,
        channel,
        ReadOpts::default(),
    )
    .await
    .map_err(|error| *error)
}

/// [`handle_for`] with the reading options: a CardTrader Zero-only strategy
/// needs the comp's `ctMatchZero`, which only a `zero_only` read answers.
///
/// The error is boxed because an unboxed `ApiError` makes this signature result
/// large enough for clippy's `result_large_err`; every caller unboxes it.
/// Non-blocking stale-while-revalidate entry point using `Arc<dyn FirestoreStore>`.
pub async fn handle_for_with_arc(
    db: &DbPools,
    firestore: Option<Arc<dyn crate::firebase::FirestoreStore>>,
    game: &str,
    raw_items: &str,
    exclude_seller_uid: &str,
    channel: Option<crate::ct_fees::Channel>,
    opts: ReadOpts,
) -> Result<Value, Box<ApiError>> {
    let sales = if opts.sources.pokoin_sold {
        match firestore {
            Some(store) => crate::pokoin_sold::recent_arc(store).await,
            None => crate::pokoin_sold::SoldFeed::Unavailable,
        }
    } else {
        crate::pokoin_sold::SoldFeed::Unavailable
    };
    let mut payload = handle_inner_with(
        db,
        game,
        raw_items,
        exclude_seller_uid,
        sales.as_slice(),
        opts,
    )
    .await?;
    if let (Some(channel), Some(prices)) = (channel, payload["prices"].as_object_mut()) {
        for comp in prices.values_mut() {
            renet(comp, channel);
        }
    }
    Ok(payload)
}

pub async fn handle_for_with(
    db: &DbPools,
    firestore: Option<&dyn crate::firebase::FirestoreStore>,
    game: &str,
    raw_items: &str,
    exclude_seller_uid: &str,
    channel: Option<crate::ct_fees::Channel>,
    opts: ReadOpts,
) -> Result<Value, Box<ApiError>> {
    let sales = if opts.sources.pokoin_sold {
        match firestore {
            Some(store) => crate::pokoin_sold::recent(store).await,
            None => crate::pokoin_sold::SoldFeed::Unavailable,
        }
    } else {
        crate::pokoin_sold::SoldFeed::Unavailable
    };
    let mut payload = handle_inner_with(
        db,
        game,
        raw_items,
        exclude_seller_uid,
        sales.as_slice(),
        opts,
    )
    .await?;
    if let (Some(channel), Some(prices)) = (channel, payload["prices"].as_object_mut()) {
        for comp in prices.values_mut() {
            renet(comp, channel);
        }
    }
    Ok(payload)
}

/// Handler helper: validate + read.
pub async fn handle(db: &DbPools, game: &str, raw_items: &str, exclude_seller_uid: &str) -> ApiResult<Value> {
    handle_inner_with(
        db,
        game,
        raw_items,
        exclude_seller_uid,
        None,
        ReadOpts::default(),
    )
    .await
    .map_err(|error| *error)
}

/// A request's `allSellers` flag: `1` or `true`, either case.
pub fn parse_all_sellers(raw: Option<&str>) -> bool {
    parse_zero_only(raw)
}

/// A request's `zeroOnly` flag: `1` or `true`, either case. Anything else —
/// absent, empty, `0`, `false` — is an ordinary read.
pub fn parse_zero_only(raw: Option<&str>) -> bool {
    let value = raw.unwrap_or("").trim().to_ascii_lowercase();
    value == "1" || value == "true"
}

/// Handler helper: validate + read, with the reading options.
async fn handle_inner_with(
    db: &DbPools,
    game: &str,
    raw_items: &str,
    exclude_seller_uid: &str,
    pokoin_sales: Option<&[PokoinSale]>,
    opts: ReadOpts,
) -> Result<Value, Box<ApiError>> {
    let items = parse_items(raw_items);
    if items.is_empty() {
        return Err(Box::new(ApiError::bad_request(clean_text(
            Some("items query param required (cardId[:COND:LANG], max 100)."),
            200,
        ))));
    }
    let prices = read_prices_with(db, game, &items, exclude_seller_uid, pokoin_sales, opts).await?;
    let count = prices.as_object().map(|map| map.len()).unwrap_or(0);
    Ok(json!({ "prices": prices, "source": "pokoin+cardtrader", "count": count }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_parsing_matches_reference() {
        let items = parse_items("633380:NM:IT,713648, 000713648 ,bad,:NM");
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].card_id, "633380");
        assert_eq!(items[0].condition, "NM");
        assert_eq!(items[0].language, "IT");
        assert_eq!(items[1].card_id, "713648");
        assert_eq!(items[1].condition, "");
        // leading zeros are stripped; de-dup keys the raw chunk
        assert_eq!(items[2].card_id, "713648");
        assert!(!items[0].reverse && !items[0].first_edition);
        let flagged = parse_items("633380:NM:IT:R,633380:NM:IT:RF");
        assert!(flagged[0].reverse && !flagged[0].first_edition);
        assert!(flagged[1].reverse && flagged[1].first_edition);
        assert_eq!(price_check_key(&flagged[1]), "633380:NM:IT:RF");
        // Pokoin's LP / HP / PO are CardTrader's SP / PL / Poor.
        let pokoin = parse_items("1:LP:EN,2:HP:EN,3:PO:EN,4:poor:EN,5:MINT:EN");
        let keys: Vec<&str> = pokoin.iter().map(|item| item.condition.as_str()).collect();
        assert_eq!(keys, ["SP", "PL", "Poor", "Poor", "NM"]);
        assert_eq!(price_check_key(&items[1]), "713648:::");
    }

    #[test]
    fn zero_only_query_param_reads_one_and_true() {
        assert!(parse_zero_only(Some("1")));
        assert!(parse_zero_only(Some("true")));
        assert!(parse_zero_only(Some("TRUE")));
        assert!(parse_zero_only(Some(" True ")));
        assert!(!parse_zero_only(Some("0")));
        assert!(!parse_zero_only(Some("")));
        assert!(!parse_zero_only(Some("false")));
        assert!(!parse_zero_only(None));
        // An absent or ordinary flag reads the comps like every other price check.
        assert!(!ReadOpts::default().zero_only);
        assert!(ReadOpts::default().exclude_ct_sellers.is_empty());
        assert!(
            ReadOpts {
                zero_only: true,
                ..ReadOpts::default()
            }
            .zero_only
        );
    }

    #[test]
    fn matched_ct_prefers_condition_and_language() {
        let groups = vec![
            json!({"condition": "nm", "language": "english", "minPkn": 12.0}),
            json!({"condition": "sp", "language": "italian", "minPkn": 5.0}),
        ];
        let (cheapest, matched) = pick_matched_ct(&groups, "NM", "EN", false, false);
        assert_eq!(cheapest, Some(5.0));
        assert_eq!(matched, Some(12.0));
        // NM:IT matches neither group → no matched price, cheapest still reported
        let (cheapest, matched) = pick_matched_ct(&groups, "NM", "IT", false, false);
        assert_eq!(cheapest, Some(5.0));
        assert_eq!(matched, None);
        let (_, matched) = pick_matched_ct(&groups, "SP", "IT", false, false);
        assert_eq!(matched, Some(5.0));
        let (cheapest, matched) = pick_matched_ct(&groups, "", "", false, false);
        assert_eq!(cheapest, Some(5.0));
        assert_eq!(matched, None);
        assert_eq!(pick_matched_ct(&[], "NM", "EN", false, false), (None, None));
    }

    #[test]
    fn read_sources_scopes_each_strategy_to_its_own_feed() {
        let ct_offers = ReadSources::for_strategy("cardtrader", "offers");
        assert!(ct_offers.ct_offers);
        assert!(
            !ct_offers.ct_sold
                && !ct_offers.ct_listed
                && !ct_offers.pokoin_offers
                && !ct_offers.pokoin_sold
                && !ct_offers.cardmarket
                && !ct_offers.tcgplayer
        );

        let ct_sold = ReadSources::for_strategy("cardtrader", "sold");
        assert!(ct_sold.ct_sold && !ct_sold.ct_offers);

        let cm = ReadSources::for_strategy("cardmarket", "trend");
        assert!(cm.cardmarket && !cm.ct_offers && !cm.tcgplayer);

        let tcg = ReadSources::for_strategy("tcgplayer", "market");
        assert!(tcg.tcgplayer && !tcg.ct_offers && !tcg.cardmarket);

        let pkn = ReadSources::for_strategy("pokoin", "offers");
        assert!(pkn.pokoin_offers && !pkn.ct_offers && !pkn.pokoin_sold);

        assert_eq!(ReadOpts::default().sources, ReadSources::ALL);
        assert!(!ReadOpts::default().use_price_book);
    }

    #[test]
    fn numeric_cells_decoded_as_strings_still_price() {
        assert_eq!(number(Some(&json!("38.0000000000000000"))), Some(38.0));
        assert_eq!(number(Some(&json!(22.5))), Some(22.5));
        assert_eq!(number(Some(&json!("x"))), None);
        assert_eq!(number(None), None);
        // Groups built from string cells match like numeric ones.
        let groups = vec![json!({"condition": "NM", "language": "IT", "minPkn": "22.0000"})];
        assert_eq!(pick_matched_ct(&groups, "NM", "IT", false, false).1, Some(22.0));
        assert!(pro_floor_sql().contains("::float8 as min_pkn"));
        assert!(PRO_FLOOR_CHUNK <= 100, "one query stays well inside the replica's 30 s statement timeout");
    }

    #[test]
    fn matched_ct_needs_the_same_finishes() {
        // The 2026-10-15 complaint: a reverse or first-edition listing was
        // priced from the plain printing's cheapest offer.
        let groups = vec![
            json!({"condition": "NM", "language": "IT", "reverse": false, "firstEdition": false, "minPkn": 20.0}),
            json!({"condition": "NM", "language": "IT", "reverse": true, "firstEdition": false, "minPkn": 60.0}),
        ];
        assert_eq!(pick_matched_ct(&groups, "NM", "IT", false, false).1, Some(20.0));
        assert_eq!(pick_matched_ct(&groups, "NM", "IT", true, false).1, Some(60.0));
        assert_eq!(pick_matched_ct(&groups, "NM", "IT", false, true).1, None);
        // The strategy toggles: each attribute on its own.
        let cl = Match { condition: true, language: true, ..Match::ANY };
        assert_eq!(pick_ct_by(&groups, "NM", "IT", true, false, cl), Some(20.0), "finish off: the plain copy prices a reverse");
        assert_eq!(pick_ct_by(&groups, "NM", "IT", true, false, Match { finish: true, ..cl }), Some(60.0));
        assert_eq!(pick_ct_by(&groups, "NM", "IT", false, true, Match { finish: true, ..cl }), Some(20.0), "1st edition off");
        assert_eq!(pick_ct_by(&groups, "NM", "IT", false, true, Match::EXACT), None);
        let mixed = vec![
            json!({"condition": "nm", "language": "english", "minPkn": 12.0}),
            json!({"condition": "sp", "language": "italian", "minPkn": 5.0}),
        ];
        assert_eq!(pick_ct_by(&mixed, "NM", "IT", false, false, Match { language: true, ..Match::ANY }), Some(5.0));
        assert_eq!(pick_ct_by(&mixed, "NM", "IT", false, false, Match { condition: true, ..Match::ANY }), Some(12.0));
        assert_eq!(pick_ct_by(&mixed, "NM", "IT", false, false, Match::ANY), Some(5.0));
        assert_eq!(pick_ct_by(&mixed, "NM", "IT", false, false, cl), None);
    }

    #[test]
    fn pro_floor_counts_only_current_professional_offers() {
        let sql = pro_floor_sql();
        assert!(sql.contains("offer.seller_type = 'pro'"));
        assert!(sql.contains("on_vacation"));
        assert!(sql.contains("interval '3 days'"));
        assert!(
            sql.contains("max(last_seen_at) over")
                && sql.contains("offer.last_seen_at >= offer.bp_latest_seen - interval '1 hour'"),
            "only offers from each blueprint's latest dump snapshot count (no vanished ghost rows from earlier days)"
        );
        assert!(sql.contains("group by 1, 2, 3, 4, 5"), "condition, language, reverse and first edition are facets");
        // Graded, signed and altered copies never set a raw card's floor.
        assert!(sql.contains("offer.raw_metadata->>'graded', '') <> 'true'"));
        assert!(sql.contains("offer.properties->>'signed', '') <> 'true'"));
        assert!(sql.contains("offer.properties->>'altered', '') <> 'true'"));
        assert!(sql.contains("zero_normal_min_pkn"));
        assert!(!pro_floor_all_sql().contains("zero_normal_min_pkn"));
        assert!(pro_floor_all_sql().contains("bp_latest_seen"));
    }

    #[test]
    fn zero_pro_and_zero_normal_floors_stay_separate() {
        let groups = vec![
            json!({
                "condition": "NM", "language": "IT", "reverse": false, "firstEdition": false,
                "minPkn": 436.0, "offers": 3,
                "zeroMinPkn": 436.0, "zeroOffers": 2,
                "zeroNormalMinPkn": 378.0, "zeroNormalOffers": 3
            }),
            json!({
                "condition": "SP", "language": "IT", "reverse": false, "firstEdition": false,
                "minPkn": null, "offers": 0,
                "zeroMinPkn": null, "zeroOffers": 0,
                "zeroNormalMinPkn": 120.0, "zeroNormalOffers": 1
            }),
        ];
        assert_eq!(
            pick_ct_floor_by(&groups, "NM", "IT", false, false, Match::EXACT),
            Some((436.0, 3))
        );
        assert_eq!(
            pick_ct_zero_by(&groups, "NM", "IT", false, false, Match::EXACT),
            Some((436.0, 2))
        );
        assert_eq!(
            pick_ct_zero_normal_by(&groups, "NM", "IT", false, false, Match::EXACT),
            Some((378.0, 3))
        );
        assert_eq!(
            pick_ct_floor_by(&groups, "SP", "IT", false, false, Match::EXACT),
            Some((436.0, 3)),
            "SP pro floor falls back to better-condition NM pro floor instead of returning NoComp"
        );
        // Zero floors use condition-or-better (matching all other TCGs):
        // NM (436 pro / 378 normal) can price SP when no cheaper SP exists,
        // while SP (120 normal) never leaks into NM.
        assert_eq!(
            pick_ct_zero_by(&groups, "SP", "IT", false, false, Match::EXACT),
            Some((436.0, 2)),
            "SP pro Zero falls back to better-condition NM pro Zero"
        );
        assert_eq!(
            pick_ct_zero_normal_by(&groups, "SP", "IT", false, false, Match::EXACT),
            Some((120.0, 1)),
            "cheaper SP normal Zero beats NM normal Zero"
        );
        assert_eq!(
            pick_ct_zero_all_by(&groups, "NM", "IT", false, false, Match::EXACT),
            Some((378.0, 5)),
            "NM Zero-all picks min(pro 436, normal 378) and never leaks SP 120"
        );
        assert_eq!(
            pick_ct_zero_all_by(&groups, "SP", "IT", false, false, Match::EXACT),
            Some((120.0, 1)),
            "SP Zero-all picks cheapest across NM/SP pro+normal"
        );
        // When NM Zero is cheaper than SP Zero, SP Zero uses the cheaper NM offer.
        let inverted = vec![
            json!({
                "condition": "NM", "language": "IT", "reverse": false, "firstEdition": false,
                "minPkn": 100.0, "offers": 1,
                "zeroMinPkn": 100.0, "zeroOffers": 1,
                "zeroNormalMinPkn": 90.0, "zeroNormalOffers": 2
            }),
            json!({
                "condition": "SP", "language": "IT", "reverse": false, "firstEdition": false,
                "minPkn": 150.0, "offers": 1,
                "zeroMinPkn": 150.0, "zeroOffers": 1,
                "zeroNormalMinPkn": 140.0, "zeroNormalOffers": 1
            }),
        ];
        assert_eq!(
            pick_ct_zero_all_by(&inverted, "SP", "IT", false, false, Match::EXACT),
            Some((90.0, 3)),
            "cheaper NM Zero caps SP Zero so LP/SP listings never price above NM Zero"
        );
        assert_eq!(
            pick_ct_zero_by(&inverted, "SP", "IT", false, false, Match::EXACT),
            Some((100.0, 1)),
            "cheaper NM pro Zero caps SP pro Zero"
        );
        assert_eq!(
            pick_ct_floor_by(&inverted, "SP", "IT", false, false, Match::EXACT),
            Some((100.0, 1)),
            "cheaper NM pro caps SP pro so SP listings never price above NM"
        );
        assert_eq!(
            pick_ct_floor_by(&inverted, "MP", "IT", false, false, Match::EXACT),
            Some((100.0, 1)),
            "MP pro falls back to cheaper NM pro instead of returning NoComp"
        );
        assert_eq!(
            pick_ct_floor_by(&inverted, "Poor", "IT", false, false, Match::EXACT),
            Some((100.0, 1)),
            "Poor pro falls back to cheaper NM pro instead of returning NoComp"
        );
        // Cheaper worse-condition pro offer prices itself without leaking upward into NM.
        let normal_slope = vec![
            json!({"condition": "NM", "language": "IT", "reverse": false, "firstEdition": false, "minPkn": 100.0, "offers": 2}),
            json!({"condition": "SP", "language": "IT", "reverse": false, "firstEdition": false, "minPkn": 60.0, "offers": 1}),
            json!({"condition": "MP", "language": "IT", "reverse": false, "firstEdition": false, "minPkn": 120.0, "offers": 1}),
        ];
        assert_eq!(
            pick_matched_ct(&normal_slope, "NM", "IT", false, false).1,
            Some(100.0)
        );
        assert_eq!(
            pick_matched_ct(&normal_slope, "SP", "IT", false, false).1,
            Some(60.0)
        );
        assert_eq!(
            pick_matched_ct(&normal_slope, "MP", "IT", false, false).1,
            Some(60.0)
        );
        assert_eq!(
            pick_matched_ct(&normal_slope, "PL", "IT", false, false).1,
            Some(60.0)
        );
        assert_eq!(
            pick_matched_ct(&normal_slope, "Poor", "IT", false, false).1,
            Some(60.0)
        );
    }

    #[test]
    fn pkp3_min_tier_pkn_uses_exact_facet_for_non_en_seller_exclusion() {
        use crate::price_book::{Ask, CtAsks, SOURCE_CT_ASK, SOURCE_CT_ZERO_PRO_ASK};
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"PKP3");
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        // EN NM (variant 1) = €0.10 (20 PKN), IT NM (variant 2) = €0.50 (100 PKN).
        let rows: [(u8, Ask); 4] = [
            (
                SOURCE_CT_ASK,
                Ask {
                    card_id: 596808,
                    variant: 1,
                    cents: 10,
                },
            ),
            (
                SOURCE_CT_ASK,
                Ask {
                    card_id: 596808,
                    variant: 2,
                    cents: 50,
                },
            ),
            (
                SOURCE_CT_ZERO_PRO_ASK,
                Ask {
                    card_id: 596808,
                    variant: 1,
                    cents: 10,
                },
            ),
            (
                SOURCE_CT_ZERO_PRO_ASK,
                Ask {
                    card_id: 596808,
                    variant: 2,
                    cents: 50,
                },
            ),
        ];
        bytes.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        for (src, ask) in rows {
            bytes.extend_from_slice(&ask.card_id.to_le_bytes());
            bytes.push(src);
            bytes.push(ask.variant);
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&ask.cents.to_le_bytes());
        }
        let asks = CtAsks::parse(&bytes).expect("valid PKP3");
        let item = PriceItem {
            card_id: "596808".into(),
            condition: "NM".into(),
            language: "IT".into(),
            reverse: false,
            first_edition: false,
            foil: false,
            graded: false,
            signed: false,
            altered: false,
            game: Some("pokemon".into()),
        };
        let opts = ReadOpts {
            zero_only: true,
            ..ReadOpts::default()
        };
        assert_eq!(
            pkp3_min_tier_pkn(&asks, 596808, &item, &opts),
            Some(100.0),
            "IT NM seller at 100 PKN must see 100 PKN floor (not EN 20 PKN) so self-exclusion triggers"
        );
    }

    #[test]
    fn one_of_a_kind_flags_round_trip() {
        let items = parse_items("801148:NM:EN:H,801148:NM:EN:G,801148:NM:EN:RFHGSA,801148:NM:EN");
        assert!(items[0].foil && !items[0].one_of_a_kind());
        assert!(items[1].graded && items[1].one_of_a_kind());
        assert!(items[2].reverse && items[2].first_edition && items[2].foil);
        assert!(items[2].graded && items[2].signed && items[2].altered);
        assert_eq!(price_check_key(&items[2]), "801148:NM:EN:RFHGSA");
        assert_eq!(price_check_key(&items[0]), "801148:NM:EN:H");
        assert_eq!(price_check_key(&items[3]), "801148:NM:EN:");
        assert!(!items[3].one_of_a_kind());
    }

    #[test]
    fn other_games_price_distinct_zero_zero_pro_1dr_zero_normal_and_all_from_pkp3() {
        use crate::price_book::{
            Ask, CtAsks, SOURCE_CT_ALL_ASK, SOURCE_CT_ASK, SOURCE_CT_ZERO_NORMAL_ASK,
            SOURCE_CT_ZERO_PRO_ASK,
        };
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"PKP3");
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&6u16.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        let rows: [(u8, Ask); 5] = [
            // Source 7 (all CardTrader Zero: pro/1DR + normal Zero): EN NM €14.11
            (
                SOURCE_CT_ASK,
                Ask {
                    card_id: 801148,
                    variant: 1,
                    cents: 1411,
                },
            ),
            // Source 9 (all CardTrader sellers, incl. non-Zero normal): EN NM €8.48, EN SP €11.21
            (
                SOURCE_CT_ALL_ASK,
                Ask {
                    card_id: 801148,
                    variant: 1,
                    cents: 848,
                },
            ),
            (
                SOURCE_CT_ALL_ASK,
                Ask {
                    card_id: 801148,
                    variant: 1 + 16,
                    cents: 1121,
                },
            ),
            // Source 10 (Zero pro / 1-Day-Ready): EN NM €18.50
            (
                SOURCE_CT_ZERO_PRO_ASK,
                Ask {
                    card_id: 801148,
                    variant: 1,
                    cents: 1850,
                },
            ),
            // Source 11 (Zero normal / private): EN NM €14.11
            (
                SOURCE_CT_ZERO_NORMAL_ASK,
                Ask {
                    card_id: 801148,
                    variant: 1,
                    cents: 1411,
                },
            ),
        ];
        bytes.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        for (source, row) in rows {
            bytes.extend_from_slice(&row.card_id.to_le_bytes());
            bytes.push(source);
            bytes.push(row.variant);
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&row.cents.to_le_bytes());
        }
        let asks = CtAsks::parse(&bytes).unwrap();
        assert!(asks.has_all_asks());
        assert!(asks.has_zero_tiers());
        let comp = |raw: &str| {
            game_comp(
                &parse_items(raw)[0],
                Some(&asks),
                None,
                &crate::price_sources::PageSources::empty("riftbound"),
            )
        };
        let nm = comp("801148:NM:EN");
        // PKP3 cents are CardTrader buyer-facing totals (ask + Safeguard):
        // €8.48 - €0.15 = €8.33 (1666 PKN); €14.11 - €0.21 = €13.90 (2780 PKN);
        // €18.50 - €0.27 = €18.23 (3646 PKN).
        assert_eq!(nm["ctMatchAll"]["CLFE"]["grossPkn"], json!(1666.0));
        assert!(
            nm["ctMatchAll"]["CLFE"]["pkn"].as_f64().unwrap() < 1666.0,
            "net of CT seller fee"
        );
        assert_eq!(nm["ctMatchZeroAll"]["CLFE"]["grossPkn"], json!(2780.0));
        assert_eq!(nm["ctMatchZero"]["CLFE"]["grossPkn"], json!(3646.0));
        assert_eq!(nm["ctMatchZeroNormal"]["CLFE"]["grossPkn"], json!(2780.0));
        // SP takes condition-or-better (NM €8.48 < SP €11.21).
        assert_eq!(
            comp("801148:SP:EN")["ctMatchAll"]["CLFE"]["grossPkn"],
            json!(1666.0)
        );
    }

    #[test]
    fn pokemon_all_sellers_floor_picks_non_zero_normal_below_zero_and_pro() {
        let groups = vec![json!({
            "condition": "near mint",
            "language": "en",
            "reverse": false,
            "firstEdition": false,
            "minPkn": 3916.0,
            "offers": 3,
            "zeroMinPkn": 3916.0,
            "zeroOffers": 3,
            "zeroNormalMinPkn": 2822.0,
            "zeroNormalOffers": 1,
            "allMinPkn": 1696.0,
            "allOffers": 6
        })];
        let mut comp = json!({});
        let item = parse_items("220358:NM:EN")[0].clone();
        set_ct_matches_all(&mut comp, &item, |m| {
            pick_ct_all_by(
                &groups,
                &item.condition,
                &item.language,
                item.reverse,
                item.first_edition,
                m,
            )
        });
        set_ct_matches_zero_all(&mut comp, &item, |m| {
            pick_ct_zero_all_by(
                &groups,
                &item.condition,
                &item.language,
                item.reverse,
                item.first_edition,
                m,
            )
        });
        assert_eq!(comp["ctMatchAll"]["CLFE"]["grossPkn"], json!(1696.0));
        assert_eq!(comp["ctMatchAll"]["CLFE"]["offers"], json!(6));
        assert!(comp["ctMatchAll"]["CLFE"]["pkn"].as_f64().unwrap() < 1696.0);
        assert_eq!(comp["ctMatchZeroAll"]["CLFE"]["grossPkn"], json!(2822.0));
        assert!(parse_all_sellers(Some("1")));
        assert!(parse_all_sellers(Some("true")));
        assert!(!parse_all_sellers(Some("0")));
        assert!(!parse_all_sellers(None));
    }

    #[test]
    fn other_games_price_from_the_zero_asks_of_the_listing_facets() {
        use crate::price_book::{Ask, CtAsks};
        // Riftbound 801148: EN NM 1.20, EN SP 0.90, EN NM foil 6.00, FR NM 0.50.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"PKP3");
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&6u16.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        let rows: [Ask; 4] = [
            Ask { card_id: 801148, variant: 1, cents: 120 },
            Ask { card_id: 801148, variant: 1 + 16, cents: 90 },
            Ask { card_id: 801148, variant: 1 + 128, cents: 600 },
            Ask { card_id: 801148, variant: 3, cents: 50 },
        ];
        bytes.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        for row in rows {
            bytes.extend_from_slice(&row.card_id.to_le_bytes());
            bytes.push(7);
            bytes.push(row.variant);
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&row.cents.to_le_bytes());
        }
        let asks = CtAsks::parse(&bytes).unwrap();
        let comp = |raw: &str| game_comp(&parse_items(raw)[0], Some(&asks), None, &crate::price_sources::PageSources::empty("riftbound"));
        // NM is priced by NM copies only; SP by the cheaper SP copy.
        assert_eq!(comp("801148:NM:EN")["ctMatchedGrossPkn"], json!(220.0));
        assert_eq!(comp("801148:SP:EN")["ctMatchedGrossPkn"], json!(160.0));
        assert_eq!(comp("801148:MP:EN")["ctMatchedGrossPkn"], json!(160.0));
        assert_eq!(comp("801148:NM:EN:H")["ctMatchedGrossPkn"], json!(1172.0));
        assert_eq!(comp("801148:NM:FR")["ctMatchedGrossPkn"], json!(80.0));
        assert_eq!(comp("801148:NM:EN")["ctCheapestGrossPkn"], json!(80.0));
        assert_eq!(
            comp("801148:NM:EN")["ctMatchZeroAll"]["CLFE"]["grossPkn"],
            json!(220.0)
        );
        assert_eq!(
            comp("801148:SP:EN")["ctMatchZeroAll"]["CLFE"]["grossPkn"],
            json!(160.0)
        );
        assert_eq!(
            comp("801148:MP:EN")["ctMatchZeroAll"]["CLFE"]["grossPkn"],
            json!(160.0)
        );
        assert_eq!(comp("801148:NM:EN")["ctBasis"], "zero");
        // The toggles' asks: same language only, same condition (or better)
        // only, same finish only; the price file has no 1st edition.
        let ask = |raw: &str, key: &str| comp(raw)["ctMatch"][key]["grossPkn"].clone();
        assert_eq!(ask("801148:NM:EN", "CLFE"), json!(220.0));
        assert_eq!(ask("801148:NM:EN", "CLF"), json!(220.0));
        assert_eq!(ask("801148:NM:EN", "L"), json!(160.0));
        assert_eq!(ask("801148:NM:EN", "LF"), json!(160.0));
        assert_eq!(ask("801148:NM:EN", "C"), json!(80.0));
        assert_eq!(ask("801148:NM:EN", ""), json!(80.0));
        assert_eq!(
            ask("801148:NM:EN:H", "CL"),
            json!(220.0),
            "finish off: the plain copy prices a foil"
        );
        assert!(
            comp("801148:NM:EN")["ctMatch"]["CLFE"]["pkn"]
                .as_f64()
                .unwrap()
                < 220.0,
            "the net is after the commission"
        );
        assert_eq!(
            ask("801148:NM:EN:G", "CL"),
            Value::Null,
            "a one-of-a-kind copy has only the cheapest copy"
        );
        assert_eq!(ask("801148:NM:EN:G", ""), json!(80.0));
        // No such facet, a one-of-a-kind copy, another card, no file: no price.
        assert_eq!(comp("801148:NM:IT")["ctMatchedGrossPkn"], Value::Null);
        assert_eq!(comp("801148:NM:EN:G")["ctMatchedGrossPkn"], Value::Null);
        assert_eq!(comp("801148:NM:EN:S")["ctMatchedGrossPkn"], Value::Null);
        assert_eq!(comp("801150:NM:EN")["ctMatchedGrossPkn"], Value::Null);
        // What a seller nets: 240 PKN (€1.20) Zero ask less 7 % (8.4 c) and its VAT = 219.5 PKN.
        assert_eq!(comp("801148:NM:EN")["ctMatchedPkn"], json!(201.21));
        assert_eq!(comp("801148:NM:EN")["ctFee"]["pct"], json!(7.0));
        assert_eq!(comp("801148:NM:EN:G")["ctMatchedPkn"], Value::Null);
        let none = game_comp(&parse_items("801148:NM:EN")[0], None, Some(30.0), &crate::price_sources::PageSources::empty("riftbound"));
        assert_eq!(none["ctMatchedGrossPkn"], Value::Null);
        assert_eq!(none["pokoinCheapestPkn"], json!(30.0));
        assert_eq!(none["cardtraderListed"]["status"], "unavailable");
    }

    #[test]
    fn a_sellers_column_nets_their_own_commission() {
        // A €10.00 Zero ask: the market basis nets 7 % (1829.2 PKN); a direct
        // seller nets 5 % (1878 PKN). Small asks hit the 1-cent minimum either way.
        let mut comp = json!({});
        ct_fields(&mut comp, Some(2000.0), Some(2000.0), crate::ct_fees::Channel::Zero);
        assert_eq!(comp["ctMatchedPkn"], json!(1829.2));
        renet(&mut comp, crate::ct_fees::Channel::Direct);
        assert_eq!(comp["ctMatchedPkn"], json!(1878.0));
        assert_eq!(comp["ctMatchedGrossPkn"], json!(2000.0));
        assert_eq!(comp["ctFee"]["channel"], "direct");
        let mut small = json!({});
        ct_fields(&mut small, Some(28.0), Some(28.0), crate::ct_fees::Channel::Zero);
        let zero = small["ctMatchedPkn"].clone();
        renet(&mut small, crate::ct_fees::Channel::Direct);
        assert_eq!(small["ctMatchedPkn"], zero, "Spiderling €0.14: 1 cent + VAT either way, 25.56 PKN");
    }

    #[test]
    fn listed_source_shape() {
        let source = cardtrader_source(
            &[json!({"day": "2026-10-01", "dump_day": "2026-09-30", "lowest_ask_pkn": 3.5,
                     "listing_count": 2, "listed_quantity": 4, "seller_count": 1,
                     "refreshed_at": "2026-10-01T00:00:00Z"})],
            None,
        );
        assert_eq!(source["status"], "available");
        assert_eq!(source["days"][0]["lowestAskPkn"], 3.5);
        assert_eq!(source["days"][0]["listingCount"], 2);
        assert_eq!(cardtrader_source(&[], None)["status"], "empty");
        assert_eq!(cardtrader_source(&[], Some("unavailable"))["status"], "unavailable");
    }

    #[test]
    fn renet_renets_the_cardtrader_sold_entries_from_their_gross() {
        let mut comp = json!({
            "ctMatch": { "CLFE": { "grossPkn": 2000.0, "pkn": 1829.2 } },
            "sources": {
                "cardtrader": { "sold": {
                    "": { "grossPkn": 2000.0, "pkn": 1829.2 },
                    "CLFE": { "grossPkn": 2000.0, "pkn": 1829.2 },
                } },
                "pokoin": { "sold": { "": { "grossPkn": 300.0, "pkn": 300.0, "sales": 4 } } },
            },
        });
        renet(&mut comp, crate::ct_fees::Channel::Direct);
        let rule = crate::ct_fees::rule();
        let direct = rule.net_pkn(2000.0, crate::ct_fees::Channel::Direct).map(price_sources::round2);
        assert_eq!(comp["sources"]["cardtrader"]["sold"][""]["pkn"], json!(direct));
        assert_eq!(comp["sources"]["cardtrader"]["sold"]["CLFE"]["pkn"], json!(direct));
        assert_eq!(comp["sources"]["cardtrader"]["sold"]["CLFE"]["grossPkn"], json!(2000.0), "the gross stays");
        assert_eq!(comp["sources"]["pokoin"]["sold"][""]["pkn"], json!(300.0), "only cardtrader.sold is renetted");
        assert_eq!(comp["ctMatch"]["CLFE"]["pkn"], json!(1878.0));
    }

    #[test]
    fn renet_renets_zero_match_maps_for_sellers_own_channel() {
        let mut comp = json!({
            "ctMatchZero": { "CLFE": { "grossPkn": 2822.0, "pkn": 2581.0 } },
            "ctMatchZeroAll": { "CLFE": { "grossPkn": 2822.0, "pkn": 2581.0 } },
            "ctMatchZeroNormal": { "CLFE": { "grossPkn": 2822.0, "pkn": 2581.0 } },
        });
        let dk_direct = crate::ct_fees::Channel::parse("eu-pre2026-direct@0");
        renet(&mut comp, dk_direct);
        for key in ["ctMatchZero", "ctMatchZeroAll", "ctMatchZeroNormal"] {
            assert_eq!(comp[key]["CLFE"]["pkn"], json!(2680.9), "{key} renetted");
            assert_eq!(
                comp[key]["CLFE"]["grossPkn"],
                json!(2822.0),
                "{key} gross kept"
            );
        }
    }

    /// The full comp of a Pokémon item, built the way `read_prices` builds it,
    /// with every source available.
    #[test]
    fn pokemon_comp_json_shape() {
        use crate::pokoin_sold::PokoinSale;
        use crate::price_sources::{CardmarketFeed, CardmarketOutcome, CtSoldRow, PageSources, TcgFeed, TcgOutcome};
        use std::collections::HashMap;
        let rows = vec![
            CtSoldRow { blueprint_id: 100, condition: "NM".into(), language: "EN".into(), reverse: false, first_edition: false, graded: false, median_pkn: 123.4 },
            CtSoldRow { blueprint_id: 100, condition: "NM".into(), language: "EN".into(), reverse: true, first_edition: false, graded: false, median_pkn: 200.0 },
        ];
        let sales = vec![PokoinSale { card_id: "200".into(), condition: "NM".into(), language: "EN".into(), price_pkn: 300.0 }];
        let cm = CardmarketOutcome::Feed(CardmarketFeed {
            as_of: "2026-11-06".into(),
            products_by_blueprint: HashMap::from([(100, vec![11])]),
            guide_by_product: HashMap::from([(
                11,
                crate::price_sources::GuideRow { day: "2026-11-06".into(), trend: Some(1.23), trend_foil: Some(5.0), low: Some(1.0), ..Default::default() },
            )]),
        });
        let tcg = TcgOutcome::Feed(TcgFeed {
            rows_by_card: HashMap::from([(200, vec![crate::tcgcsv::TcgRow {
                card_id: 200, product_id: 1, category_id: 3, subtype: "Normal".into(),
                market: Some(1.5), low: Some(1.0), mid: Some(1.2), as_of: "2026-11-06".into(),
            }])]),
            rate: 1.0812,
            rate_day: "2026-11-06".into(),
            as_of: "2026-11-06".into(),
        });
        let sources = PageSources {
            game: "pokemon".into(),
            blueprint_by_card: HashMap::from([("200".to_string(), 100)]),
            ct_sold: Some(rows),
            pokoin_sales: Some(&sales),
            cardmarket: cm,
            cm_floors: None,
            tcg,
        };
        let item = parse_items("200:NM:EN")[0].clone();
        let mut comp = json!({
            "pokoinCheapestPkn": 90.0,
            "ctBasis": "pro",
            "cardtraderListed": cardtrader_source(&[], Some("empty")),
        });
        ct_fields(&mut comp, Some(100.0), Some(123.4), crate::ct_fees::Channel::Direct);
        set_ct_matches(&mut comp, &item, crate::ct_fees::Channel::Direct, |m| match m.key().as_str() {
            "" => Some(100.0),
            "CLFE" => Some(123.4),
            _ => None,
        });
        comp["soldMedianGrossPkn"] = json!(price_sources::sold_median_of(sources.ct_sold.as_ref().unwrap(), 100));
        comp["soldMedianPkn"] = json!(comp["soldMedianGrossPkn"].as_f64().and_then(|pkn| crate::ct_fees::rule().net_pkn(pkn, crate::ct_fees::Channel::Direct)));
        price_sources::attach(&mut comp, &item, crate::ct_fees::Channel::Direct, &sources);
        let printed = serde_json::to_string_pretty(&comp).unwrap();
        eprintln!("pokemon comp:\n{printed}");
        assert_eq!(comp["sources"]["cardtrader"]["sold"][""]["grossPkn"], json!(161.7));
        assert_eq!(comp["sources"]["cardtrader"]["sold"]["CLFE"]["grossPkn"], json!(123.4));
        assert_eq!(comp["sources"]["pokoin"]["sold"]["CL"]["sales"], json!(1));
        assert_eq!(comp["sources"]["cardmarket"]["trend"]["F"]["grossPkn"], json!(246.0));
        assert_eq!(comp["sources"]["tcgplayer"]["market"][""]["grossPkn"], json!(277.47));
        assert_eq!(comp["sourceStatus"]["cardtraderSold"], json!("available"));
        assert_eq!(comp["tcgplayerStatus"], json!("available"));
        assert_eq!(comp["tcgplayer"][0]["subtype"], json!("Normal"));
    }

    /// The full comp of a Magic item, built the way `read_game_prices` builds
    /// it (price file + sources).
    #[test]
    fn magic_comp_json_shape() {
        use crate::price_book::{Ask, CtAsks};
        use crate::price_sources::{CardmarketFeed, CardmarketOutcome, CtSoldRow, PageSources, TcgFeed, TcgOutcome};
        use std::collections::HashMap;
        // Riftbound 801148: EN NM 1.20, EN NM foil 6.00 (from the price file test above).
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"PKP3");
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&6u16.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        let rows: [Ask; 2] = [
            Ask { card_id: 801148, variant: 1, cents: 120 },
            Ask { card_id: 801148, variant: 1 + 128, cents: 600 },
        ];
        bytes.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        for row in rows {
            bytes.extend_from_slice(&row.card_id.to_le_bytes());
            bytes.push(7);
            bytes.push(row.variant);
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&row.cents.to_le_bytes());
        }
        let asks = CtAsks::parse(&bytes).unwrap();
        let sold = vec![
            CtSoldRow { blueprint_id: 400574, condition: "NM".into(), language: "EN".into(), reverse: false, first_edition: false, graded: false, median_pkn: 240.0 },
            CtSoldRow { blueprint_id: 400574, condition: "NM".into(), language: "EN".into(), reverse: true, first_edition: false, graded: false, median_pkn: 1200.0 },
        ];
        let cm = CardmarketOutcome::Feed(CardmarketFeed {
            as_of: "2026-11-06".into(),
            products_by_blueprint: HashMap::from([(400574, vec![77, 78])]),
            guide_by_product: HashMap::from([
                (77, crate::price_sources::GuideRow { day: "2026-11-06".into(), trend: Some(0.61), trend_foil: Some(2.5), ..Default::default() }),
                (78, crate::price_sources::GuideRow { day: "2026-11-06".into(), trend: Some(0.9), ..Default::default() }),
            ]),
        });
        let tcg = TcgOutcome::Feed(TcgFeed {
            rows_by_card: HashMap::from([(801148, vec![
                crate::tcgcsv::TcgRow { card_id: 801148, product_id: 9, category_id: 1, subtype: "Normal".into(), market: Some(0.75), low: Some(0.5), mid: Some(0.6), as_of: "2026-11-06".into() },
                crate::tcgcsv::TcgRow { card_id: 801148, product_id: 10, category_id: 1, subtype: "Foil".into(), market: Some(3.0), low: Some(2.5), mid: Some(2.8), as_of: "2026-11-06".into() },
            ])]),
            rate: 1.0812,
            rate_day: "2026-11-06".into(),
            as_of: "2026-11-06".into(),
        });
        let sources = PageSources {
            game: "riftbound".into(),
            blueprint_by_card: HashMap::from([("801148".to_string(), 400574)]),
            ct_sold: Some(sold),
            pokoin_sales: None,
            cardmarket: cm,
            cm_floors: None,
            tcg,
        };
        let item = parse_items("801148:NM:EN:H")[0].clone(); // a foil Magic item
        let comp = game_comp(&item, Some(&asks), Some(30.0), &sources);
        let printed = serde_json::to_string_pretty(&comp).unwrap();
        eprintln!("magic comp:\n{printed}");
        assert_eq!(
            comp["ctMatchedGrossPkn"],
            json!(1172.0),
            "the foil seller ask of the price file (€6.00 buyer total minus €0.14 Safeguard)"
        );
        assert_eq!(comp["soldMedianGrossPkn"], json!(720.0), "median of 240 and 1200");
        assert_eq!(comp["sources"]["cardtrader"]["sold"]["F"]["grossPkn"], json!(1200.0), "foil rows live in `reverse`");
        assert_eq!(comp["sources"]["cardtrader"]["sold"]["CLFE"]["grossPkn"], json!(1200.0));
        assert_eq!(comp["sources"]["cardmarket"]["trend"]["F"]["eur"], json!(2.5), "foil item: the foil value");
        assert_eq!(comp["sources"]["cardmarket"]["trend"][""]["eur"], json!(0.61), "min of what exists over both products");
        assert_eq!(comp["sources"]["tcgplayer"]["market"]["F"]["usd"], json!(3.0), "Foil row for a foil item");
        assert_eq!(comp["sources"]["tcgplayer"]["market"][""]["usd"], json!(0.75));
        assert_eq!(comp["sourceStatus"]["pokoinSold"], json!("unavailable"), "no sales feed threaded");
        assert_eq!(comp["tcgplayer"].as_array().unwrap().len(), 2, "the raw quotes array");
    }

    #[test]
    fn parse_items_reads_optional_fifth_game_segment_without_changing_key() {
        let items = parse_items("716646:NM:EN::pokemon,801148:NM:EN:H:riftbound,100:SP:IT:R");
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].game.as_deref(), Some("pokemon"));
        assert_eq!(items[1].game.as_deref(), Some("riftbound"));
        assert_eq!(items[2].game, None);
        assert_eq!(price_check_key(&items[0]), "716646:NM:EN:");
        assert_eq!(price_check_key(&items[1]), "801148:NM:EN:H");
        assert_eq!(price_check_key(&items[2]), "100:SP:IT:R");
    }
}
