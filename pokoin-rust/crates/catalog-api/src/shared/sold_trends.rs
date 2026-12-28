//! Multi-horizon (daily / weekly / monthly) sold-median price-diff computation
//! over `public.cardtrader_sold_daily`.
//!
//! Faithful Rust port of `sold_trend` / `sold_trend_map` from
//! `scripts/sync-marketplace-rails.py` so every TCG (Pokémon and all satellite
//! games) computes identical `trendPct`, `trendRecentDays`,
//! `trendBaselineDays`, and `trendFacet` (`1d:...`, `7d:...`, `30d:...`) values
//! for card tiles across every page and `sortTopMoversFirst`.

use std::collections::HashMap;

use chrono::{Duration, NaiveDate};
use serde_json::{json, Value};
use sqlx::PgPool;

use super::{js, sql_json, table_presence};

/// Comparison granularities in days: daily (`1d`), weekly (`7d`), monthly (`30d`).
pub const TREND_DAILY_WINDOW_DAYS: i64 = 1;
pub const TREND_WEEKLY_WINDOW_DAYS: i64 = 7;
pub const TREND_MONTHLY_WINDOW_DAYS: i64 = 30;
/// Backwards-compatible alias for the freshest granularity (`1d`).
pub const TREND_WINDOW_DAYS: i64 = TREND_DAILY_WINDOW_DAYS;
/// Trailing calendar days searched for daily / weekly / monthly price comparisons.
pub const TREND_LOOKBACK_DAYS: i64 = 90;
/// Minimum distinct positive sale days required on each side of a diff.
pub const TREND_MIN_DAYS: usize = 1;
/// Primary printing facet condition.
pub const TREND_CONDITION: &str = "NM";
/// Primary language tie-break order (EN wins ties over JP, JP over ZH).
pub const TREND_LANGUAGES: [&str; 3] = ["EN", "JP", "ZH"];
/// Fallback scope pooling all conditions & languages when NM is thin.
pub const TREND_FALLBACK_FACET: &str = "ALL";

#[derive(Clone, Debug, PartialEq)]
pub struct SoldTrend {
    pub pct: f64,
    pub recent_days: usize,
    pub baseline_days: usize,
    pub facet: String,
    pub window_days: i64,
    /// Median sold PKN on the latest observed day of the chosen scope, so a tile
    /// with no ask can still say "Last sold" instead of "No offers".
    pub latest_median_pkn: f64,
    latest_day: NaiveDate,
    observed_days: usize,
    language_rank: usize,
}

/// `PKN_USDT_PRICE` of `market/src/pkn.js`: 1 PKN = 0.005 EUR (1 EUR = 200 PKN).
/// `pknFromEur` divides by it, so the honest reverse is a multiply.
pub const PKN_EUR_RATE: f64 = 0.005;

/// The EUR figure `tile-quote.js` reads as `medianSoldEur`, or `None` when there
/// is no positive median to show.
pub fn median_sold_eur(median_pkn: f64) -> Option<f64> {
    let eur = median_pkn * PKN_EUR_RATE;
    (median_pkn.is_finite() && median_pkn > 0.0 && eur.is_finite() && eur > 0.0).then_some(eur)
}

/// Stamp `medianSoldEur` (or its snake_case twin) only when the row does not
/// already carry a positive median of its own — a rail-published figure always
/// wins over this trailing-window one.
fn stamp_median_sold_eur(
    obj: &mut serde_json::Map<String, Value>,
    key: &str,
    alt_key: &str,
    pkn: f64,
) {
    let Some(eur) = median_sold_eur(pkn) else {
        return;
    };
    for existing_key in [key, alt_key] {
        let existing = js::number(obj.get(existing_key));
        if existing.is_finite() && existing > 0.0 {
            return;
        }
    }
    obj.insert(key.to_string(), js::js_json_number(eur));
}

#[derive(Clone, Debug)]
pub struct SoldDayObservation {
    pub blueprint_id: i64,
    pub scope: String,
    pub language: String,
    pub day: NaiveDate,
    pub median_pkn: f64,
}

fn median(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut ordered = values.to_vec();
    ordered.sort_by(|a, b| a.total_cmp(b));
    let n = ordered.len();
    let mid = n / 2;
    if n % 2 == 1 {
        ordered[mid]
    } else {
        (ordered[mid - 1] + ordered[mid]) / 2.0
    }
}

/// Compare positive recent-day median(s) against positive prior-day median(s).
pub fn compute_sold_trend(recent: &[f64], baseline: &[f64]) -> Option<(f64, usize, usize)> {
    let recent_vals: Vec<f64> = recent
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();
    let baseline_vals: Vec<f64> = baseline
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .collect();
    if recent_vals.len() < TREND_MIN_DAYS || baseline_vals.len() < TREND_MIN_DAYS {
        return None;
    }
    let was = median(&baseline_vals);
    if !was.is_finite() || was <= 0.0 {
        return None;
    }
    let now = median(&recent_vals);
    let pct = (((now / was) - 1.0) * 100.0 * 100.0).round() / 100.0;
    let pct = if pct == 0.0 { 0.0 } else { pct };
    Some((pct, recent_vals.len(), baseline_vals.len()))
}

fn language_rank(lang: &str) -> Option<usize> {
    TREND_LANGUAGES.iter().position(|known| *known == lang)
}

fn non_zero(result: Option<(f64, usize, usize)>) -> Option<(f64, usize, usize)> {
    result.filter(|(pct, _, _)| pct.is_finite() && *pct != 0.0)
}

fn values_in_range(days: &[(NaiveDate, f64)], from: NaiveDate, to: NaiveDate) -> Vec<f64> {
    days.iter()
        .filter(|(d, _)| *d >= from && *d <= to)
        .map(|(_, v)| *v)
        .collect()
}

/// Pick the freshest non-zero horizon for a descending `(day, median_pkn)` list:
/// 1. Daily (`1d`): latest two sale days are fresh (`latest >= anchor - 2d`, gap <= 2d).
/// 2. Weekly (`7d`): trailing 7d vs prior 7d median, or latest two sale days within 2 weeks (gap <= 10d).
/// 3. Monthly (`30d`): trailing 30d vs prior 30d (or prior 60d), or latest two sale days inside 90d.
fn evaluate_horizon(
    days: &[(NaiveDate, f64)],
    anchor: NaiveDate,
) -> Option<(i64, f64, usize, usize)> {
    if days.len() < 2 {
        return None;
    }
    let (latest_day, latest_pkn) = days[0];
    let (prev_day, prev_pkn) = days[1];
    let gap_days = (latest_day - prev_day).num_days();

    // 1. Daily (1d)
    if latest_day >= anchor - Duration::days(2) && gap_days <= 2 {
        if let Some((pct, r, b)) = non_zero(compute_sold_trend(&[latest_pkn], &[prev_pkn])) {
            return Some((TREND_DAILY_WINDOW_DAYS, pct, r, b));
        }
    }

    // 2. Weekly (7d): last 7d vs prior 7d
    let w_cur = values_in_range(days, anchor - Duration::days(6), anchor);
    let w_prev = values_in_range(
        days,
        anchor - Duration::days(13),
        anchor - Duration::days(7),
    );
    if let Some((pct, r, b)) = non_zero(compute_sold_trend(&w_cur, &w_prev)) {
        return Some((TREND_WEEKLY_WINDOW_DAYS, pct, r, b));
    }
    if latest_day >= anchor - Duration::days(13) && gap_days <= 10 {
        if let Some((pct, r, b)) = non_zero(compute_sold_trend(&[latest_pkn], &[prev_pkn])) {
            return Some((TREND_WEEKLY_WINDOW_DAYS, pct, r, b));
        }
    }

    // 3. Monthly (30d): last 30d vs prior 30d, then prior 60d, then latest vs prior day in 90d
    let m_cur = values_in_range(days, anchor - Duration::days(29), anchor);
    let m_prev = values_in_range(
        days,
        anchor - Duration::days(59),
        anchor - Duration::days(30),
    );
    if let Some((pct, r, b)) = non_zero(compute_sold_trend(&m_cur, &m_prev)) {
        return Some((TREND_MONTHLY_WINDOW_DAYS, pct, r, b));
    }
    let m_prev_wide = values_in_range(
        days,
        anchor - Duration::days(TREND_LOOKBACK_DAYS - 1),
        anchor - Duration::days(30),
    );
    if let Some((pct, r, b)) = non_zero(compute_sold_trend(&m_cur, &m_prev_wide)) {
        return Some((TREND_MONTHLY_WINDOW_DAYS, pct, r, b));
    }
    if let Some((pct, r, b)) = non_zero(compute_sold_trend(&[latest_pkn], &[prev_pkn])) {
        return Some((TREND_MONTHLY_WINDOW_DAYS, pct, r, b));
    }

    None
}

/// `preferred_lang` as the caller meant it: trimmed, uppercased, absent when blank.
fn normalize_preferred_lang(preferred_lang: Option<&str>) -> Option<String> {
    preferred_lang
        .map(str::trim)
        .filter(|target| !target.is_empty())
        .map(|target| target.to_ascii_uppercase())
}

/// Whether a row's language is the caller's preferred one. CardTrader spells the
/// same market two ways (`ZHT` beside `ZH`, `JA` beside `JP`), so a Chinese- or
/// Japanese-scoped trend accepts both.
fn language_matches(target: &str, lang: &str) -> bool {
    lang == target
        || match target {
            "ZH" => lang == "ZHT",
            "JP" => lang == "JA",
            _ => false,
        }
}

/// Languages a near-mint bucket may hold: the primary set when the caller has no
/// preference, and only the preferred language (with its aliases) when it has one.
fn scoped_language_ok(lang: &str, preferred: Option<&str>) -> bool {
    match preferred {
        None => language_rank(lang).is_some(),
        Some(target) => language_matches(target, lang),
    }
}

/// Bucket `(blueprint_id, scope, language, day, median_pkn)` observations into
/// `{blueprint_id: SoldTrend}` using the cascading daily (`1d`) → weekly (`7d`)
/// → monthly (`30d`) rule inside the trailing `TREND_LOOKBACK_DAYS` calendar days.
pub fn sold_trend_map(
    rows: &[SoldDayObservation],
    today: Option<NaiveDate>,
) -> HashMap<i64, SoldTrend> {
    sold_trend_map_for_lang(rows, today, None)
}

/// [`sold_trend_map`] scoped to one listing language. With `preferred_lang` the
/// `ALL` facet — one median pooled across every language of the blueprint — is
/// dropped entirely rather than kept as a fallback, so a Japanese search never
/// answers with the English market price and vice versa. `None` is exactly
/// [`sold_trend_map`].
pub fn sold_trend_map_for_lang(
    rows: &[SoldDayObservation],
    today: Option<NaiveDate>,
    preferred_lang: Option<&str>,
) -> HashMap<i64, SoldTrend> {
    let preferred = normalize_preferred_lang(preferred_lang);
    let mut latest: Option<NaiveDate> = None;
    let mut valid: Vec<&SoldDayObservation> = Vec::with_capacity(rows.len());
    for row in rows {
        if row.blueprint_id <= 0 || !row.median_pkn.is_finite() || row.median_pkn <= 0.0 {
            continue;
        }
        let scope = row.scope.trim().to_ascii_uppercase();
        let lang = row.language.trim().to_ascii_uppercase();
        if scope == TREND_CONDITION {
            if !scoped_language_ok(&lang, preferred.as_deref()) {
                continue;
            }
        } else if scope != TREND_FALLBACK_FACET || preferred.is_some() {
            continue;
        }
        if latest.is_none_or(|prev| row.day > prev) {
            latest = Some(row.day);
        }
        valid.push(row);
    }

    let Some(anchor) = today.or(latest) else {
        return HashMap::new();
    };
    let lookback_from = anchor - Duration::days(TREND_LOOKBACK_DAYS - 1);

    type BucketKey = (i64, String, String);
    type DayMedians = HashMap<NaiveDate, f64>;
    let mut buckets: HashMap<BucketKey, DayMedians> = HashMap::new();

    for row in valid {
        if row.day < lookback_from || row.day > anchor {
            continue;
        }
        let scope = row.scope.trim().to_ascii_uppercase();
        let lang = if scope == TREND_FALLBACK_FACET {
            TREND_FALLBACK_FACET.to_string()
        } else {
            row.language.trim().to_ascii_uppercase()
        };
        buckets
            .entry((row.blueprint_id, scope, lang))
            .or_default()
            .insert(row.day, row.median_pkn);
    }

    let mut near_mint: HashMap<i64, SoldTrend> = HashMap::new();
    let mut fallback: HashMap<i64, SoldTrend> = HashMap::new();

    for ((bp_id, scope, lang), day_map) in buckets {
        if day_map.len() < 2 {
            continue;
        }
        let observed_days = day_map.len();
        let mut days: Vec<(NaiveDate, f64)> = day_map.into_iter().collect();
        days.sort_by_key(|a| std::cmp::Reverse(a.0));
        let latest_day = days[0].0;
        let Some((window_days, pct, recent_days, baseline_days)) = evaluate_horizon(&days, anchor)
        else {
            continue;
        };
        if scope == TREND_FALLBACK_FACET {
            fallback.insert(
                bp_id,
                SoldTrend {
                    pct,
                    recent_days,
                    baseline_days,
                    facet: format!("{window_days}d:{TREND_FALLBACK_FACET}"),
                    window_days,
                    latest_median_pkn: days[0].1,
                    latest_day,
                    observed_days,
                    language_rank: usize::MAX,
                },
            );
            continue;
        }
        let rank = language_rank(&lang).unwrap_or(usize::MAX);
        let candidate = SoldTrend {
            pct,
            recent_days,
            baseline_days,
            facet: format!("{window_days}d:{TREND_CONDITION}:{lang}"),
            window_days,
            latest_median_pkn: days[0].1,
            latest_day,
            observed_days,
            language_rank: rank,
        };
        let replace = match near_mint.get(&bp_id) {
            None => true,
            Some(prev) => {
                (
                    std::cmp::Reverse(candidate.window_days),
                    candidate.latest_day,
                    candidate.observed_days,
                    std::cmp::Reverse(candidate.language_rank),
                ) > (
                    std::cmp::Reverse(prev.window_days),
                    prev.latest_day,
                    prev.observed_days,
                    std::cmp::Reverse(prev.language_rank),
                )
            }
        };
        if replace {
            near_mint.insert(bp_id, candidate);
        }
    }

    for (bp_id, entry) in fallback {
        near_mint.entry(bp_id).or_insert(entry);
    }
    near_mint
}

/// Indexed SQL for trailing `TREND_LOOKBACK_DAYS` daily medians over
/// `public.cardtrader_sold_daily` (`cardtrader_sold_daily_blueprint_day_idx`).
/// Uses `current_date - TREND_LOOKBACK_DAYS` rather than a full-table
/// `max(observed_day)` scan so multi-million-row games (Magic: 1.7M rows) stay
/// on a <5 ms index scan.
pub fn sold_trends_sql() -> String {
    format!(
        "
      with raw as (
        select
          d.blueprint_id,
          upper(btrim(d.condition)) as cond,
          upper(btrim(d.language)) as lang,
          coalesce(d.reverse, false) as is_reverse,
          coalesce(d.first_edition, false) as is_first_edition,
          d.observed_day,
          d.median_pkn
        from public.cardtrader_sold_daily d
        where d.blueprint_id = any($1::bigint[])
          and d.observed_day >= current_date - {TREND_LOOKBACK_DAYS}
          and coalesce(d.graded, false) = false
          and d.median_pkn > 0
      )
      select
        r.blueprint_id,
        'NM'::text as scope,
        r.lang as language,
        r.observed_day::text as day,
        percentile_cont(0.5) within group (order by r.median_pkn)::double precision as median_pkn
      from raw r
      where r.cond = 'NM'
        and r.lang in ('EN', 'JP', 'ZH')
        and not r.is_reverse
        and not r.is_first_edition
      group by r.blueprint_id, r.lang, r.observed_day
      union all
      select
        r.blueprint_id,
        'ALL'::text as scope,
        'ALL'::text as language,
        r.observed_day::text as day,
        percentile_cont(0.5) within group (order by r.median_pkn)::double precision as median_pkn
      from raw r
      group by r.blueprint_id, r.observed_day
    "
    )
}

/// Fast indexed read of trailing `TREND_LOOKBACK_DAYS` daily medians for a
/// batch of blueprint IDs (`cardtrader_sold_daily_blueprint_day_idx`).
pub async fn read_sold_trends(
    pool: &PgPool,
    blueprint_ids: &[i64],
) -> Result<HashMap<i64, SoldTrend>, sqlx::Error> {
    read_sold_trends_for_lang(pool, blueprint_ids, None).await
}

/// [`read_sold_trends`] with its trend scoped to one listing language
/// (`EN`, `JP`, `ZH`), so a satellite game whose blueprint is shared across
/// markets answers each language filter with that language's own sales. The
/// statement is unchanged: the fetched rows are filtered per language here,
/// because the `ALL` facet the query also reads pools every language together.
pub async fn read_sold_trends_for_lang(
    pool: &PgPool,
    blueprint_ids: &[i64],
    preferred_lang: Option<&str>,
) -> Result<HashMap<i64, SoldTrend>, sqlx::Error> {
    let observations = fetch_sold_observations(pool, blueprint_ids).await?;
    Ok(sold_trend_map_for_lang(
        &observations,
        None,
        preferred_lang,
    ))
}

/// The raw observations behind one [`read_sold_trends_for_lang`] call: one
/// indexed statement, parsed into `(scope, language, day, median_pkn)` per
/// blueprint. An empty result, not an error, when the table is missing.
async fn fetch_sold_observations(
    pool: &PgPool,
    blueprint_ids: &[i64],
) -> Result<Vec<SoldDayObservation>, sqlx::Error> {
    let mut ids: Vec<i64> = blueprint_ids.iter().copied().filter(|id| *id > 0).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    if table_presence::presence(pool, "public.cardtrader_sold_daily").await
        != table_presence::Presence::Present
    {
        return Ok(Vec::new());
    }

    let sql = sold_trends_sql();
    let raw_rows = sql_json::rows_json(pool, &sql, &[sql_json::SqlBind::BigIntArray(ids)]).await?;
    let mut observations = Vec::with_capacity(raw_rows.len());
    for row in &raw_rows {
        let bp = js::number(js::get(row, "blueprint_id"));
        if !js::is_safe_integer(bp) || bp <= 0.0 {
            continue;
        }
        let day_str = js::string_or_empty(js::get(row, "day"));
        let Ok(day) = NaiveDate::parse_from_str(day_str.get(..10).unwrap_or(&day_str), "%Y-%m-%d")
        else {
            continue;
        };
        let pkn = js::number(js::get(row, "median_pkn"));
        if !pkn.is_finite() || pkn <= 0.0 {
            continue;
        }
        observations.push(SoldDayObservation {
            blueprint_id: bp as i64,
            scope: js::string_or_empty(js::get(row, "scope")),
            language: js::string_or_empty(js::get(row, "language")),
            day,
            median_pkn: pkn,
        });
    }
    Ok(observations)
}

fn row_blueprint_id(row: &Value) -> Option<i64> {
    let raw = js::get(row, "ct_id").or_else(|| js::get(row, "blueprint_id"))?;
    let bp = js::number(Some(raw));
    (js::is_safe_integer(bp) && bp > 0.0).then_some(bp as i64)
}

/// Overlay `trendPct`, `trendRecentDays`, `trendBaselineDays`, and `trendFacet`
/// onto candidate rows keyed by `ct_id` or `blueprint_id`.
pub fn apply_sold_trends(rows: &[Value], trends: &HashMap<i64, SoldTrend>) -> Vec<Value> {
    if trends.is_empty() {
        return rows.to_vec();
    }
    rows.iter()
        .map(|row| {
            let Some(bp) = row_blueprint_id(row) else {
                return row.clone();
            };
            let Some(trend) = trends.get(&bp) else {
                return row.clone();
            };
            let mut obj = row.as_object().cloned().unwrap_or_default();
            obj.insert("trendPct".into(), js::js_json_number(trend.pct));
            obj.insert("trendRecentDays".into(), json!(trend.recent_days));
            obj.insert("trendBaselineDays".into(), json!(trend.baseline_days));
            obj.insert("trendFacet".into(), json!(trend.facet));
            stamp_median_sold_eur(
                &mut obj,
                "medianSoldEur",
                "median_sold_eur",
                trend.latest_median_pkn,
            );
            Value::Object(obj)
        })
        .collect()
}

/// Stamp snake_case `trend_pct`, `trend_recent_days`, `trend_baseline_days`,
/// and `trend_facet` in place onto raw candidate rows (used by `catalog_api::cards`
/// so both `search_page` and `react_record` receive the trend fields).
pub fn apply_sold_trends_snake(rows: &mut [Value], trends: &HashMap<i64, SoldTrend>) {
    if trends.is_empty() {
        return;
    }
    for row in rows.iter_mut() {
        let Some(bp) = row_blueprint_id(row) else {
            continue;
        };
        let Some(trend) = trends.get(&bp) else {
            continue;
        };
        if let Some(obj) = row.as_object_mut() {
            obj.insert("trend_pct".into(), js::js_json_number(trend.pct));
            obj.insert("trend_recent_days".into(), json!(trend.recent_days));
            obj.insert("trend_baseline_days".into(), json!(trend.baseline_days));
            obj.insert("trend_facet".into(), json!(trend.facet));
            stamp_median_sold_eur(
                obj,
                "median_sold_eur",
                "medianSoldEur",
                trend.latest_median_pkn,
            );
        }
    }
}

/// Extract Pokémon blueprint IDs from already-publicized cards whose `id` is
/// `blueprint_id * 2` (or carry `ct_id`/`blueprint_id`).
pub fn pokemon_public_blueprint_ids(cards: &[Value]) -> Vec<i64> {
    cards
        .iter()
        .filter_map(|card| {
            if let Some(bp) = row_blueprint_id(card) {
                return Some(bp);
            }
            let raw = js::get(card, "id").or_else(|| js::get(card, "card_id"))?;
            let id = js::number(Some(raw));
            if !js::is_safe_integer(id) || id <= 0.0 {
                return None;
            }
            let n = id as i64;
            (n % 2 == 0).then_some(n / 2)
        })
        .collect()
}

/// Overlay fresh `SoldTrend` fields onto already-publicized Pokémon cards
/// (such as prebuilt `marketplace_rails` / `marketplace_rail_tiles` rows whose
/// `ct_id` was stripped and whose public `id` is `blueprint_id * 2`).
pub fn apply_sold_trends_to_pokemon_public_cards(
    cards: &mut [Value],
    trends: &HashMap<i64, SoldTrend>,
) {
    if trends.is_empty() {
        return;
    }
    for card in cards.iter_mut() {
        let bp = row_blueprint_id(card).or_else(|| {
            let raw = js::get(card, "id").or_else(|| js::get(card, "card_id"))?;
            let id = js::number(Some(raw));
            if !js::is_safe_integer(id) || id <= 0.0 {
                return None;
            }
            let n = id as i64;
            (n % 2 == 0).then_some(n / 2)
        });
        let Some(bp) = bp else {
            continue;
        };
        let Some(trend) = trends.get(&bp) else {
            continue;
        };
        if let Some(obj) = card.as_object_mut() {
            obj.insert("trendPct".into(), js::js_json_number(trend.pct));
            obj.insert("trendRecentDays".into(), json!(trend.recent_days));
            obj.insert("trendBaselineDays".into(), json!(trend.baseline_days));
            obj.insert("trendFacet".into(), json!(trend.facet));
            stamp_median_sold_eur(
                obj,
                "medianSoldEur",
                "median_sold_eur",
                trend.latest_median_pkn,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(bp: i64, scope: &str, lang: &str, day: &str, pkn: f64) -> SoldDayObservation {
        SoldDayObservation {
            blueprint_id: bp,
            scope: scope.into(),
            language: lang.into(),
            day: NaiveDate::parse_from_str(day, "%Y-%m-%d").unwrap(),
            median_pkn: pkn,
        }
    }

    #[test]
    fn compute_sold_trend_computes_pct_and_rejects_empty() {
        assert_eq!(compute_sold_trend(&[120.0], &[100.0]), Some((20.0, 1, 1)));
        assert_eq!(compute_sold_trend(&[10.0], &[20.0]), Some((-50.0, 1, 1)));
        assert_eq!(compute_sold_trend(&[15.0], &[15.0]), Some((0.0, 1, 1)));
        assert_eq!(compute_sold_trend(&[], &[10.0]), None);
        assert_eq!(compute_sold_trend(&[20.0], &[]), None);
        assert_eq!(compute_sold_trend(&[20.0], &[0.0]), None);
    }

    #[test]
    fn sold_trend_map_classifies_daily_weekly_and_monthly_horizons() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 19).unwrap();
        let rows = vec![
            // Card 1 (Daily): Dec 19 vs Dec 18 -> +50% (1d:NM:EN), EN beats JP tie.
            obs(1, "NM", "EN", "2026-12-19", 150.0),
            obs(1, "NM", "EN", "2026-12-18", 100.0),
            obs(1, "NM", "JP", "2026-12-19", 80.0),
            obs(1, "NM", "JP", "2026-12-18", 100.0),
            // Card 2 (Weekly): last 7d [Dec 13..19] vs prior 7d [Dec 6..12] -> +25% (7d:NM:EN).
            obs(2, "NM", "EN", "2026-12-16", 125.0),
            obs(2, "NM", "EN", "2026-12-10", 100.0),
            // Card 3 (Monthly): last 30d vs prior 30d -> -20% (30d:ALL).
            obs(3, "ALL", "ALL", "2026-12-05", 80.0),
            obs(3, "ALL", "ALL", "2026-11-10", 100.0),
            // Card 4 (Flat daily cascades to Weekly): Dec 19 == Dec 18 (100), prior week 80 -> +25% (7d:NM:EN).
            obs(4, "NM", "EN", "2026-12-19", 100.0),
            obs(4, "NM", "EN", "2026-12-18", 100.0),
            obs(4, "NM", "EN", "2026-12-10", 80.0),
            // Card 5 (90d lookback fallback): traded Nov 25 and Oct 10 -> +10% (30d:NM:JP).
            obs(5, "NM", "JP", "2026-11-25", 110.0),
            obs(5, "NM", "JP", "2026-10-10", 100.0),
            // Card 6: only one day -> skipped.
            obs(6, "NM", "EN", "2026-12-19", 100.0),
        ];
        let map = sold_trend_map(&rows, Some(today));

        let c1 = map.get(&1).expect("card 1 daily");
        assert_eq!(c1.pct, 50.0);
        assert_eq!(c1.facet, "1d:NM:EN");
        assert_eq!(c1.window_days, 1);

        let c2 = map.get(&2).expect("card 2 weekly");
        assert_eq!(c2.pct, 25.0);
        assert_eq!(c2.facet, "7d:NM:EN");
        assert_eq!(c2.window_days, 7);

        let c3 = map.get(&3).expect("card 3 monthly");
        assert_eq!(c3.pct, -20.0);
        assert_eq!(c3.facet, "30d:ALL");
        assert_eq!(c3.window_days, 30);

        let c4 = map
            .get(&4)
            .expect("card 4 cascades from flat daily to weekly");
        assert_eq!(c4.pct, 25.0);
        assert_eq!(c4.facet, "7d:NM:EN");
        assert_eq!(c4.window_days, 7);

        let c5 = map.get(&5).expect("card 5 monthly within 90d");
        assert_eq!(c5.pct, 10.0);
        assert_eq!(c5.facet, "30d:NM:JP");
        assert_eq!(c5.window_days, 30);

        assert!(!map.contains_key(&6));
    }

    /// One blueprint sold in English, Japanese and Chinese, plus the cross-language
    /// `ALL` facet the pooled query always reads: a language-scoped request answers
    /// with its own language only, never with the pooled or the foreign median.
    fn language_scoped_rows() -> Vec<SoldDayObservation> {
        vec![
            // 1: EN +200->150 (+50%), JP 100->80 (-20%), ALL 100->200 (+100%).
            obs(1, "NM", "EN", "2026-12-19", 150.0),
            obs(1, "NM", "EN", "2026-12-18", 100.0),
            obs(1, "NM", "JP", "2026-12-19", 80.0),
            obs(1, "NM", "JP", "2026-12-18", 100.0),
            obs(1, "ALL", "ALL", "2026-12-19", 200.0),
            obs(1, "ALL", "ALL", "2026-12-18", 100.0),
            // 2: ZH beats its ZHT alias on rank; EN is a different market.
            obs(2, "NM", "ZH", "2026-12-19", 60.0),
            obs(2, "NM", "ZH", "2026-12-18", 50.0),
            obs(2, "NM", "ZHT", "2026-12-19", 90.0),
            obs(2, "NM", "ZHT", "2026-12-18", 100.0),
            obs(2, "NM", "EN", "2026-12-19", 500.0),
            obs(2, "NM", "EN", "2026-12-18", 100.0),
            // 3: sold only as ZHT, so a Chinese request has to reach for the alias.
            obs(3, "NM", "ZHT", "2026-12-19", 45.0),
            obs(3, "NM", "ZHT", "2026-12-18", 90.0),
            obs(3, "NM", "EN", "2026-12-19", 500.0),
            obs(3, "NM", "EN", "2026-12-18", 100.0),
        ]
    }

    #[test]
    fn sold_trend_map_for_lang_keeps_one_language_and_drops_the_pooled_facet() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 19).unwrap();
        let rows = language_scoped_rows();

        let jp = sold_trend_map_for_lang(&rows, Some(today), Some("JP"));
        let c1 = jp.get(&1).expect("japanese trend for card 1");
        assert_eq!(c1.pct, -20.0);
        assert_eq!(c1.facet, "1d:NM:JP");
        assert_eq!(c1.latest_median_pkn, 80.0);
        // No English or pooled row leaked into a Japanese answer.
        assert_eq!(jp.len(), 1);
        assert!(!jp.contains_key(&2) && !jp.contains_key(&3));

        let en = sold_trend_map_for_lang(&rows, Some(today), Some("EN"));
        let c1 = en.get(&1).expect("english trend for card 1");
        assert_eq!(c1.pct, 50.0);
        assert_eq!(c1.facet, "1d:NM:EN");
        assert_eq!(c1.latest_median_pkn, 150.0);
        assert_eq!(en.get(&3).expect("english reaches card 3").pct, 400.0);
        assert_eq!(en.len(), 3);

        let zh = sold_trend_map_for_lang(&rows, Some(today), Some(" zh "));
        let c2 = zh.get(&2).expect("chinese trend for card 2");
        assert_eq!(c2.pct, 20.0);
        assert_eq!(c2.facet, "1d:NM:ZH");
        assert_eq!(c2.latest_median_pkn, 60.0);
        // ZHT is the same market spelled the other way, so a Chinese-only
        // printing still gets its own trend instead of none.
        let c3 = zh.get(&3).expect("ZHT counts as chinese");
        assert_eq!(c3.pct, -50.0);
        assert_eq!(c3.facet, "1d:NM:ZHT");
        assert_eq!(c3.latest_median_pkn, 45.0);
        assert_eq!(zh.len(), 2);
    }

    #[test]
    fn sold_trend_map_is_the_unscoped_call_of_its_language_variant() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 19).unwrap();
        let rows = language_scoped_rows();
        assert_eq!(
            sold_trend_map(&rows, Some(today)),
            sold_trend_map_for_lang(&rows, Some(today), None)
        );
        // Unscoped, the primary language order still decides and ALL stays a
        // fallback: nothing about the existing callers changed.
        let map = sold_trend_map(&rows, Some(today));
        assert_eq!(map.get(&1).expect("card 1").facet, "1d:NM:EN");
        assert_eq!(map.get(&2).expect("card 2").facet, "1d:NM:EN");
        assert_eq!(map.get(&3).expect("card 3").facet, "1d:NM:EN");
    }

    #[test]
    fn a_pooled_blueprint_stays_unscoped_only() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 19).unwrap();
        let rows = vec![
            obs(9, "ALL", "ALL", "2026-12-19", 200.0),
            obs(9, "ALL", "ALL", "2026-12-18", 100.0),
        ];
        assert!(sold_trend_map(&rows, Some(today))
            .get(&9)
            .expect("pooled trend")
            .facet
            .ends_with(":ALL"));
        for lang in ["EN", "JP", "ZH"] {
            assert!(sold_trend_map_for_lang(&rows, Some(today), Some(lang)).is_empty());
        }
    }

    #[test]
    fn apply_sold_trends_stamps_camel_and_snake_and_pokemon_public_ids() {
        let mut trends = HashMap::new();
        trends.insert(
            42,
            SoldTrend {
                pct: 12.5,
                recent_days: 2,
                baseline_days: 3,
                facet: "7d:NM:EN".into(),
                window_days: 7,
                latest_median_pkn: 2400.0,
                latest_day: NaiveDate::from_ymd_opt(2026, 12, 19).unwrap(),
                observed_days: 5,
                language_rank: 0,
            },
        );
        let rows = vec![
            json!({"card_id": 84, "ct_id": 42}),
            json!({"card_id": 84, "blueprint_id": 42}),
            json!({"card_id": 100, "ct_id": 50}),
        ];
        let out = apply_sold_trends(&rows, &trends);
        assert_eq!(out[0]["trendPct"], 12.5);
        assert_eq!(out[0]["trendFacet"], "7d:NM:EN");
        assert_eq!(out[1]["trendPct"], 12.5);
        assert!(out[2].get("trendPct").is_none());
        // 2400 PKN * 0.005 = 12 EUR, the honest "Last sold" figure.
        assert_eq!(out[0]["medianSoldEur"], 12.0);
        assert_eq!(out[1]["medianSoldEur"], 12.0);
        assert!(out[2].get("medianSoldEur").is_none());

        let mut pub_cards = vec![json!({"id": "84"}), json!({"id": "100"})];
        apply_sold_trends_to_pokemon_public_cards(&mut pub_cards, &trends);
        assert_eq!(pub_cards[0]["trendFacet"], "7d:NM:EN");
        assert_eq!(pub_cards[0]["medianSoldEur"], 12.0);
        assert!(pub_cards[1].get("trendFacet").is_none());
        assert!(pub_cards[1].get("medianSoldEur").is_none());
    }

    #[test]
    fn median_sold_eur_never_overwrites_a_real_median_and_never_fabricates_one() {
        let mut trends = HashMap::new();
        trends.insert(
            42,
            SoldTrend {
                pct: 4.0,
                recent_days: 2,
                baseline_days: 2,
                facet: "1d:NM:EN".into(),
                window_days: 1,
                latest_median_pkn: 2400.0,
                latest_day: NaiveDate::from_ymd_opt(2026, 12, 19).unwrap(),
                observed_days: 3,
                language_rank: 0,
            },
        );
        // A published median stays: this is a fallback, not an overwrite.
        let rows = vec![
            json!({"card_id": 84, "ct_id": 42, "medianSoldEur": 3.5}),
            json!({"card_id": 85, "ct_id": 42, "median_sold_eur": 0}),
        ];
        let out = apply_sold_trends(&rows, &trends);
        assert_eq!(out[0]["medianSoldEur"], 3.5);
        assert_eq!(out[1]["medianSoldEur"], 12.0);

        // No positive median: nothing is stamped, so the tile keeps saying
        // "No offers" instead of inventing a sold price.
        let mut zero = trends.clone();
        if let Some(trend) = zero.get_mut(&42) {
            trend.latest_median_pkn = 0.0;
        }
        let out = apply_sold_trends(&[json!({"card_id": 84, "ct_id": 42})], &zero);
        assert!(out[0].get("medianSoldEur").is_none());
        assert_eq!(median_sold_eur(0.0), None);
        assert_eq!(median_sold_eur(f64::NAN), None);
        assert_eq!(median_sold_eur(200.0), Some(1.0));
    }

    #[test]
    fn apply_sold_trends_snake_stamps_the_snake_case_median() {
        let mut trends = HashMap::new();
        trends.insert(
            42,
            SoldTrend {
                pct: 4.0,
                recent_days: 2,
                baseline_days: 2,
                facet: "1d:NM:EN".into(),
                window_days: 1,
                latest_median_pkn: 2400.0,
                latest_day: NaiveDate::from_ymd_opt(2026, 12, 19).unwrap(),
                observed_days: 3,
                language_rank: 0,
            },
        );
        let mut rows = vec![json!({"card_id": 84, "ct_id": 42})];
        apply_sold_trends_snake(&mut rows, &trends);
        assert_eq!(rows[0]["trend_facet"], "1d:NM:EN");
        assert_eq!(rows[0]["median_sold_eur"], 12.0);
        assert!(rows[0].get("medianSoldEur").is_none());
    }

    #[test]
    fn sold_trends_carry_the_latest_day_median() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 19).unwrap();
        let rows = vec![
            obs(7, "NM", "EN", "2026-12-19", 150.0),
            obs(7, "NM", "EN", "2026-12-18", 100.0),
            obs(8, "ALL", "ALL", "2026-12-16", 90.0),
            obs(8, "ALL", "ALL", "2026-12-10", 120.0),
        ];
        let map = sold_trend_map(&rows, Some(today));
        assert_eq!(map.get(&7).expect("card 7").latest_median_pkn, 150.0);
        assert_eq!(map.get(&8).expect("card 8").latest_median_pkn, 90.0);
    }

    #[test]
    fn sold_trends_sql_quotes_literals_and_avoids_full_table_scan() {
        let sql = sold_trends_sql();
        assert!(sql.contains("'NM'::text as scope"));
        assert!(sql.contains("'ALL'::text as scope"));
        assert!(sql.contains("('EN', 'JP', 'ZH')"));
        assert!(sql.contains("current_date - 90"));
        assert!(!sql.contains("max(observed_day)"));
    }
}
