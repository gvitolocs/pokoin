//! Daily sold-median price-diff computation over `public.cardtrader_sold_daily`.
//!
//! Faithful Rust port of `sold_trend` / `sold_trend_map` from
//! `scripts/sync-marketplace-rails.py` so every TCG (Pokémon and all satellite
//! games) computes identical daily `trendPct`, `trendRecentDays`,
//! `trendBaselineDays`, and `trendFacet` values for homepage tiles and
//! `sortTopMoversFirst`.

use std::collections::HashMap;

use chrono::{Duration, NaiveDate};
use serde_json::{json, Value};
use sqlx::PgPool;

use super::{js, sql_json, table_presence};

/// Comparison granularity in days: 1-day (latest sale day vs prior sale day).
pub const TREND_WINDOW_DAYS: i64 = 1;
/// Trailing calendar days searched for a card's latest two distinct sale days.
pub const TREND_LOOKBACK_DAYS: i64 = 30;
/// Minimum distinct positive sale days required on each side of the daily diff.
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
    latest_day: NaiveDate,
    observed_days: usize,
    language_rank: usize,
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

/// Bucket `(blueprint_id, scope, language, day, median_pkn)` observations into
/// `{blueprint_id: SoldTrend}` using the daily price-diff rule: latest distinct
/// positive sale day vs immediately preceding distinct positive sale day within
/// the trailing `TREND_LOOKBACK_DAYS` calendar days ending at `anchor`.
pub fn sold_trend_map(
    rows: &[SoldDayObservation],
    today: Option<NaiveDate>,
) -> HashMap<i64, SoldTrend> {
    let mut latest: Option<NaiveDate> = None;
    let mut valid: Vec<&SoldDayObservation> = Vec::with_capacity(rows.len());
    for row in rows {
        if row.blueprint_id <= 0 || !row.median_pkn.is_finite() || row.median_pkn <= 0.0 {
            continue;
        }
        let scope = row.scope.trim().to_ascii_uppercase();
        let lang = row.language.trim().to_ascii_uppercase();
        if scope == TREND_CONDITION {
            if language_rank(&lang).is_none() {
                continue;
            }
        } else if scope != TREND_FALLBACK_FACET {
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
        let (latest_day, latest_pkn) = days[0];
        let (_prev_day, prev_pkn) = days[1];
        let Some((pct, recent_days, baseline_days)) =
            compute_sold_trend(&[latest_pkn], &[prev_pkn])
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
                    facet: format!("{TREND_WINDOW_DAYS}d:{TREND_FALLBACK_FACET}"),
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
            facet: format!("{TREND_WINDOW_DAYS}d:{TREND_CONDITION}:{lang}"),
            latest_day,
            observed_days,
            language_rank: rank,
        };
        let replace = match near_mint.get(&bp_id) {
            None => true,
            Some(prev) => {
                (
                    candidate.latest_day,
                    candidate.observed_days,
                    std::cmp::Reverse(candidate.language_rank),
                ) > (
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

/// Fast indexed read of trailing `TREND_LOOKBACK_DAYS` daily medians for a
/// small batch of blueprint IDs (`cardtrader_sold_daily_blueprint_day_idx`).
pub async fn read_sold_trends(
    pool: &PgPool,
    blueprint_ids: &[i64],
) -> Result<HashMap<i64, SoldTrend>, sqlx::Error> {
    let mut ids: Vec<i64> = blueprint_ids.iter().copied().filter(|id| *id > 0).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    if table_presence::presence(pool, "public.cardtrader_sold_daily").await
        != table_presence::Presence::Present
    {
        return Ok(HashMap::new());
    }

    let lookback_span = TREND_LOOKBACK_DAYS - 1;
    let sql = format!(
        "
      with latest as (
        select max(observed_day) as day
        from public.cardtrader_sold_daily
      ),
      raw as (
        select
          d.blueprint_id,
          upper(btrim(d.condition)) as cond,
          upper(btrim(d.language)) as lang,
          d.observed_day,
          d.median_pkn
        from public.cardtrader_sold_daily d
        join latest l on d.observed_day >= l.day - {lookback_span}
        where d.blueprint_id = any($1::bigint[])
          and coalesce(d.graded, false) = false
          and coalesce(d.reverse, false) = false
          and coalesce(d.first_edition, false) = false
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
    );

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
    Ok(sold_trend_map(&observations, None))
}

/// Overlay `trendPct`, `trendRecentDays`, `trendBaselineDays`, and `trendFacet`
/// onto candidate rows keyed by `ct_id`.
pub fn apply_sold_trends(rows: &[Value], trends: &HashMap<i64, SoldTrend>) -> Vec<Value> {
    if trends.is_empty() {
        return rows.to_vec();
    }
    rows.iter()
        .map(|row| {
            let bp = js::number(js::get(row, "ct_id"));
            if !js::is_safe_integer(bp) || bp <= 0.0 {
                return row.clone();
            }
            let Some(trend) = trends.get(&(bp as i64)) else {
                return row.clone();
            };
            let mut obj = row.as_object().cloned().unwrap_or_default();
            obj.insert("trendPct".into(), js::js_json_number(trend.pct));
            obj.insert("trendRecentDays".into(), json!(trend.recent_days));
            obj.insert("trendBaselineDays".into(), json!(trend.baseline_days));
            obj.insert("trendFacet".into(), json!(trend.facet));
            Value::Object(obj)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obs(bp: i64, scope: &str, lang: &str, day: &str, pkn: f64) -> SoldDayObservation {
        SoldDayObservation {
            blueprint_id: bp,
            scope: scope.to_string(),
            language: lang.to_string(),
            day: NaiveDate::parse_from_str(day, "%Y-%m-%d").unwrap(),
            median_pkn: pkn,
        }
    }

    #[test]
    fn compute_sold_trend_computes_daily_price_diff() {
        assert_eq!(compute_sold_trend(&[120.0], &[100.0]), Some((20.0, 1, 1)));
        assert_eq!(compute_sold_trend(&[10.0], &[20.0]), Some((-50.0, 1, 1)));
        assert_eq!(compute_sold_trend(&[15.0], &[15.0]), Some((0.0, 1, 1)));
        assert_eq!(compute_sold_trend(&[], &[10.0]), None);
        assert_eq!(compute_sold_trend(&[20.0], &[]), None);
        assert_eq!(compute_sold_trend(&[20.0], &[0.0]), None);
    }

    #[test]
    fn sold_trend_map_uses_latest_vs_previous_day_and_facet_priority() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
        let rows = vec![
            // Card 1: EN and JP both traded Dec 15 & Dec 14 -> EN tie-break wins (+50%),
            // ignoring older Dec 10 price (50.0).
            obs(1, "NM", "EN", "2026-12-15", 150.0),
            obs(1, "NM", "EN", "2026-12-14", 100.0),
            obs(1, "NM", "EN", "2026-12-10", 50.0),
            obs(1, "NM", "JP", "2026-12-15", 200.0),
            obs(1, "NM", "JP", "2026-12-14", 100.0),
            obs(1, "NM", "JP", "2026-12-10", 80.0),
            // Card 2: NM has only 1 day (too thin), ALL has 2 days (-25%)
            obs(2, "NM", "EN", "2026-12-15", 100.0),
            obs(2, "ALL", "ALL", "2026-12-15", 75.0),
            obs(2, "ALL", "ALL", "2026-12-13", 100.0),
            // Card 3: JP traded more recently (Dec 15) than EN (Dec 12) -> JP wins
            obs(3, "NM", "EN", "2026-12-12", 110.0),
            obs(3, "NM", "EN", "2026-12-11", 100.0),
            obs(3, "NM", "JP", "2026-12-15", 90.0),
            obs(3, "NM", "JP", "2026-12-14", 100.0),
        ];
        let map = sold_trend_map(&rows, Some(today));
        let c1 = map.get(&1).expect("card 1 trend");
        assert_eq!(c1.pct, 50.0);
        assert_eq!(c1.recent_days, 1);
        assert_eq!(c1.baseline_days, 1);
        assert_eq!(c1.facet, "1d:NM:EN");
        let c2 = map.get(&2).expect("card 2 fallback trend");
        assert_eq!(c2.pct, -25.0);
        assert_eq!(c2.facet, "1d:ALL");
        let c3 = map.get(&3).expect("card 3 fresher JP trend");
        assert_eq!(c3.pct, -10.0);
        assert_eq!(c3.facet, "1d:NM:JP");
    }
}
