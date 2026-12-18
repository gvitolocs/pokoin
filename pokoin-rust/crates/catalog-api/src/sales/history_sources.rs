//! The extra sources of `GET /api/marketplace-card-price-history`: the Cardmarket
//! price guide and the EUR→USD rates that put the TCGplayer USD quotes on the
//! same PKN scale. Every block degrades alone, so the SQL lives here and the
//! handlers pass their rows to the pure builders below.

use std::collections::HashMap;
use std::future::Future;

use pokoin_api_common::pg::{self, Bind};
use serde_json::{json, Map, Value};
use sqlx::PgPool;

use crate::shared::js;
use crate::shared::table_presence::{self, Presence};

/// PKN per euro, the same 200 the token's reference price uses
/// (`reads::blueprint_price::PKN_USD_REFERENCE_PRICE` is `1 / 200` USD).
pub const PKN_PER_EUR: f64 = 200.0;

/// The Cardmarket products of one blueprint. `card_market_ids` is a jsonb array
/// of numeric strings, so anything that is not an array reads as no products.
pub const CM_PRODUCT_IDS_SQL: &str = "select cm.id as id_product \
     from public.cardtrader_pokemon_blueprints b \
     cross join lateral jsonb_array_elements_text(\
         case when jsonb_typeof(b.card_market_ids) = 'array' \
              then b.card_market_ids else '[]'::jsonb end\
       ) cm(id) \
     where b.id = $1::bigint";

/// Games whose daily Cardmarket price guide is loaded into
/// `pokoin_marketplace.cardmarket_price_guide` (mirrors `cardmarket-catalog/src/guides.rs`).
pub const CM_GUIDE_GAMES: &[&str] = &[
    "pokemon",
    "magic",
    "yugioh",
    "flesh_and_blood",
    "digimon",
    "dragon_ball_super",
    "vanguard",
    "one_piece",
    "lorcana",
    "star_wars",
    "riftbound",
    "cyberpunk",
    "gundam",
    "sorcery",
    "final_fantasy",
    "star_wars_destiny",
    "weiss_schwarz",
    "force_of_will",
    "world_of_warcraft",
    "battle_spirits_saga",
    "my_little_pony",
    "the_spoils",
];

/// Each price-guide run day of the range carrying every product's newest guide
/// row at or before it. `cardmarket_price_guide` is change-only, so the carried
/// row can predate `from`; a product with no such row yields no day.
pub const CM_GUIDE_HISTORY_SQL: &str = "select r.day::text as day, p.id_product::text as product_id, \
     g.guide_day::text as guide_day, \
     g.trend::float8 as trend, g.low::float8 as low, g.avg1::float8 as avg1, \
     g.avg7::float8 as avg7, g.avg30::float8 as avg30, \
     g.trend_foil::float8 as trend_foil, g.low_foil::float8 as low_foil, \
     g.avg1_foil::float8 as avg1_foil, g.avg7_foil::float8 as avg7_foil, g.avg30_foil::float8 as avg30_foil \
   from public.cardmarket_price_guide_runs r \
   cross join unnest($1::bigint[]) p(id_product) \
   cross join lateral ( \
     select guide.day as guide_day, guide.trend, guide.low, guide.avg1, guide.avg7, guide.avg30, \
            guide.trend_foil, guide.low_foil, guide.avg1_foil, guide.avg7_foil, guide.avg30_foil \
     from public.cardmarket_price_guide guide \
     where guide.game = $4 and guide.id_product = p.id_product and guide.day <= r.day \
     order by guide.day desc limit 1 \
   ) g \
   where r.game = $4 and r.day between $2::date and $3::date \
   order by p.id_product, r.day";

/// The Cardmarket guide tables living in `pokoin_marketplace`.
pub const CM_GUIDE_TABLES: [&str; 2] = [
    "public.cardmarket_price_guide_runs",
    "public.cardmarket_price_guide",
];

/// The table holding `card_market_ids` on a game's database, or `None` when
/// Cardmarket has no price guide for that game.
pub fn cm_blueprint_table(game: &str) -> Option<String> {
    if !CM_GUIDE_GAMES.contains(&game) {
        return None;
    }
    if game == "pokemon" {
        return Some("public.cardtrader_pokemon_blueprints".into());
    }
    let table =
        if pokoin_api_common::game::ingest_game_config(game).is_some_and(|g| g.cardmarket_only) {
            "cardmarket_products"
        } else {
            "cardtrader_blueprints"
        };
    Some(format!("marketplace_{game}.{table}"))
}

/// The stored EUR→USD rates up to the end of the range, oldest first.
pub const FX_RATES_SQL: &str =
    "select day::text as day, rate::float8 as rate from public.fx_rates_daily \
     where base = 'EUR' and quote = 'USD' and day <= $1::date order by day";

/// The table of `FX_RATES_SQL`, which only the Pokémon database has.
pub const FX_TABLE: &str = "public.fx_rates_daily";

/// The tables `CM_PRODUCT_IDS_SQL` and `CM_GUIDE_HISTORY_SQL` read, none of
/// which a satellite game's database has.
pub const CARDMARKET_TABLES: [&str; 3] = [
    "public.cardtrader_pokemon_blueprints",
    "public.cardmarket_price_guide_runs",
    "public.cardmarket_price_guide",
];

/// `YYYY-MM-DD` of a day cell (a `date` without the `::text` cast still arrives
/// as the node-pg timestamp string).
fn day_of(value: Option<&Value>) -> String {
    js::string_or_empty(value).chars().take(10).collect()
}

/// A numeric cell as `f64`; `None` for null, absent or non-finite (`0` is `0`).
fn number_of(value: Option<&Value>) -> Option<f64> {
    let value = value.filter(|value| !value.is_null())?;
    let number = js::number(Some(value));
    if number.is_finite() {
        Some(number)
    } else {
        None
    }
}

/// `Math.round(x * 100) / 100`; `None` when the value is not finite.
fn round2(value: f64) -> Option<f64> {
    let rounded = (value * 100.0).round() / 100.0;
    if rounded.is_finite() {
        Some(rounded)
    } else {
        None
    }
}

/// The PKN of an EUR price (`trend × 200`); `None` for null, non-finite or ≤ 0.
pub fn pkn_of_eur(eur: Option<f64>) -> Option<f64> {
    round2(eur.filter(|eur| eur.is_finite() && eur > &0.0)? * PKN_PER_EUR)
}

/// The PKN of a USD price on an EUR→USD rate (`usd / rate × 200`); `None` for a
/// null or ≤ 0 price, or a missing/non-positive rate.
pub fn pkn_of_usd(usd: Option<f64>, rate: Option<f64>) -> Option<f64> {
    let usd = usd.filter(|usd| usd.is_finite() && usd > &0.0)?;
    let rate = rate.filter(|rate| rate.is_finite() && rate > &0.0)?;
    round2(usd / rate * PKN_PER_EUR)
}

/// The PKN of an amount in euro cents — the unit `cardmarket_offer_daily.min_cents`
/// stores — as a whole number, because `PKN_PER_EUR` cents per cent is exactly 2
/// and a price is never quoted in fractions of a PKN. `None` for a null,
/// non-finite or ≤ 0 cent amount.
pub fn pkn_of_cents(cents: Option<f64>) -> Option<f64> {
    let cents = cents.filter(|cents| cents.is_finite() && cents > &0.0)?;
    Some((cents * 2.0).round())
}

fn pkn_json(pkn: Option<f64>) -> Value {
    pkn.map(pg::js_number).unwrap_or(Value::Null)
}

/// One stored EUR→USD rate.
#[derive(Clone, Debug, PartialEq)]
pub struct FxRate {
    pub day: String,
    pub rate: f64,
}

/// A rate chosen for an entry day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChosenRate {
    pub rate: f64,
    /// The entry is older than the first stored rate, so the oldest rate stands in.
    pub approx: bool,
}

/// The EUR→USD rates behind the PKN scale, oldest first.
#[derive(Clone, Debug, Default)]
pub struct FxRates {
    rates: Vec<FxRate>,
}

impl FxRates {
    /// The rates of `FX_RATES_SQL` rows; unreadable days and rates drop out, so a
    /// missing table or an empty result is simply "no rates".
    pub fn from_rows(rows: &[Value]) -> FxRates {
        let mut rates = Vec::new();
        for row in rows {
            let day = day_of(row.get("day"));
            let Some(rate) = number_of(row.get("rate")).filter(|rate| *rate > 0.0) else {
                continue;
            };
            if !day.is_empty() {
                rates.push(FxRate { day, rate });
            }
        }
        FxRates { rates }
    }

    /// The newest rate with `day <=` the asked day; the first stored rate (marked
    /// `approx`) for a day that predates the stored history; `None` without rates.
    pub fn rate_for(&self, day: &str) -> Option<ChosenRate> {
        let first = self.rates.first()?;
        let newest = self.rates.iter().rfind(|rate| rate.day.as_str() <= day);
        match newest {
            Some(rate) => Some(ChosenRate {
                rate: rate.rate,
                approx: false,
            }),
            None => Some(ChosenRate {
                rate: first.rate,
                approx: true,
            }),
        }
    }
}

/// The top-level `fx` block; `null` when no rate was stored.
pub fn fx_json(rates: &FxRates) -> Value {
    let (Some(first), Some(last)) = (rates.rates.first(), rates.rates.last()) else {
        return Value::Null;
    };
    json!({ "base": "EUR", "quote": "USD", "firstDay": first.day, "lastDay": last.day })
}

/// Add `marketPkn` to one TCGplayer day entry, plus `"fxApprox": true` when the
/// entry predates the first stored rate. `marketPkn` is `null` without a usable
/// price or without any rate.
pub fn add_market_pkn(entry: &mut Value, market_price: Option<&Value>, day: &str, rates: &FxRates) {
    let Some(object) = entry.as_object_mut() else {
        return;
    };
    let chosen = rates.rate_for(day);
    let pkn = pkn_of_usd(number_of(market_price), chosen.map(|rate| rate.rate));
    object.insert("marketPkn".to_owned(), pkn_json(pkn));
    if pkn.is_some() && chosen.is_some_and(|rate| rate.approx) {
        object.insert("fxApprox".to_owned(), json!(true));
    }
}

/// One carried guide row of a product, in the shape the desk plots.
fn guide_day_entry(row: &Value) -> Value {
    json!({
        "day": day_of(row.get("day")),
        "guideDay": day_of(row.get("guide_day")),
        "trend": row["trend"], "low": row["low"], "avg1": row["avg1"], "avg7": row["avg7"], "avg30": row["avg30"],
        "trendFoil": row["trend_foil"], "lowFoil": row["low_foil"], "avg1Foil": row["avg1_foil"],
        "avg7Foil": row["avg7_foil"], "avg30Foil": row["avg30_foil"],
        "trendPkn": pkn_json(pkn_of_eur(number_of(row.get("trend")))),
        "trendFoilPkn": pkn_json(pkn_of_eur(number_of(row.get("trend_foil")))),
    })
}

/// The `cardmarket` block: the guide days grouped per product, in row order.
/// `status` overrides the derived one (a failed query is `unavailable`).
pub fn cardmarket_source(rows: &[Value], status: Option<&str>) -> Value {
    let mut order: Vec<String> = Vec::new();
    let mut by: HashMap<String, Vec<Value>> = HashMap::new();
    for row in rows {
        let product = js::string_or_empty(row.get("product_id"));
        let entry = by.entry(product.clone()).or_insert_with(|| {
            order.push(product.clone());
            Vec::new()
        });
        entry.push(guide_day_entry(row));
    }
    json!({
        "source": "cardmarket_price_guide", "currency": "EUR", "metric": "trend",
        "status": status.unwrap_or(if rows.is_empty() { "empty" } else { "available" }),
        "conditionSpecific": false, "languageSpecific": false,
        "products": order.into_iter().filter_map(|product| by.remove(&product).map(|days| json!({ "productId": product, "days": days }))).collect::<Vec<_>>(),
    })
}

/// The `cardmarket` block of a game whose price guide we do not load.
pub fn unsupported_cardmarket() -> Value {
    json!({ "source": "cardmarket_price_guide", "status": "unsupported_game", "currency": "EUR", "metric": "trend", "products": [] })
}

/// The card's Cardmarket products, in `card_market_ids` order.
pub async fn cm_product_ids(pool: &PgPool, ct_id: &str) -> Result<Vec<i64>, sqlx::Error> {
    let rows = pg::pool_rows(pool, CM_PRODUCT_IDS_SQL, &[Bind::Text(ct_id.to_owned())]).await?;
    let mut products: Vec<i64> = Vec::new();
    for row in &rows {
        if let Some(id) = js::string_or_empty(row.get("id_product"))
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
        {
            if !products.contains(&id) {
                products.push(id);
            }
        }
    }
    Ok(products)
}

/// The card's Cardmarket products on any game's database, in `card_market_ids` order.
pub async fn cm_product_ids_for_table(
    pool: &PgPool,
    table: &str,
    ct_id: &str,
) -> Result<Vec<i64>, sqlx::Error> {
    let sql = format!(
        "select cm.id as id_product \
         from {table} b \
         cross join lateral jsonb_array_elements_text(\
             case when jsonb_typeof(b.card_market_ids) = 'array' \
                  then b.card_market_ids else '[]'::jsonb end\
           ) cm(id) \
         where b.id = $1::bigint"
    );
    let rows = pg::pool_rows(pool, &sql, &[Bind::Text(ct_id.to_owned())]).await?;
    let mut products: Vec<i64> = Vec::new();
    for row in &rows {
        if let Some(id) = js::string_or_empty(row.get("id_product"))
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
        {
            if !products.contains(&id) {
                products.push(id);
            }
        }
    }
    Ok(products)
}

/// The guide rows carried onto every run day of the range for `game`.
pub async fn cm_guide_rows(
    pool: &PgPool,
    game: &str,
    products: &[i64],
    from: &str,
    to: &str,
) -> Result<Vec<Value>, sqlx::Error> {
    if products.is_empty() {
        return Ok(Vec::new());
    }
    pg::pool_rows(
        pool,
        CM_GUIDE_HISTORY_SQL,
        &[
            Bind::BigIntArray(products.to_vec()),
            Bind::Text(from.to_owned()),
            Bind::Text(to.to_owned()),
            Bind::Text(game.to_owned()),
        ],
    )
    .await
}

/// The `cardmarket` block of one blueprint: its products from `game_pool`, then
/// the guide rows carried onto the run days from `guide_pool` (`pokoin_marketplace`).
async fn cardmarket_block(
    game_pool: &PgPool,
    guide_pool: &PgPool,
    game: &str,
    blueprint_table: &str,
    ct_id: &str,
    from: &str,
    to: &str,
) -> Value {
    let products = match cm_product_ids_for_table(game_pool, blueprint_table, ct_id).await {
        Ok(products) => products,
        Err(error) => return failed_cardmarket(&error),
    };
    match cm_guide_rows(guide_pool, game, &products, from, to).await {
        Ok(rows) => cardmarket_source(&rows, None),
        Err(error) => failed_cardmarket(&error),
    }
}

/// The `cardmarket` block with the probe already answered. `read` runs the two
/// Cardmarket queries and is reached only when `presence` says their tables are
/// there, so a database without them answers `empty` and logs no Postgres error
/// (PH-02).
pub async fn cardmarket_leg<R, Fut>(presence: Presence, read: R) -> Value
where
    R: FnOnce() -> Fut,
    Fut: Future<Output = Value>,
{
    table_presence::guarded(
        presence,
        read,
        || cardmarket_source(&[], None),
        || cardmarket_source(&[], Some("unavailable")),
    )
    .await
}

/// The `cardmarket` block of the response across all 22 Cardmarket guide games.
/// `game_pool` holds the game's blueprint `card_market_ids`; `guide_pool` is
/// `pokoin_marketplace` where `cardmarket_price_guide` and its runs table live.
pub async fn cardmarket_history(
    game_pool: &PgPool,
    guide_pool: &PgPool,
    game: &str,
    ct_id: Option<&str>,
    from: &str,
    to: &str,
) -> Value {
    let Some(blueprint_table) = cm_blueprint_table(game) else {
        return unsupported_cardmarket();
    };
    let Some(ct_id) = ct_id.filter(|ct_id| !ct_id.is_empty()) else {
        return cardmarket_source(&[], None);
    };
    let (bp_present, guide_present) = tokio::join!(
        table_presence::presence(game_pool, &blueprint_table),
        table_presence::presence_all(guide_pool, &CM_GUIDE_TABLES),
    );
    let presence = match (bp_present, guide_present) {
        (Presence::Present, Presence::Present) => Presence::Present,
        (Presence::Missing, _) | (_, Presence::Missing) => Presence::Missing,
        _ => Presence::ProbeFailed,
    };
    cardmarket_leg(presence, || {
        cardmarket_block(
            game_pool,
            guide_pool,
            game,
            &blueprint_table,
            ct_id,
            from,
            to,
        )
    })
    .await
}

/// The cheapest offer of every condition floor of one Cardmarket product and one
/// language, per day. Every value is a bind. `condition <> '*'` because that row
/// is Cardmarket's own aggregate over the floors rather than a floor the graph
/// can plot; `finish` and `first_edition` keep the exact and the `'*'` rows so
/// that a day whose facet page was not asked can still be answered by its
/// aggregate row, which [`facet_or_star`] then prefers to use only as a fallback.
pub const CM_OFFER_HISTORY_SQL: &str = "select o.day::text as day, o.condition, o.seller_type, \
       o.min_cents::float8 as min_cents, o.asked, o.finish, o.first_edition \
   from public.cardmarket_offer_daily o \
   where o.cm_product_id = $1::bigint \
     and o.language = $2 \
     and o.condition <> '*' \
     and (o.finish = $3 or o.finish = '*') \
     and (o.first_edition = $4 or o.first_edition = '*') \
     and o.day between $5::date and $6::date \
   order by o.condition, o.day, o.min_cents, o.seller_type";

/// The table of `CM_OFFER_HISTORY_SQL`.
pub const CM_OFFER_TABLE: &str = "public.cardmarket_offer_daily";

/// The tables this leg reads: the blueprints that turn a card into a Cardmarket
/// product and the daily offer table itself. Neither exists on a satellite game's
/// database, and the offer table is not migrated on production yet — the probe
/// then answers this leg `empty` without a query (PH-02).
pub const CM_OFFER_TABLES: [&str; 2] = ["public.cardtrader_pokemon_blueprints", CM_OFFER_TABLE];

/// The condition floors of the answer, in the order the graph lists them. `Poor`
/// is Cardmarket's own spelling; `'*'` is its aggregate over the floors and is
/// never a series of its own.
pub const CM_OFFER_FLOORS: [&str; 5] = ["NM", "SP", "MP", "PL", "Poor"];

/// The language keys `cardmarket_offer_daily` stores, `'*'` included: every
/// language of the product in one line.
pub const CM_OFFER_LANGUAGES: [&str; 14] = [
    "EN", "FR", "DE", "ES", "IT", "ZH", "JP", "PT", "RU", "KO", "ZHT", "NL", "PL", "*",
];

/// The default facet of the leg: near mint, English.
pub const CM_OFFER_DEFAULT_CONDITION: &str = "NM";
pub const CM_OFFER_DEFAULT_LANGUAGE: &str = "EN";

/// The printing the daily table is read for: Cardmarket's language plus the two
/// flags that say which rows of that language are this card. They always travel
/// together — a request has one of them, and the block it answers names them
/// back — so they are one argument rather than three.
#[derive(Debug, Clone, Copy)]
pub struct CmOfferPrinting<'a> {
    pub language: &'a str,
    pub finish: &'a str,
    pub first_edition: &'a str,
}

/// `value` as one of the floors, case-insensitively, or `None`; an empty asked
/// value is the default floor, because the desk's "Any condition" is no filter.
pub fn cm_offer_condition(value: Option<&str>) -> Option<&'static str> {
    let value = value.map(str::trim).unwrap_or("");
    if value.is_empty() {
        return Some(CM_OFFER_DEFAULT_CONDITION);
    }
    CM_OFFER_FLOORS
        .iter()
        .find(|floor| floor.eq_ignore_ascii_case(value))
        .copied()
}

/// `value` as one of the stored language keys, case-insensitively, or `None`.
pub fn cm_offer_language(value: Option<&str>) -> Option<&'static str> {
    let value = value.map(str::trim).unwrap_or("");
    if value.is_empty() {
        return Some(CM_OFFER_DEFAULT_LANGUAGE);
    }
    CM_OFFER_LANGUAGES
        .iter()
        .find(|key| key.eq_ignore_ascii_case(value))
        .copied()
}

/// One `CM_OFFER_HISTORY_SQL` row: the cheapest offer of one seller type of one
/// floor on one day, under one facet.
#[derive(Clone, Debug, PartialEq)]
pub struct OfferRow {
    pub day: String,
    pub condition: String,
    pub seller_type: String,
    /// The offer price in euro cents; `None` when the cell is not readable, which
    /// [`cm_offer_series`] leaves out rather than plotting as a price of zero.
    pub min_cents: Option<f64>,
    /// Whether the day's facet page was asked for, as the loader recorded it.
    pub asked: bool,
    pub finish: String,
    pub first_edition: String,
}

impl OfferRow {
    /// The row of `CM_OFFER_HISTORY_SQL`; a day that is not a day, a floor that
    /// is not a floor and an absent seller type are not offers at all.
    fn from_row(row: &Value) -> Option<OfferRow> {
        let day = day_of(row.get("day"));
        let condition = js::string_or_empty(row.get("condition"));
        if day.is_empty() || condition.is_empty() {
            return None;
        }
        Some(OfferRow {
            day,
            condition,
            seller_type: js::string_or_empty(row.get("seller_type")),
            min_cents: number_of(row.get("min_cents")),
            asked: row.get("asked").and_then(Value::as_bool).unwrap_or(false),
            finish: js::string_or_empty(row.get("finish")),
            first_edition: js::string_or_empty(row.get("first_edition")),
        })
    }
}

/// The rows of one day that answer the asked facet value: those naming it
/// exactly, and only when the day carries no such row the `'*'` aggregate the
/// loader writes for a day whose facet page was not fetched. Asking `'*'` is
/// asking the aggregate, so then every row of the day counts.
fn facet_rows<'a>(
    rows: &[&'a OfferRow],
    asked: &str,
    cell: impl Fn(&OfferRow) -> &str,
) -> Vec<&'a OfferRow> {
    if asked == "*" {
        return rows.to_vec();
    }
    let exact: Vec<&'a OfferRow> = rows
        .iter()
        .copied()
        .filter(|row| cell(row) == asked)
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    rows.iter()
        .copied()
        .filter(|row| cell(row) == "*")
        .collect()
}

/// The place in [`CM_OFFER_FLOORS`] of a row's condition; `None` for anything
/// else, which is not a floor the graph has a line for.
fn cm_offer_floor_index(condition: &str) -> Option<usize> {
    CM_OFFER_FLOORS.iter().position(|floor| *floor == condition)
}

/// Price first, its seller type inside it; a row whose cents cannot be read
/// stands last, so it never wins a day it cannot price.
fn by_offer_price(a: &OfferRow, b: &OfferRow) -> std::cmp::Ordering {
    a.min_cents
        .unwrap_or(f64::MAX)
        .partial_cmp(&b.min_cents.unwrap_or(f64::MAX))
        .unwrap_or(std::cmp::Ordering::Equal)
        .then_with(|| a.seller_type.cmp(&b.seller_type))
}

/// The series of the answer, one per floor that has a day, in
/// [`CM_OFFER_FLOORS`] order. Every floor's days are oldest first and each day
/// carries the cheapest offer across the seller types of the facet asked:
/// `finish` and `first_edition`, each falling back to that day's `'*'` row only
/// when the day has no row naming the asked value.
pub fn cm_offer_series(rows: &[Value], finish: &str, first_edition: &str) -> Vec<Value> {
    let owned: Vec<OfferRow> = rows
        .iter()
        .filter_map(OfferRow::from_row)
        .filter(|row| cm_offer_floor_index(&row.condition).is_some())
        .collect();
    let mut parsed: Vec<&OfferRow> = owned.iter().collect();
    parsed.sort_by(|a, b| {
        cm_offer_floor_index(&a.condition)
            .cmp(&cm_offer_floor_index(&b.condition))
            .then_with(|| a.day.cmp(&b.day))
            .then_with(|| by_offer_price(a, b))
    });
    CM_OFFER_FLOORS
        .iter()
        .enumerate()
        .filter_map(|(index, floor)| {
            let cells: Vec<&OfferRow> = parsed
                .iter()
                .copied()
                .filter(|row| cm_offer_floor_index(&row.condition) == Some(index))
                .collect();
            let mut days: Vec<Value> = Vec::new();
            let mut next = 0usize;
            while next < cells.len() {
                let day = cells[next].day.as_str();
                let mut end = next;
                while end < cells.len() && cells[end].day == day {
                    end += 1;
                }
                let cell = &cells[next..end];
                next = end;
                let asked = facet_rows(
                    &facet_rows(cell, finish, |row| row.finish.as_str()),
                    first_edition,
                    |row| row.first_edition.as_str(),
                );
                let Some(offer) = asked.first() else {
                    continue;
                };
                let Some(pkn) = pkn_of_cents(offer.min_cents) else {
                    continue;
                };
                days.push(json!({
                    "day": day,
                    "lowestPkn": pkn_json(Some(pkn)),
                    "sellerType": offer.seller_type,
                    "asked": offer.asked,
                }));
            }
            if days.is_empty() {
                return None;
            }
            Some(json!({ "condition": floor, "days": days }))
        })
        .collect()
}

/// The `cardmarketOffers` block: the floors of the product in `product` that the
/// daily table has offers for. `status` overrides the derived one (a failed query
/// is `unavailable`).
pub fn cardmarket_offers_source(
    rows: &[Value],
    status: Option<&str>,
    product: Option<i64>,
    language: &str,
    finish: &str,
    first_edition: &str,
) -> Value {
    json!({
        "source": "cardmarket_offers", "currency": "PKN", "metric": "lowestOffer",
        "status": status.unwrap_or(if rows.is_empty() { "empty" } else { "available" }),
        "idProduct": product, "language": language,
        "finish": finish, "firstEdition": first_edition, "conditionIsFloor": true,
        "series": cm_offer_series(rows, finish, first_edition),
    })
}

/// The `cardmarketOffers` block of a game whose offers we do not collect.
pub fn unsupported_cardmarket_offers(language: &str) -> Value {
    json!({
        "source": "cardmarket_offers", "status": "unsupported_game", "currency": "PKN",
        "metric": "lowestOffer", "idProduct": Value::Null, "language": language,
        "conditionIsFloor": true, "series": [],
    })
}

/// The offer rows of one product, language and facet of the range.
pub async fn cm_offer_rows(
    pool: &PgPool,
    product: i64,
    language: &str,
    finish: &str,
    first_edition: &str,
    from: &str,
    to: &str,
) -> Result<Vec<Value>, sqlx::Error> {
    pg::pool_rows(
        pool,
        CM_OFFER_HISTORY_SQL,
        &[
            Bind::Int(product),
            Bind::Text(language.to_owned()),
            Bind::Text(finish.to_owned()),
            Bind::Text(first_edition.to_owned()),
            Bind::Text(from.to_owned()),
            Bind::Text(to.to_owned()),
        ],
    )
    .await
}

fn failed_cardmarket_offers(error: &sqlx::Error, language: &str) -> Value {
    warn_query(CM_OFFER_TABLE, error);
    cardmarket_offers_source(&[], Some("unavailable"), None, language, "", "")
}

/// The `cardmarketOffers` block of one blueprint: its first product, then
/// `CM_OFFER_HISTORY_SQL`. A failure of either query fails this block alone.
async fn cardmarket_offers_block(
    pool: &PgPool,
    ct_id: &str,
    from: &str,
    to: &str,
    language: &str,
    finish: &str,
    first_edition: &str,
) -> Value {
    let products = match cm_product_ids(pool, ct_id).await {
        Ok(products) => products,
        Err(error) => return failed_cardmarket_offers(&error, language),
    };
    let Some(product) = products.first().copied() else {
        return cardmarket_offers_source(&[], None, None, language, finish, first_edition);
    };
    match cm_offer_rows(pool, product, language, finish, first_edition, from, to).await {
        Ok(rows) => {
            cardmarket_offers_source(&rows, None, Some(product), language, finish, first_edition)
        }
        Err(error) => failed_cardmarket_offers(&error, language),
    }
}

/// The `cardmarketOffers` block with the probe already answered. `read` runs the
/// two queries and is reached only when `presence` says their tables are there,
/// so a database without the daily table answers `empty` and logs no Postgres
/// error (PH-02).
pub async fn cardmarket_offers_leg<R, Fut>(presence: Presence, read: R) -> Value
where
    R: FnOnce() -> Fut,
    Fut: Future<Output = Value>,
{
    table_presence::guarded(
        presence,
        read,
        || cardmarket_offers_source(&[], None, None, CM_OFFER_DEFAULT_LANGUAGE, "", ""),
        || {
            cardmarket_offers_source(
                &[],
                Some("unavailable"),
                None,
                CM_OFFER_DEFAULT_LANGUAGE,
                "",
                "",
            )
        },
    )
    .await
}

/// The `cardmarketOffers` block of the response. Only Pokémon has collected
/// offers; every other game is the stub without a query, a card without a
/// blueprint is `empty` without one, and a database without the daily table is
/// `empty` from the probe without one either.
pub async fn cardmarket_offers_history(
    pool: &PgPool,
    game: &str,
    ct_id: Option<&str>,
    from: &str,
    to: &str,
    printing: CmOfferPrinting<'_>,
) -> Value {
    let CmOfferPrinting {
        language,
        finish,
        first_edition,
    } = printing;
    if game != "pokemon" {
        return unsupported_cardmarket_offers(language);
    }
    let Some(ct_id) = ct_id.filter(|ct_id| !ct_id.is_empty()) else {
        return cardmarket_offers_source(&[], None, None, language, finish, first_edition);
    };
    let presence = table_presence::presence_all(pool, &CM_OFFER_TABLES).await;
    cardmarket_offers_leg(presence, || {
        cardmarket_offers_block(pool, ct_id, from, to, language, finish, first_edition)
    })
    .await
}

/// The graph day of the offers leg: the plotted price of the day alone, as the
/// brief shapes it. Nothing without a PKN price.
fn cm_offer_graph_day(day: &Value) -> Option<Value> {
    let price = day.get("lowestPkn").filter(|price| !price.is_null())?;
    Some(json!({ "day": day_of(day.get("day")), "lowestPkn": price }))
}

/// The grade words the desk's condition chip holds — `CONDITIONS` without its
/// "Any condition" row (`market/src/card-desk.js:16`) — in the spelling the desk
/// stores them in. `Poor` is a grade of its own, not a code, and both spellings
/// are accepted on the way in.
pub const PK_CONDITIONS: [&str; 5] = ["NM", "SP", "MP", "PL", "Poor"];

/// The language codes the desk lists its cards in — `LIST_LANGS`
/// (`market/src/card-desk.js:25`). It is wider than the Cardmarket facet: Pokoin
/// sells in every one of these, so every one filters a Pokoin line.
pub const PK_LANGUAGES: [&str; 16] = [
    "EN", "IT", "FR", "DE", "ES", "JP", "PT", "NL", "PL", "RU", "KO", "ZH", "ZHT", "ID", "TH", "VI",
];

/// `value` as one of the desk's grades, case-insensitively; `None` for a word no
/// chip holds.
pub fn pk_condition(value: &str) -> Option<&'static str> {
    PK_CONDITIONS
        .iter()
        .find(|grade| grade.eq_ignore_ascii_case(value.trim()))
        .copied()
}

/// `value` as one of the desk's language codes, case-insensitively; `None` for a
/// code no chip holds.
pub fn pk_language(value: &str) -> Option<&'static str> {
    PK_LANGUAGES
        .iter()
        .find(|code| code.eq_ignore_ascii_case(value.trim()))
        .copied()
}

/// The selection the `pokoin` line is read for: the desk's own chips, and whether
/// it sells a reverse copy. A part that is `None` filters nothing, and `reverse`
/// is the desk's chip — on filters to reverse listings, off says every finish,
/// because a plain pick of the desk is every listing of that grade and language.
///
/// The default is the ask of today: no part selected, so the line is the cheapest
/// live listing of the card in any grade and any language.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PokoinFacet {
    pub condition: Option<String>,
    pub language: Option<String>,
    pub reverse: bool,
}

impl PokoinFacet {
    /// The desk named no part of the selection: the leg answers as it always did.
    pub fn any() -> Self {
        Self::default()
    }

    /// Whether at least one part filters, which is what makes the line faceted and
    /// what makes `reverse` a filter rather than a word about the ask.
    pub fn is_asked(&self) -> bool {
        self.condition.is_some() || self.language.is_some() || self.reverse
    }
}

/// `CONDITION_TONE` (`market/src/listing-meta.js:4`): every grade word the desk
/// recognizes, in the key spelling of `conditionKey`, and the tone it stands for.
const CONDITION_TONE: [(&str, &str); 26] = [
    ("NM", "nm"),
    ("M", "nm"),
    ("MINT", "nm"),
    ("NEARMINT", "nm"),
    ("NEAR MINT", "nm"),
    ("EX", "ex"),
    ("EXCELLENT", "ex"),
    ("SP", "sp"),
    ("LP", "sp"),
    ("SLIGHTLYPLAYED", "sp"),
    ("SLIGHTLY PLAYED", "sp"),
    ("LIGHTLYPLAYED", "sp"),
    ("LIGHTLY PLAYED", "sp"),
    ("MP", "mp"),
    ("MODERATELYPLAYED", "mp"),
    ("MODERATELY PLAYED", "mp"),
    ("PL", "pl"),
    ("PLAYED", "pl"),
    ("HP", "pl"),
    ("HEAVILYPLAYED", "pl"),
    ("HEAVILY PLAYED", "pl"),
    ("PO", "poor"),
    ("POOR", "poor"),
    ("D", "poor"),
    ("DMG", "poor"),
    ("DAMAGED", "poor"),
];

/// `conditionKey` (`market/src/listing-meta.js:163`): the word with every run of
/// non-letters turned into one space, trimmed and uppercased.
fn condition_key(raw: &str) -> String {
    let mut key = String::new();
    let mut gap = false;
    for letter in raw.chars() {
        if !letter.is_ascii_alphanumeric() {
            gap = true;
            continue;
        }
        if gap && !key.is_empty() {
            key.push(' ');
        }
        gap = false;
        key.push(letter.to_ascii_uppercase());
    }
    key
}

/// `conditionTone` (`market/src/listing-meta.js:170`): the whole word, then the
/// same without its space, then only its first word.
fn condition_tone(raw: &str) -> Option<&'static str> {
    let key = condition_key(raw);
    if key.is_empty() {
        return None;
    }
    let compact = key.replace(' ', "");
    let first = key.split(' ').next().unwrap_or("");
    CONDITION_TONE
        .iter()
        .find(|(word, _)| *word == key)
        .or_else(|| CONDITION_TONE.iter().find(|(word, _)| *word == compact))
        .or_else(|| CONDITION_TONE.iter().find(|(word, _)| *word == first))
        .map(|(_, tone)| *tone)
}

/// `conditionShort` (`market/src/listing-meta.js:178`): the tone's letter, or the
/// word itself when no tone claims it, or Near Mint when nothing was said.
fn condition_short(raw: &str) -> &str {
    let text = raw.trim();
    match condition_tone(text) {
        Some("nm") => "NM",
        Some("ex") => "EX",
        Some("sp") => "SP",
        Some("mp") => "MP",
        Some("pl") => "PL",
        Some("poor") => "PO",
        _ if text.is_empty() => "NM",
        _ => text,
    }
}

/// A stored listing condition as the desk's chip sees it: `moodCondition`
/// (`market/src/card-desk.js:159`). Poor is the one word it spells out, and a
/// grade the desk does not list — `EX`, `Like New`, nothing at all — is Near Mint,
/// because Near Mint is the row the desk prices it as.
pub fn desk_condition(raw: &str) -> &'static str {
    let short = condition_short(raw);
    if short == "PO" {
        return "Poor";
    }
    PK_CONDITIONS
        .iter()
        .copied()
        .find(|grade| *grade == short)
        .unwrap_or("NM")
}

/// A stored listing language as the desk's chip sees it: `offerLanguage`
/// (`market/src/card-desk.js:166`) — uppercased, with the spellings a listing row
/// carries folded onto the code a chip holds. `None` when the row names none: the
/// desk then reads the printing's nationality, which this read cannot see, so a
/// language-less row is an unknown facet rather than a claim of English.
pub fn desk_language(raw: &str) -> Option<String> {
    let code = raw.trim().to_uppercase();
    match code.as_str() {
        "" => None,
        "JA" | "JPN" => Some("JP".to_owned()),
        "CN" | "ZHS" => Some("ZH".to_owned()),
        "TW" => Some("ZHT".to_owned()),
        other => Some(other.to_owned()),
    }
}

/// The listing events that decide the `pokoin` line of one card: the last change
/// of every listing before the start of the range — the state its first day
/// begins in — and every change up to the end of the range. Each half is a
/// `card_id` equality plus an `occurred_at` bound, which is exactly
/// `marketplace_user_listing_events_card_day_idx (card_id, occurred_at desc)`, so
/// one statement reads the card's whole history and the day-by-day state is
/// folded from its rows below.
///
/// The event `id` is read with them and is what orders the rows: the audit
/// trigger writes `occurred_at = now()`, the transaction timestamp, so two
/// changes of one listing inside one transaction — a decrement per order line —
/// share an instant exactly, and only the id says which of them is the listing's
/// last state (`scripts/sql/listing-pipeline.sql`).
///
/// The events table records no grade, no language and no finish, so the read joins
/// the listing itself for the three columns the desk picks its headline price
/// from: `marketplace_user_listings.condition`, `.language` and `.reverse`. The
/// join is on the listings primary key of one event row, so the events side of the
/// plan is the same index read as before, and `has_listing` says whether the row
/// is still there — a deleted listing has an unknown facet, and `pokoin_source`
/// leaves it out of a faceted line while an un-faceted one still counts it.
pub const POKOIN_EVENTS_SQL: &str = "with before_start as ( \
     select distinct on (e.listing_id) e.listing_id::text as listing_id, e.id, e.occurred_at, \
            e.status_after, e.quantity_after, e.price_pkn::float8 as price_pkn, \
            l.id is not null as has_listing, l.condition, l.language, l.reverse \
       from public.marketplace_user_listing_events e \
       left join public.marketplace_user_listings l on l.id = e.listing_id \
      where e.card_id = $1::text and e.occurred_at < $2::timestamptz \
      order by e.listing_id, e.occurred_at desc, e.id desc \
   ), in_range as ( \
     select e.listing_id::text as listing_id, e.id, e.occurred_at, e.status_after, \
            e.quantity_after, e.price_pkn::float8 as price_pkn, \
            l.id is not null as has_listing, l.condition, l.language, l.reverse \
       from public.marketplace_user_listing_events e \
       left join public.marketplace_user_listings l on l.id = e.listing_id \
      where e.card_id = $1::text and e.occurred_at >= $2::timestamptz \
        and e.occurred_at < $3::timestamptz \
   ) \
   select listing_id, id, \
          to_char(occurred_at at time zone 'utc', 'YYYY-MM-DD') as day, \
          to_char(occurred_at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') as at_utc, \
          status_after, quantity_after, price_pkn, has_listing, condition, language, reverse \
     from (select * from before_start union all select * from in_range) asked \
    order by occurred_at, id";

/// The one table of `POKOIN_EVENTS_SQL`. The marketplace database writes it from
/// the listings audit trigger, which a satellite game's catalog database does not
/// have, so the leg is probed like the other single-database sources (PH-02).
pub const POKOIN_EVENTS_TABLE: &str = "public.marketplace_user_listing_events";

/// `YYYY-MM-DD` as the UTC instant that starts that day. Binding the bounds as
/// instants rather than comparing `occurred_at at time zone` keeps the statement
/// independent of the session zone and index-usable.
fn day_start_utc(day: &str) -> String {
    format!("{day}T00:00:00+00:00")
}

fn naive_day(day: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()
}

/// The UTC instant that starts the day after `day`: the exclusive end of a range
/// whose last plotted day is `day`.
fn day_after_utc(day: &str) -> String {
    naive_day(day)
        .and_then(|day| day.succ_opt())
        .map(|next| day_start_utc(&next.format("%Y-%m-%d").to_string()))
        .unwrap_or_else(|| day_start_utc(day))
}

/// The event `id` as a row carries it: `row_to_node_json` renders a `bigint` as a
/// string, so the tie-breaker of two same-instant changes is read from the text.
/// `None` for a cell that is absent, null or not a whole number — an id that
/// cannot be read orders nothing, and a fold that guesses one plots a state the
/// market never had.
fn event_id(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::String(id) => id.trim().parse::<i64>().ok(),
        Value::Number(id) => id.as_i64(),
        _ => None,
    }
}

/// The facet of the listing row one event belongs to: the three columns the desk
/// picks its headline price from. `ListingEvent` holds `None` when the row is no
/// longer in `marketplace_user_listings`, which is an unknown facet rather than a
/// facet of any particular grade.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListingFacet {
    pub condition: String,
    pub language: String,
    pub reverse: bool,
}

/// The listing row of one `POKOIN_EVENTS_SQL` row, as the join carried it.
fn listing_facet(row: &Value) -> Option<ListingFacet> {
    let listed = row
        .get("has_listing")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    listed.then(|| ListingFacet {
        condition: js::string_or_empty(row.get("condition")),
        language: js::string_or_empty(row.get("language")),
        reverse: row.get("reverse").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// One row of `POKOIN_EVENTS_SQL`: a listing as it stands from `at` on.
#[derive(Clone, Debug, PartialEq)]
pub struct ListingEvent {
    /// The listing the change belongs to; rows without one share one state.
    pub listing: String,
    /// The event's own `id`, which orders two changes of one listing that share
    /// the instant — the transaction timestamp the audit trigger writes.
    pub id: i64,
    /// The UTC day of the change.
    pub day: String,
    /// The instant of the change, which orders the rows.
    pub at: String,
    pub status: String,
    pub quantity: Option<i64>,
    pub price: Option<f64>,
    /// The listing's grade, language and finish, or `None` when its row is gone.
    pub listing_facet: Option<ListingFacet>,
}

impl ListingEvent {
    /// The event of one row; a row without a day, an instant or a readable event
    /// id is not a change.
    fn from_row(row: &Value) -> Option<ListingEvent> {
        let day = day_of(row.get("day"));
        let at = js::string_or_empty(row.get("at_utc"));
        let id = event_id(row.get("id"))?;
        if day.len() != 10 || at.is_empty() {
            return None;
        }
        Some(ListingEvent {
            id,
            listing: js::string_or_empty(row.get("listing_id")),
            day,
            at,
            status: js::string_or_empty(row.get("status_after")),
            quantity: number_of(row.get("quantity_after")).map(|quantity| quantity as i64),
            price: number_of(row.get("price_pkn")),
            listing_facet: listing_facet(row),
        })
    }

    /// The change leaves the listing sellable: active, something in stock and a
    /// price above zero. Anything else takes it off the market.
    fn is_live(&self) -> bool {
        self.status == "active"
            && self.quantity.is_some_and(|quantity| quantity > 0)
            && self.price.is_some_and(|price| price > 0.0)
    }
}

/// The rows of `POKOIN_EVENTS_SQL` in the order the changes happened: the instant
/// first, and the event id inside it, because two changes written by one
/// transaction carry that transaction's timestamp and nothing else separates them.
pub fn listing_events(rows: &[Value]) -> Vec<ListingEvent> {
    let mut events: Vec<ListingEvent> = rows.iter().filter_map(ListingEvent::from_row).collect();
    events.sort_by(|a, b| {
        a.at.cmp(&b.at)
            .then_with(|| a.id.cmp(&b.id))
            .then_with(|| a.listing.cmp(&b.listing))
    });
    events
}

/// Whether one event belongs on the line of `facet`: its listing row is still
/// there and carries the grade, the language and the finish the desk picked, read
/// exactly as the desk reads its headline listing (`matchDeal` and `shownCond`,
/// `market/src/card-desk.js:91` — a grade is the chip's own grade, not that grade
/// or a better one). An unasked part filters nothing, so an ask of no part keeps
/// every event and the line is the one of today.
fn pokoin_keeps(event: &ListingEvent, facet: &PokoinFacet) -> bool {
    if !facet.is_asked() {
        return true;
    }
    let Some(listing) = event.listing_facet.as_ref() else {
        return false;
    };
    facet
        .condition
        .as_deref()
        .is_none_or(|grade| desk_condition(&listing.condition) == grade)
        && facet
            .language
            .as_deref()
            .is_none_or(|code| desk_language(&listing.language).as_deref() == Some(code))
        && (!facet.reverse || listing.reverse)
}

/// The events of the selection, in the order they happened: `listing_events`
/// without the changes of another grade, language or finish, and without the
/// changes of a listing that is no longer on Pokoin.
pub fn pokoin_selection(events: &[ListingEvent], facet: &PokoinFacet) -> Vec<ListingEvent> {
    events
        .iter()
        .filter(|event| pokoin_keeps(event, facet))
        .cloned()
        .collect()
}

/// The `pokoin` line's days: for every UTC day of `from`..=`to`, the cheapest
/// price a live listing of the card has reached by the end of that day. A day
/// without a live listing yields no entry, and a day before the card's first
/// event yields none either because the state is empty until then.
pub fn pokoin_price_days(events: &[ListingEvent], from: &str, to: &str) -> Vec<Value> {
    let (Some(mut day), Some(last)) = (naive_day(from), naive_day(to)) else {
        return Vec::new();
    };
    // Each live listing as it stands at the end of the day in hand; a listing
    // that exists twice has one state, the last event's.
    let mut live: HashMap<&str, f64> = HashMap::new();
    let mut days = Vec::new();
    let mut next = 0usize;
    while day <= last {
        let label = day.format("%Y-%m-%d").to_string();
        while next < events.len() && events[next].day <= label {
            let event = &events[next];
            if event.is_live() {
                live.insert(event.listing.as_str(), event.price.unwrap_or_default());
            } else {
                live.remove(event.listing.as_str());
            }
            next += 1;
        }
        if let Some(cheapest) = live
            .values()
            .cloned()
            .reduce(|cheap, price| cheap.min(price))
        {
            days.push(json!({
                "day": label,
                "lowestAskPkn": pg::js_number(cheapest),
                "listingCount": live.len(),
            }));
        }
        let Some(following) = day.succ_opt() else {
            break;
        };
        day = following;
    }
    days
}

/// The `pokoin` block of the days in `rows`. `status` overrides the derived one
/// (a failed query is `unavailable`).
///
/// The block names the selection it answered, because a line of one grade is not a
/// line of any: `condition` and `language` are the words the desk's chips hold and
/// `reverse` is said only when the leg filtered on it. An unasked part is `null`,
/// which is what the desk reads as "the server did not filter, so this is the
/// any-facet line" — the answer an older shell gets, unchanged field for field.
pub fn pokoin_source(
    rows: &[Value],
    facet: &PokoinFacet,
    status: Option<&str>,
    from: &str,
    to: &str,
) -> Value {
    let days = pokoin_price_days(&pokoin_selection(&listing_events(rows), facet), from, to);
    json!({
        "source": "pokoin_listings", "currency": "PKN", "metric": "lowestAsk",
        "condition": facet.condition, "language": facet.language,
        "reverse": facet.reverse.then_some(true),
        "status": status.unwrap_or(if days.is_empty() { "empty" } else { "available" }),
        "days": days,
    })
}

/// The event rows of one card between the start of `from` and the end of `to`.
pub async fn pokoin_event_rows(
    pool: &PgPool,
    card_id: &str,
    from: &str,
    to: &str,
) -> Result<Vec<Value>, sqlx::Error> {
    pg::pool_rows(
        pool,
        POKOIN_EVENTS_SQL,
        &[
            Bind::Text(card_id.to_owned()),
            Bind::Text(day_start_utc(from)),
            Bind::Text(day_after_utc(to)),
        ],
    )
    .await
}

/// The `pokoin` block with the probe already answered. `read` queries the events
/// table and is reached only when `presence` says it is there, so a database
/// without it answers `empty` and logs no Postgres error (PH-02). A block that
/// never reached the table still names the selection it was asked for, so the desk
/// reads the same three fields whatever the status.
pub async fn pokoin_leg<R, Fut>(
    presence: Presence,
    facet: &PokoinFacet,
    from: &str,
    to: &str,
    read: R,
) -> Value
where
    R: FnOnce() -> Fut,
    Fut: Future<Output = Value>,
{
    table_presence::guarded(
        presence,
        read,
        || pokoin_source(&[], facet, None, from, to),
        || pokoin_source(&[], facet, Some("unavailable"), from, to),
    )
    .await
}

async fn pokoin_block(
    pool: &PgPool,
    card_id: &str,
    facet: &PokoinFacet,
    from: &str,
    to: &str,
) -> Value {
    match pokoin_event_rows(pool, card_id, from, to).await {
        Ok(rows) => pokoin_source(&rows, facet, None, from, to),
        Err(error) => {
            warn_query(POKOIN_EVENTS_TABLE, &error);
            pokoin_source(&[], facet, Some("unavailable"), from, to)
        }
    }
}

/// The `pokoin` block of one card: the cached probe of the listing-events table,
/// then `POKOIN_EVENTS_SQL`. The table lives in the marketplace database, which
/// is the pool a Pokémon request reads and which the listings of every game are
/// tagged in; a satellite game's own database does not have it and is answered
/// `empty` from the probe without a query.
///
/// `facet` is the desk's selection — its condition chip, its language chip and the
/// reverse chip — and an ask of none is the line of today: the cheapest live
/// listing of the card whatever its grade or language.
pub async fn pokoin_history(
    pool: &PgPool,
    card_id: &str,
    facet: &PokoinFacet,
    from: &str,
    to: &str,
) -> Value {
    let presence = table_presence::presence(pool, POKOIN_EVENTS_TABLE).await;
    pokoin_leg(presence, facet, from, to, || {
        pokoin_block(pool, card_id, facet, from, to)
    })
    .await
}

/// The rates of `FX_RATES_SQL`; a failed query is no rates, exactly as before.
async fn fx_rows(pool: &PgPool, to: &str) -> FxRates {
    match pg::pool_rows(pool, FX_RATES_SQL, &[Bind::Text(to.to_owned())]).await {
        Ok(rows) => FxRates::from_rows(&rows),
        Err(error) => {
            warn_query(FX_TABLE, &error);
            FxRates::default()
        }
    }
}

/// The rates with the probe already answered: no rates — and no query — when the
/// database has no `fx_rates_daily` (PH-02).
pub async fn fx_rates_leg<R, Fut>(presence: Presence, read: R) -> FxRates
where
    R: FnOnce() -> Fut,
    Fut: Future<Output = FxRates>,
{
    table_presence::guarded(presence, read, FxRates::default, FxRates::default).await
}

/// The EUR→USD rates up to `to`; no rates when the table is missing or empty.
pub async fn read_fx_rates(pool: &PgPool, to: &str) -> FxRates {
    fx_rates_leg(table_presence::presence(pool, FX_TABLE).await, || {
        fx_rows(pool, to)
    })
    .await
}

/// A span longer than this many days answers the graph with one point per week.
pub const GRAPH_WEEK_SPAN_DAYS: i64 = 400;

/// The `fields` value that asks for the graph shape (PH-06).
pub const GRAPH_FIELDS: &str = "graph";

/// `true` when the span is long enough that the graph is answered per week.
pub fn graph_is_weekly(from: &str, to: &str) -> bool {
    match (naive_day(from), naive_day(to)) {
        (Some(from), Some(to)) => to.signed_duration_since(from).num_days() > GRAPH_WEEK_SPAN_DAYS,
        _ => false,
    }
}

/// The ISO week (`YYYY-Www`) a day falls in; `None` for anything but a day.
fn iso_week(day: &str) -> Option<String> {
    use chrono::Datelike;
    let week = naive_day(day)?.iso_week();
    Some(format!("{}-W{:02}", week.year(), week.week()))
}

/// One point per ISO week: of the days of a week, the last one that carries a
/// value. Rows must be in ascending `day` order and carry valued days only; a day
/// that is not a date is kept as its own point rather than folded into a week.
pub fn thin_weekly(days: &[Value]) -> Vec<Value> {
    let mut weeks: Vec<Value> = Vec::new();
    for day in days {
        let label = day_of(day.get("day"));
        let same_week = weeks
            .last()
            .and_then(|last| iso_week(&day_of(last.get("day"))))
            .zip(iso_week(&label))
            .is_some_and(|(seen, week)| seen == week);
        if same_week {
            if let Some(last) = weeks.last_mut() {
                *last = day.clone();
            }
        } else {
            weeks.push(day.clone());
        }
    }
    weeks
}

/// The graph day of an ask series (CardTrader or Pokoin): nothing without a price.
fn ask_graph_day(day: &Value) -> Option<Value> {
    let price = day.get("lowestAskPkn").filter(|price| !price.is_null())?;
    Some(json!({ "day": day_of(day.get("day")), "lowestAskPkn": price }))
}

/// The graph day of a TCGplayer observation: only the PKN price, plus the flag
/// that says the rate behind it is approximate. A day TCGplayer has no price for
/// draws nothing and is left out.
fn tcg_graph_day(day: &Value) -> Option<Value> {
    let price = day.get("marketPkn").filter(|price| !price.is_null())?;
    let mut out = Map::new();
    out.insert("day".to_owned(), json!(day_of(day.get("day"))));
    out.insert("marketPkn".to_owned(), price.clone());
    if day
        .get("fxApprox")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        out.insert("fxApprox".to_owned(), json!(true));
    }
    Some(Value::Object(out))
}

/// The graph day of a Cardmarket product: the trend and its foil counterpart,
/// neither of which the other can stand in for. Nothing when both are absent.
fn cardmarket_graph_day(day: &Value) -> Option<Value> {
    let trend = day
        .get("trendPkn")
        .filter(|trend| !trend.is_null())
        .cloned();
    let foil = day
        .get("trendFoilPkn")
        .filter(|foil| !foil.is_null())
        .cloned();
    if trend.is_none() && foil.is_none() {
        return None;
    }
    let mut out = Map::new();
    out.insert("day".to_owned(), json!(day_of(day.get("day"))));
    out.insert("trendPkn".to_owned(), trend.unwrap_or(Value::Null));
    out.insert("trendFoilPkn".to_owned(), foil.unwrap_or(Value::Null));
    Some(Value::Object(out))
}

/// `block` with `key` replaced by `value`, every other field in its own place.
fn with_field(block: &Value, key: &str, value: Value) -> Value {
    let Some(object) = block.as_object() else {
        return block.clone();
    };
    let mut out = Map::new();
    for (name, field) in object {
        out.insert(
            name.clone(),
            if name == key {
                value.clone()
            } else {
                field.clone()
            },
        );
    }
    Value::Object(out)
}

/// The plotted days of one block: `pick` applied to every row that has them, then
/// the weekly thinning when the span asks for it.
fn graph_day_rows<F>(rows: Option<&Vec<Value>>, weekly: bool, pick: F) -> Vec<Value>
where
    F: Fn(&Value) -> Option<Value>,
{
    let kept: Vec<Value> = rows
        .map(|rows| rows.iter().filter_map(&pick).collect())
        .unwrap_or_default();
    if weekly {
        thin_weekly(&kept)
    } else {
        kept
    }
}

/// The days of a series the graph can draw: TCGplayer keeps answering a product
/// whose market price has gone, and those days are not a line.
fn tcg_priced_days(row: &Value) -> usize {
    row.get("days")
        .and_then(Value::as_array)
        .map(|days| {
            days.iter()
                .filter(|day| day.get("marketPkn").is_some_and(|price| !price.is_null()))
                .count()
        })
        .unwrap_or(0)
}

/// The row with the most priced days among those `within` accepts, the most rows
/// when several tie, and the first of those that tie on both; `None` when none is
/// accepted.
fn most_days(series: &[Value], within: impl Fn(&Value) -> bool) -> Option<&Value> {
    let mut best: Option<(&Value, (usize, usize))> = None;
    for row in series.iter().filter(|row| within(row)) {
        let seen = row
            .get("days")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0);
        let rank = (tcg_priced_days(row), seen);
        if best.is_none_or(|(_, best_rank)| rank > best_rank) {
            best = Some((row, rank));
        }
    }
    best.map(|(row, _)| row)
}

fn is_reverse_series(series: &Value) -> bool {
    js::string_or_empty(series.get("subtype"))
        .to_lowercase()
        .contains("reverse")
}

/// The TCGplayer series the graph plots: a reverse-holo one when `reverse`, a
/// non-reverse one otherwise; among those the one with the most priced days, and
/// of all of them when none is in the preferred group.
pub fn chosen_series(series: &[Value], reverse: bool) -> Option<&Value> {
    most_days(series, |row| is_reverse_series(row) == reverse)
        .or_else(|| most_days(series, |_| true))
}

/// Where a series stopped being priced, as the two fields of its graph entry.
/// TCGplayer goes on answering the days of a product that has no market price,
/// and a line that simply ends cannot tell that apart from a source that stopped;
/// `last_observed_day` is the last day it answered at all, when that is later than
/// its last priced day, and `last_listing` the newest such later day whose ask
/// reaches a PKN amount — an ask of zero or one the rates cannot convert is passed
/// over for the older day that is neither, so one dead quote does not silence the
/// source. Nothing for a series priced through its last day, and nothing for one
/// with no priced day at all: a series the graph cannot draw has no line to carry.
fn tcg_tail_fields(days: &[Value], rates: &FxRates) -> Vec<(String, Value)> {
    let day = |row: &Value| day_of(row.get("day"));
    let is_priced = |row: &&Value| row.get("marketPkn").is_some_and(|price| !price.is_null());
    let Some(priced_until) = days.iter().filter(is_priced).map(day).max() else {
        return Vec::new();
    };
    let Some(observed) = days.iter().map(day).filter(|row| !row.is_empty()).max() else {
        return Vec::new();
    };
    if observed == priced_until {
        return Vec::new();
    }
    let listing = days
        .iter()
        .filter(|row| day(row).as_str() > priced_until.as_str())
        .filter_map(|row| {
            let low_day = day(row);
            let low_pkn = pkn_of_usd(
                number_of(row.get("lowPrice")),
                Some(rates.rate_for(&low_day)?.rate),
            )?;
            Some((low_day, low_pkn))
        })
        .max_by_key(|(low_day, _)| low_day.clone());
    let mut out = vec![("lastObservedDay".to_owned(), json!(observed))];
    if let Some((low_day, low_pkn)) = listing {
        out.push((
            "lastListing".to_owned(),
            json!({ "day": low_day, "lowPkn": pg::js_number(low_pkn) }),
        ));
    }
    out
}

/// The `cardtrader` and `pokoin` blocks of the graph answer: the cheapest ask of
/// each day, which is the one number both lines plot.
fn ask_graph(block: &Value, weekly: bool) -> Value {
    with_field(
        block,
        "days",
        Value::Array(graph_day_rows(
            block.get("days").and_then(Value::as_array),
            weekly,
            ask_graph_day,
        )),
    )
}

/// The `tcgplayer` block of the graph answer: the one plotted series, told where
/// its price stopped.
pub(crate) fn tcgplayer_graph(
    block: &Value,
    reverse: bool,
    weekly: bool,
    rates: &FxRates,
) -> Value {
    let series = block.get("series").and_then(Value::as_array);
    let kept: Vec<Value> = series
        .and_then(|rows| chosen_series(rows, reverse))
        .map(|row| {
            let days = row.get("days").and_then(Value::as_array);
            let mut graphed = with_field(
                row,
                "days",
                Value::Array(graph_day_rows(days, weekly, tcg_graph_day)),
            );
            let tail = days.map(|days| tcg_tail_fields(days, rates));
            if let (Some(object), Some(tail)) = (graphed.as_object_mut(), tail) {
                for (field, value) in tail {
                    object.insert(field, value);
                }
            }
            graphed
        })
        .into_iter()
        .collect();
    with_field(block, "series", Value::Array(kept))
}

/// The `cardmarket` block of the graph answer: the first product, which is the
/// only one the graph plots.
fn cardmarket_graph(block: &Value, weekly: bool) -> Value {
    let kept: Vec<Value> = block
        .get("products")
        .and_then(Value::as_array)
        .and_then(|rows| rows.first())
        .map(|row| {
            with_field(
                row,
                "days",
                Value::Array(graph_day_rows(
                    row.get("days").and_then(Value::as_array),
                    weekly,
                    cardmarket_graph_day,
                )),
            )
        })
        .into_iter()
        .collect();
    with_field(block, "products", Value::Array(kept))
}

/// The `fields=graph` answer of a full price-history body: the same top-level
/// keys, in the same order, each block keeping its status, everything trimmed to
/// the numbers the desk graph draws and thinned per ISO week over a long span
/// (PH-06).
/// The `cardmarketOffers` block of the graph answer: the one series of the
/// `cmCondition` that was asked, which is the only line the graph plots. The
/// other floors are left out entirely, so a `1m` window of five floors goes out
/// as the one floor the desk shows.
fn cardmarket_offers_graph(block: &Value, condition: &str, weekly: bool) -> Value {
    let wanted = condition.trim();
    let kept: Vec<Value> = block
        .get("series")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter(|row| {
                    js::string_or_empty(row.get("condition")).eq_ignore_ascii_case(wanted)
                })
                .map(|row| {
                    with_field(
                        row,
                        "days",
                        Value::Array(graph_day_rows(
                            row.get("days").and_then(Value::as_array),
                            weekly,
                            cm_offer_graph_day,
                        )),
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    with_field(block, "series", Value::Array(kept))
}

/// The `fields=graph` answer of a full price-history body: the same top-level
/// keys, in the same order, each block keeping its status, everything trimmed to
/// the numbers the desk graph draws and thinned per ISO week over a long span
/// (PH-06). `cm_condition` is the `cmCondition` the request asked, which is the
/// one floor the offers line plots.
/// `rates` is the same EUR→USD table the answer's PKN prices were read with: a
/// TCGplayer series that stopped being priced is only quoted in PKN, so the tail
/// needs them too.
pub fn graph_answer_with_fx(
    body: &Value,
    reverse: bool,
    cm_condition: &str,
    rates: &FxRates,
) -> Value {
    let Some(object) = body.as_object() else {
        return body.clone();
    };
    let weekly = graph_is_weekly(&day_of(object.get("from")), &day_of(object.get("to")));
    let mut out = Map::new();
    for (key, block) in object {
        let block = match key.as_str() {
            "cardtrader" | "pokoin" => ask_graph(block, weekly),
            "tcgplayer" => tcgplayer_graph(block, reverse, weekly, rates),
            "cardmarket" => cardmarket_graph(block, weekly),
            "cardmarketOffers" => cardmarket_offers_graph(block, cm_condition, weekly),
            _ => block.clone(),
        };
        out.insert(key.clone(), block);
        if key == "to" {
            out.insert(
                "bucket".to_owned(),
                json!(if weekly { "week" } else { "day" }),
            );
        }
    }
    Value::Object(out)
}

/// `graph_answer_with_fx` without rates: the shape of a body whose tail cannot be
/// converted, which is every body that has no `fx` to read.
pub fn graph_answer(body: &Value, reverse: bool, cm_condition: &str) -> Value {
    graph_answer_with_fx(body, reverse, cm_condition, &FxRates::default())
}

fn failed_cardmarket(error: &sqlx::Error) -> Value {
    warn_query("cardmarket_price_guide", error);
    cardmarket_source(&[], Some("unavailable"))
}

fn warn_query(table: &str, error: &sqlx::Error) {
    if error
        .as_database_error()
        .is_some_and(|db| db.code().as_deref() == Some("42P01"))
    {
        tracing::warn!("{table} is not migrated; price history source unavailable");
    } else {
        tracing::warn!(table, error = %error, "price history query failed; source unavailable");
    }
}
