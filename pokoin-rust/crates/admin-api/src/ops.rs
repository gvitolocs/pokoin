//! `GET /api/ops/pokoin-overview` — read-only operator telemetry aggregate for
//! Secretary and Pokoin ops dashboards.
//!
//! Returns structured freshness SLOs for every price dump / pricer pipeline,
//! 24h & 7d visitor / search / UI-error signals, marketplace inventory & order
//! activity, and Postgres pool / connection health.
//!
//! Authentication:
//! - Service-to-service Bearer token matching `POKOIN_OPS_TOKEN` (preferred) or
//!   `POKOIN_CM_PROBE_TOKEN` (constant-time comparison), OR
//! - Firebase Admin Bearer token (same check as `/api/news-stats`).
//!
//! A caller gets the figures that are there and never waits for the slow ones.
//! Every figure is kept with its age; an old one is read again in the
//! background, by one refresh at a time, and only while somebody asks. The
//! figures that need a full read of a large table are read every ten minutes,
//! the rest every 30 s. `?fresh=1` waits for new numbers of the quick ones.

use std::{
    future::Future,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex as StdMutex, MutexGuard, PoisonError,
    },
    time::{Duration, Instant},
};

use axum::{
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::Response,
    routing::any,
    Router,
};
use chrono::{DateTime, SecondsFormat, Utc};
use pokoin_api_common::{http, RouteState};
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use tokio::{sync::Mutex, task::JoinHandle};

/// How old the quick figures may get before an answer starts a new read.
const QUICK_TTL: Duration = Duration::from_secs(30);
/// The same for the figures that read a whole table of millions of rows.
const SLOW_TTL: Duration = Duration::from_secs(600);
/// The longest a caller waits when nothing has been read since the start.
const FIRST_WAIT: Duration = Duration::from_secs(2);
const CACHE_CONTROL: [(&str, &str); 1] = [("cache-control", "private, no-store")];

/// SLO freshness thresholds (seconds) per data pipeline.
const SLA_CT_FACETS_SECS: i64 = 30 * 3600;
const SLA_CT_SOLD_SECS: i64 = 36 * 3600;
const SLA_CM_GUIDE_SECS: i64 = 36 * 3600;
const SLA_CM_OFFERS_SECS: i64 = 24 * 3600;
const SLA_PRICING_GROUPS_SECS: i64 = 30 * 3600;
const SLA_FX_RATES_SECS: i64 = 96 * 3600;

static FIGURES: StdMutex<Figures> = StdMutex::new(Figures::empty());
static QUICK: Refresh = Refresh::new();
static SLOW: Refresh = Refresh::new();

/// One background read at a time. The lock is held by the running read, so a
/// read that panics or is dropped lets the next one start.
struct Refresh {
    running: Mutex<()>,
    finished: AtomicU64,
}

impl Refresh {
    const fn new() -> Self {
        Self {
            running: Mutex::const_new(()),
            finished: AtomicU64::new(0),
        }
    }

    /// Starts `read` in the background, or does nothing when one is running.
    fn start(
        &'static self,
        read: impl Future<Output = ()> + Send + 'static,
    ) -> Option<JoinHandle<()>> {
        let guard = self.running.try_lock().ok()?;
        Some(tokio::spawn(async move {
            let _guard = guard;
            read.await;
            self.finished.fetch_add(1, Ordering::Release);
        }))
    }

    /// New numbers for a caller who asked for them: waits for the read that is
    /// running, else does `read`. It goes on when the caller leaves.
    async fn renew(&'static self, read: impl Future<Output = ()> + Send + 'static) {
        let seen = self.finished.load(Ordering::Acquire);
        let task = tokio::spawn(async move {
            let _guard = self.running.lock().await;
            if self.finished.load(Ordering::Acquire) == seen {
                read.await;
                self.finished.fetch_add(1, Ordering::Release);
            }
        });
        let _ = task.await;
    }

    /// Until no read is running.
    async fn idle(&self) {
        drop(self.running.lock().await);
    }

    fn is_running(&self) -> bool {
        self.running.try_lock().is_err()
    }
}

/// A dump's last good figure, and whether the read after it failed.
#[derive(Clone, Default)]
struct Kept {
    metric: Option<DumpMetric>,
    failed: bool,
}

impl Kept {
    const NONE: Self = Self {
        metric: None,
        failed: false,
    };

    fn take(&mut self, id: &str, res: Result<DumpMetric, sqlx::Error>) {
        match res {
            Ok(metric) => {
                *self = Self {
                    metric: Some(metric),
                    failed: false,
                }
            }
            Err(err) => {
                tracing::warn!(dump = id, error = %err, "pokoin-overview dump query failed");
                self.failed = true;
            }
        }
    }
}

struct Figures {
    dumps: [Kept; DUMPS.len()],
    users: Option<Value>,
    marketplace: Option<Value>,
    database: Option<Value>,
    quick_at: Option<(Instant, DateTime<Utc>)>,
    slow_at: Option<Instant>,
}

impl Figures {
    const fn empty() -> Self {
        Self {
            dumps: [Kept::NONE; DUMPS.len()],
            users: None,
            marketplace: None,
            database: None,
            quick_at: None,
            slow_at: None,
        }
    }
}

fn figures() -> MutexGuard<'static, Figures> {
    FIGURES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Id, label and freshness target per dump, in the order of the answer.
const DUMPS: [(&str, &str, i64); 6] = [
    (
        "cardtrader_facet_prices",
        "CardTrader Facet Prices",
        SLA_CT_FACETS_SECS,
    ),
    (
        "cardtrader_sold_daily",
        "CardTrader Sold Daily",
        SLA_CT_SOLD_SECS,
    ),
    (
        "cardmarket_price_guide",
        "Cardmarket Price Guide",
        SLA_CM_GUIDE_SECS,
    ),
    (
        "cardmarket_offer_minimums",
        "Cardmarket Offer Minimums",
        SLA_CM_OFFERS_SECS,
    ),
    (
        "pricing_groups_daily",
        "Daily Auto-Pricer",
        SLA_PRICING_GROUPS_SECS,
    ),
    ("fx_rates_daily", "ECB FX Rates", SLA_FX_RATES_SECS),
];
const CT_FACETS: usize = 0;
const CT_SOLD: usize = 1;
const CM_GUIDE: usize = 2;
const CM_OFFERS: usize = 3;
const PRICING_GROUPS: usize = 4;
const FX_RATES: usize = 5;

async fn read_quick(pool: PgPool) {
    let (sold, groups, rates, users, marketplace, database) = tokio::join!(
        query_ct_sold(&pool),
        query_pricing_groups(&pool),
        query_fx_rates(&pool),
        query_users(&pool),
        query_marketplace(&pool),
        query_database(&pool),
    );
    let mut kept = figures();
    kept.dumps[CT_SOLD].take(DUMPS[CT_SOLD].0, sold);
    kept.dumps[PRICING_GROUPS].take(DUMPS[PRICING_GROUPS].0, groups);
    kept.dumps[FX_RATES].take(DUMPS[FX_RATES].0, rates);
    for (part, slot, res) in [
        ("users", 0, users),
        ("marketplace", 1, marketplace),
        ("database", 2, database),
    ] {
        match res {
            Ok(value) => match slot {
                0 => kept.users = Some(value),
                1 => kept.marketplace = Some(value),
                _ => kept.database = Some(value),
            },
            Err(err) => {
                tracing::warn!(part, error = %err, "pokoin-overview query failed, last figures kept");
            }
        }
    }
    kept.quick_at = Some((Instant::now(), Utc::now()));
}

/// One after another: together they would keep the disk busy for everyone else.
async fn read_slow(pool: PgPool) {
    let facets = query_ct_facets(&pool).await;
    figures().dumps[CT_FACETS].take(DUMPS[CT_FACETS].0, facets);
    let offers = query_cm_offer_minimums(&pool).await;
    figures().dumps[CM_OFFERS].take(DUMPS[CM_OFFERS].0, offers);
    let guide = query_cm_price_guide(&pool).await;
    let mut kept = figures();
    kept.dumps[CM_GUIDE].take(DUMPS[CM_GUIDE].0, guide);
    kept.slow_at = Some(Instant::now());
}

/// One row of a slow query, stopped by the database after 20 s.
async fn slow_row(pool: &PgPool, sql: &'static str) -> Result<sqlx::postgres::PgRow, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET LOCAL statement_timeout = '20s'")
        .execute(&mut *tx)
        .await?;
    let row = sqlx::query(sql).fetch_one(&mut *tx).await?;
    tx.commit().await?;
    Ok(row)
}

pub fn routes() -> Router<RouteState> {
    Router::new().route("/api/ops/pokoin-overview", any(handle))
}

/// Constant-time byte comparison for bearer secrets.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() || a.is_empty() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let raw = headers.get("authorization")?.to_str().ok()?.trim();
    let token = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))?
        .trim();
    if token.is_empty() {
        None
    } else {
        Some(token)
    }
}

/// Accepts either a configured service token (`POKOIN_OPS_TOKEN`, falling back to
/// `POKOIN_CM_PROBE_TOKEN`) or a verified Firebase Admin caller.
async fn is_authorized(state: &RouteState, headers: &HeaderMap) -> bool {
    if let Some(provided) = extract_bearer(headers) {
        for var in ["POKOIN_OPS_TOKEN", "POKOIN_CM_PROBE_TOKEN"] {
            if let Ok(expected) = std::env::var(var) {
                let expected = expected.trim();
                if !expected.is_empty()
                    && constant_time_eq(provided.as_bytes(), expected.as_bytes())
                {
                    return true;
                }
            }
        }
    }
    let Ok(claims) = state.require_user(headers).await else {
        return false;
    };
    let admin_claim = claims
        .extra
        .get("admin")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    crate::analytics::news_stats::caller_is_admin(state, &claims.uid, admin_claim).await
}

/// Evaluate a pipeline's freshness status against its SLO.
/// - `ok`: age <= `sla_secs`
/// - `warn`: `sla_secs` < age <= 2 * `sla_secs`
/// - `crit`: age > 2 * `sla_secs` or no timestamp recorded
pub(crate) fn evaluate_dump_status(age_secs: Option<i64>, sla_secs: i64) -> &'static str {
    let Some(age) = age_secs else {
        return "crit";
    };
    if age <= sla_secs {
        "ok"
    } else if age <= sla_secs.saturating_mul(2) {
        "warn"
    } else {
        "crit"
    }
}

pub(crate) fn compute_overall(dumps: &[Value], ui_errors_24h: i64) -> (&'static str, Vec<Value>) {
    let mut attention = Vec::new();
    let mut worst = "ok";

    for dump in dumps {
        let status = dump
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let id = dump.get("id").and_then(Value::as_str).unwrap_or("dump");
        let label = dump.get("label").and_then(Value::as_str).unwrap_or(id);
        let age_secs = dump.get("age_secs").and_then(Value::as_i64);
        let sla_secs = dump
            .get("sla_secs")
            .and_then(Value::as_i64)
            .unwrap_or(86_400);
        if status == "crit" || status == "warn" {
            let sev = if status == "crit" { "crit" } else { "warn" };
            if sev == "crit" {
                worst = "down";
            } else if worst == "ok" {
                worst = "degraded";
            }
            let summary = match age_secs {
                Some(age) => format!(
                    "Last update {:.1}h ago (SLO {:.0}h)",
                    age as f64 / 3600.0,
                    sla_secs as f64 / 3600.0
                ),
                None => "No recent rows recorded".to_owned(),
            };
            attention.push(json!({
                "id": format!("dump:{id}"),
                "severity": sev,
                "title": format!("{label} stale"),
                "summary": summary,
            }));
        }
    }

    if ui_errors_24h >= 250 {
        if worst == "ok" {
            worst = "degraded";
        }
        attention.push(json!({
            "id": "users:ui_errors_24h",
            "severity": "warn",
            "title": "Elevated client UI errors",
            "summary": format!("{ui_errors_24h} error_shown events in the last 24h"),
        }));
    }

    (worst, attention)
}

fn format_ts(ts: Option<DateTime<Utc>>) -> Value {
    ts.map_or(Value::Null, |t| {
        Value::String(t.to_rfc3339_opts(SecondsFormat::Secs, true))
    })
}

fn age_from(now: DateTime<Utc>, ts: Option<DateTime<Utc>>) -> Option<i64> {
    ts.map(|t| (now - t).num_seconds().max(0))
}

#[derive(Clone, Default)]
struct DumpMetric {
    rows_total: i64,
    rows_24h: Option<i64>,
    games_count: Option<i64>,
    latest_at: Option<DateTime<Utc>>,
    detail: Option<String>,
}

async fn query_ct_facets(pool: &PgPool) -> Result<DumpMetric, sqlx::Error> {
    // The primary key starts with `game`: stepping from one game to the next reads one entry per game.
    let row = slow_row(
        pool,
        "WITH RECURSIVE games AS ( \
           (SELECT game FROM public.cardtrader_facet_prices ORDER BY game LIMIT 1) \
           UNION ALL \
           SELECT (SELECT f.game FROM public.cardtrader_facet_prices f WHERE f.game > g.game ORDER BY f.game LIMIT 1) \
             FROM games g WHERE g.game IS NOT NULL) \
         SELECT \
           COALESCE((SELECT reltuples::bigint FROM pg_class WHERE oid = 'public.cardtrader_facet_prices'::regclass), 0) AS est_rows, \
           (SELECT max(refreshed_at) FROM public.cardtrader_facet_prices) AS max_ts, \
           (SELECT count(game) FROM games) AS games_cnt",
    )
    .await?;
    Ok(DumpMetric {
        rows_total: row.try_get::<i64, _>("est_rows").unwrap_or(0).max(0),
        rows_24h: None,
        games_count: Some(row.try_get::<i64, _>("games_cnt").unwrap_or(0)),
        latest_at: row.try_get("max_ts").ok().flatten(),
        detail: None,
    })
}

async fn query_ct_sold(pool: &PgPool) -> Result<DumpMetric, sqlx::Error> {
    let row = sqlx::query(
        "SELECT \
           COALESCE((SELECT reltuples::bigint FROM pg_class WHERE oid = 'public.cardtrader_sold_daily'::regclass), 0) AS est_rows, \
           (SELECT max(refreshed_at) FROM public.cardtrader_sold_daily \
             WHERE observed_day = (SELECT max(observed_day) FROM public.cardtrader_sold_daily)) AS max_ts, \
           (SELECT max(observed_day)::text FROM public.cardtrader_sold_daily) AS max_day",
    )
    .fetch_one(pool)
    .await?;
    let max_day: Option<String> = row.try_get("max_day").ok().flatten();
    Ok(DumpMetric {
        rows_total: row.try_get::<i64, _>("est_rows").unwrap_or(0).max(0),
        rows_24h: None,
        games_count: None,
        latest_at: row.try_get("max_ts").ok().flatten(),
        detail: max_day.map(|d| format!("latest day {d}")),
    })
}

async fn query_cm_price_guide(pool: &PgPool) -> Result<DumpMetric, sqlx::Error> {
    let row = slow_row(
        pool,
        "SELECT \
           COALESCE((SELECT reltuples::bigint FROM pg_class WHERE oid = 'public.cardmarket_price_guide'::regclass), 0) AS est_rows, \
           (SELECT max(loaded_at) FROM public.cardmarket_price_guide \
             WHERE day = (SELECT max(day) FROM public.cardmarket_price_guide)) AS max_ts, \
           (SELECT max(day)::text FROM public.cardmarket_price_guide) AS max_day",
    )
    .await?;
    let max_day: Option<String> = row.try_get("max_day").ok().flatten();
    Ok(DumpMetric {
        rows_total: row.try_get::<i64, _>("est_rows").unwrap_or(0).max(0),
        rows_24h: None,
        games_count: None,
        latest_at: row.try_get("max_ts").ok().flatten(),
        detail: max_day.map(|d| format!("latest day {d}")),
    })
}

async fn query_cm_offer_minimums(pool: &PgPool) -> Result<DumpMetric, sqlx::Error> {
    // Both figures in one read of the table.
    let row = slow_row(
        pool,
        "SELECT \
           COALESCE((SELECT reltuples::bigint FROM pg_class WHERE oid = 'public.cardmarket_offer_minimums'::regclass), 0) AS est_rows, \
           max(observed_at) AS max_ts, \
           count(*) FILTER (WHERE observed_at >= now() - interval '24 hours') AS rows_24h \
         FROM public.cardmarket_offer_minimums",
    )
    .await?;
    Ok(DumpMetric {
        rows_total: row.try_get::<i64, _>("est_rows").unwrap_or(0).max(0),
        rows_24h: Some(row.try_get::<i64, _>("rows_24h").unwrap_or(0)),
        games_count: None,
        latest_at: row.try_get("max_ts").ok().flatten(),
        detail: None,
    })
}

async fn query_pricing_groups(pool: &PgPool) -> Result<DumpMetric, sqlx::Error> {
    let row = sqlx::query(
        "SELECT \
           count(*) AS total_groups, \
           count(*) FILTER (WHERE auto_daily) AS auto_daily_groups, \
           max(last_applied_at) FILTER (WHERE auto_daily) AS max_ts \
         FROM public.seller_pricing_groups",
    )
    .fetch_one(pool)
    .await?;
    let total = row.try_get::<i64, _>("total_groups").unwrap_or(0);
    let auto_daily = row.try_get::<i64, _>("auto_daily_groups").unwrap_or(0);
    Ok(DumpMetric {
        rows_total: total,
        rows_24h: Some(auto_daily),
        games_count: None,
        latest_at: row.try_get("max_ts").ok().flatten(),
        detail: Some(format!("{auto_daily} auto-daily of {total} groups")),
    })
}

async fn query_fx_rates(pool: &PgPool) -> Result<DumpMetric, sqlx::Error> {
    let row = sqlx::query(
        "SELECT \
           count(*) AS total_rows, \
           max(loaded_at) AS max_ts, \
           max(day)::text AS max_day \
         FROM public.fx_rates_daily",
    )
    .fetch_one(pool)
    .await?;
    let max_day: Option<String> = row.try_get("max_day").ok().flatten();
    Ok(DumpMetric {
        rows_total: row.try_get::<i64, _>("total_rows").unwrap_or(0),
        rows_24h: None,
        games_count: None,
        latest_at: row.try_get("max_ts").ok().flatten(),
        detail: max_day.map(|d| format!("latest ECB day {d}")),
    })
}

async fn query_users(pool: &PgPool) -> Result<Value, sqlx::Error> {
    let ux_row = sqlx::query(
        "SELECT \
           count(distinct session_id) FILTER (WHERE occurred_at >= now() - interval '24 hours' AND session_id IS NOT NULL) AS sessions_24h, \
           count(distinct session_id) FILTER (WHERE session_id IS NOT NULL) AS sessions_7d, \
           count(distinct visitor_id) FILTER (WHERE occurred_at >= now() - interval '24 hours' AND visitor_id IS NOT NULL) AS visitors_24h, \
           count(distinct visitor_id) FILTER (WHERE visitor_id IS NOT NULL) AS visitors_7d, \
           count(*) FILTER (WHERE occurred_at >= now() - interval '24 hours' AND signed_in) AS signed_in_24h, \
           count(*) FILTER (WHERE signed_in) AS signed_in_7d, \
           count(*) FILTER (WHERE occurred_at >= now() - interval '24 hours' AND event_type = 'page_view') AS pv_24h, \
           count(*) FILTER (WHERE occurred_at >= now() - interval '24 hours' AND event_type = 'page_view' AND session_id IS NOT NULL) AS human_pv_24h, \
           count(*) FILTER (WHERE event_type = 'page_view') AS pv_7d, \
           count(*) FILTER (WHERE occurred_at >= now() - interval '24 hours' AND event_type = 'search_submitted') AS searches_24h, \
           count(*) FILTER (WHERE event_type = 'search_submitted') AS searches_7d, \
           count(*) FILTER (WHERE occurred_at >= now() - interval '24 hours' AND event_type = 'search_submitted' AND COALESCE((metadata->>'resultCount')::int, 1) = 0) AS zero_res_24h, \
           count(*) FILTER (WHERE occurred_at >= now() - interval '24 hours' AND event_type = 'error_shown') AS errors_24h, \
           count(*) FILTER (WHERE event_type = 'error_shown') AS errors_7d, \
           count(*) FILTER (WHERE occurred_at >= now() - interval '24 hours' AND event_type = 'cart_add') AS cart_adds_24h, \
           count(*) FILTER (WHERE occurred_at >= now() - interval '24 hours' AND event_type = 'listing_started') AS listing_starts_24h \
         FROM public.marketplace_ux_events \
         WHERE occurred_at >= now() - interval '7 days'",
    )
    .fetch_one(pool)
    .await?;

    let card_row = sqlx::query(
        "SELECT \
           count(*) FILTER (WHERE event_type = 'view') AS card_views_24h, \
           count(*) FILTER (WHERE event_type = 'click') AS card_clicks_24h \
         FROM public.marketplace_card_events \
         WHERE occurred_at >= now() - interval '24 hours'",
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    let top_searches_rows = sqlx::query(
        "SELECT trim(metadata->>'query') AS q, count(*) AS cnt \
         FROM public.marketplace_ux_events \
         WHERE occurred_at >= now() - interval '7 days' \
           AND event_type = 'search_submitted' \
           AND nullif(trim(metadata->>'query'), '') IS NOT NULL \
         GROUP BY 1 \
         ORDER BY 2 DESC, 1 ASC \
         LIMIT 8",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let top_searches: Vec<Value> = top_searches_rows
        .iter()
        .filter_map(|r| {
            let q: Option<String> = r.try_get("q").ok().flatten();
            let q = q?.trim().to_owned();
            if q.is_empty() || q.len() > 80 {
                return None;
            }
            let cnt = r.try_get::<i64, _>("cnt").unwrap_or(0);
            Some(json!({ "query": q, "count": cnt }))
        })
        .collect();

    Ok(json!({
        "sessions_24h": ux_row.try_get::<i64, _>("sessions_24h").unwrap_or(0),
        "sessions_7d": ux_row.try_get::<i64, _>("sessions_7d").unwrap_or(0),
        "visitors_24h": ux_row.try_get::<i64, _>("visitors_24h").unwrap_or(0),
        "visitors_7d": ux_row.try_get::<i64, _>("visitors_7d").unwrap_or(0),
        "signed_in_events_24h": ux_row.try_get::<i64, _>("signed_in_24h").unwrap_or(0),
        "signed_in_events_7d": ux_row.try_get::<i64, _>("signed_in_7d").unwrap_or(0),
        "page_views_24h": ux_row.try_get::<i64, _>("pv_24h").unwrap_or(0),
        "human_page_views_24h": ux_row.try_get::<i64, _>("human_pv_24h").unwrap_or(0),
        "page_views_7d": ux_row.try_get::<i64, _>("pv_7d").unwrap_or(0),
        "card_views_24h": card_row.as_ref().and_then(|r| r.try_get::<i64, _>("card_views_24h").ok()).unwrap_or(0),
        "card_clicks_24h": card_row.as_ref().and_then(|r| r.try_get::<i64, _>("card_clicks_24h").ok()).unwrap_or(0),
        "searches_24h": ux_row.try_get::<i64, _>("searches_24h").unwrap_or(0),
        "searches_7d": ux_row.try_get::<i64, _>("searches_7d").unwrap_or(0),
        "zero_result_searches_24h": ux_row.try_get::<i64, _>("zero_res_24h").unwrap_or(0),
        "ui_errors_24h": ux_row.try_get::<i64, _>("errors_24h").unwrap_or(0),
        "ui_errors_7d": ux_row.try_get::<i64, _>("errors_7d").unwrap_or(0),
        "cart_adds_24h": ux_row.try_get::<i64, _>("cart_adds_24h").unwrap_or(0),
        "listing_starts_24h": ux_row.try_get::<i64, _>("listing_starts_24h").unwrap_or(0),
        "top_searches_7d": top_searches,
    }))
}

async fn query_marketplace(pool: &PgPool) -> Result<Value, sqlx::Error> {
    let listings_row = sqlx::query(
        "SELECT \
           count(*) FILTER (WHERE status = 'active') AS active_listings, \
           count(distinct seller_uid) FILTER (WHERE status = 'active') AS active_sellers, \
           count(*) FILTER (WHERE created_at >= now() - interval '24 hours') AS added_24h \
         FROM public.marketplace_user_listings",
    )
    .fetch_one(pool)
    .await?;

    let buy_orders = sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM public.marketplace_buy_orders WHERE status = 'open'",
    )
    .fetch_one(pool)
    .await
    .unwrap_or(0);

    let orders_row = sqlx::query(
        "SELECT \
           count(*) FILTER (WHERE created_at >= now() - interval '24 hours') AS orders_24h, \
           count(*) FILTER (WHERE created_at >= now() - interval '7 days') AS orders_7d \
         FROM public.channel_orders",
    )
    .fetch_optional(pool)
    .await
    .ok()
    .flatten();

    Ok(json!({
        "active_listings": listings_row.try_get::<i64, _>("active_listings").unwrap_or(0),
        "active_sellers": listings_row.try_get::<i64, _>("active_sellers").unwrap_or(0),
        "listings_added_24h": listings_row.try_get::<i64, _>("added_24h").unwrap_or(0),
        "open_buy_orders": buy_orders,
        "channel_orders_24h": orders_row.as_ref().and_then(|r| r.try_get::<i64, _>("orders_24h").ok()).unwrap_or(0),
        "channel_orders_7d": orders_row.as_ref().and_then(|r| r.try_get::<i64, _>("orders_7d").ok()).unwrap_or(0),
    }))
}

async fn query_database(pool: &PgPool) -> Result<Value, sqlx::Error> {
    let row = sqlx::query(
        "SELECT \
           count(*) FILTER (WHERE state = 'active') AS active_conn, \
           count(*) AS total_conn, \
           current_setting('max_connections')::int AS max_conn, \
           pg_database_size(current_database()) AS db_bytes \
         FROM pg_stat_activity \
         WHERE datname = current_database()",
    )
    .fetch_one(pool)
    .await?;

    Ok(json!({
        "read_pool_size": pool.size(),
        "read_pool_idle": pool.num_idle() as u32,
        "pg_active_connections": row.try_get::<i64, _>("active_conn").unwrap_or(0),
        "pg_total_connections": row.try_get::<i64, _>("total_conn").unwrap_or(0),
        "pg_max_connections": row.try_get::<i32, _>("max_conn").unwrap_or(0),
        "pg_database_size_bytes": row.try_get::<i64, _>("db_bytes").unwrap_or(0),
    }))
}

fn dump_json((id, label, sla_secs): (&str, &str, i64), now: DateTime<Utc>, kept: &Kept) -> Value {
    let Some(m) = &kept.metric else {
        let (status, detail) = if kept.failed {
            ("crit", "query_failed")
        } else {
            ("unknown", "loading")
        };
        return json!({
            "id": id,
            "label": label,
            "status": status,
            "rows_total": 0,
            "rows_24h": Value::Null,
            "games_count": Value::Null,
            "latest_at": Value::Null,
            "age_secs": Value::Null,
            "sla_secs": sla_secs,
            "detail": detail,
        });
    };
    let age = age_from(now, m.latest_at);
    let detail = if kept.failed {
        Some("last good, refresh failed".to_owned())
    } else {
        m.detail.clone()
    };
    json!({
        "id": id,
        "label": label,
        "status": evaluate_dump_status(age, sla_secs),
        "rows_total": m.rows_total,
        "rows_24h": m.rows_24h,
        "games_count": m.games_count,
        "latest_at": format_ts(m.latest_at),
        "age_secs": age,
        "sla_secs": sla_secs,
        "detail": detail,
    })
}

/// The answer from what is known at `now`.
fn overview(kept: &Figures, now: DateTime<Utc>, refreshing: bool, release: &str) -> Value {
    let dumps: Vec<Value> = DUMPS
        .iter()
        .zip(&kept.dumps)
        .map(|(dump, figure)| dump_json(*dump, now, figure))
        .collect();
    let part = |value: &Option<Value>| value.clone().unwrap_or_else(|| json!({}));
    let users = part(&kept.users);
    let ui_errors_24h = users
        .get("ui_errors_24h")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let (overall, attention) = compute_overall(&dumps, ui_errors_24h);
    json!({
        "ok": true,
        "generated_at": kept.quick_at.map_or(now, |(_, at)| at).to_rfc3339_opts(SecondsFormat::Secs, true),
        "refreshing": refreshing,
        "release": release,
        "overall": overall,
        "attention": attention,
        "dumps": dumps,
        "users": users,
        "marketplace": part(&kept.marketplace),
        "database": part(&kept.database),
    })
}

pub(crate) async fn handle(
    State(state): State<RouteState>,
    method: Method,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if method != Method::GET {
        return http::json_with(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({ "error": "Method not allowed." }),
            &[("allow", "GET")],
        );
    }

    if !is_authorized(&state, &headers).await {
        return http::json_with(
            StatusCode::UNAUTHORIZED,
            json!({ "error": "Operator authentication required." }),
            &CACHE_CONTROL,
        );
    }

    let query = http::Query::from_uri(&uri);
    let fresh = matches!(
        query.first("fresh").map(str::trim),
        Some("1" | "true" | "yes")
    );

    let (quick_at, slow_at) = {
        let kept = figures();
        (kept.quick_at.map(|(at, _)| at), kept.slow_at)
    };
    let old = |at: Option<Instant>, ttl: Duration| at.is_none_or(|at| at.elapsed() >= ttl);
    let pool = state.api.read();
    if old(slow_at, SLOW_TTL) {
        SLOW.start(read_slow(pool.clone()));
    }
    if fresh {
        QUICK.renew(read_quick(pool.clone())).await;
    } else if old(quick_at, QUICK_TTL) {
        QUICK.start(read_quick(pool.clone()));
        if quick_at.is_none() {
            let _ = tokio::time::timeout(FIRST_WAIT, QUICK.idle()).await;
        }
    }

    let release = std::env::var("POKOIN_RELEASE")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| "unknown".to_owned());
    let refreshing = QUICK.is_running() || SLOW.is_running();
    let payload = overview(&figures(), Utc::now(), refreshing, &release);
    http::json_with(StatusCode::OK, payload, &CACHE_CONTROL)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_time_eq_rejects_empty_and_mismatches() {
        assert!(!constant_time_eq(b"", b""));
        assert!(!constant_time_eq(b"abc", b"ab"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(constant_time_eq(b"secret-token-123", b"secret-token-123"));
    }

    #[test]
    fn dump_status_evaluates_ok_warn_and_crit_thresholds() {
        assert_eq!(evaluate_dump_status(Some(0), 86_400), "ok");
        assert_eq!(evaluate_dump_status(Some(86_400), 86_400), "ok");
        assert_eq!(evaluate_dump_status(Some(86_401), 86_400), "warn");
        assert_eq!(evaluate_dump_status(Some(172_800), 86_400), "warn");
        assert_eq!(evaluate_dump_status(Some(172_801), 86_400), "crit");
        assert_eq!(evaluate_dump_status(None, 86_400), "crit");
    }

    #[test]
    fn overall_escalates_for_stale_dumps_and_ui_errors() {
        let ok_dumps = vec![json!({
            "id": "ct", "label": "CT", "status": "ok", "age_secs": 1000, "sla_secs": 86_400
        })];
        let (overall, attn) = compute_overall(&ok_dumps, 10);
        assert_eq!(overall, "ok");
        assert!(attn.is_empty());

        let (overall_err, attn_err) = compute_overall(&ok_dumps, 300);
        assert_eq!(overall_err, "degraded");
        assert_eq!(attn_err.len(), 1);

        let crit_dumps = vec![json!({
            "id": "cm", "label": "CM", "status": "crit", "age_secs": 200_000, "sla_secs": 86_400
        })];
        let (overall_crit, attn_crit) = compute_overall(&crit_dumps, 0);
        assert_eq!(overall_crit, "down");
        assert_eq!(attn_crit.len(), 1);
    }
    fn refresh() -> &'static Refresh {
        Box::leak(Box::new(Refresh::new()))
    }

    #[tokio::test(start_paused = true)]
    async fn callers_together_start_one_read_and_do_not_wait_for_it() {
        let gate = refresh();
        let reads = std::sync::Arc::new(AtomicU64::new(0));
        let started = (0..10)
            .filter_map(|_| {
                let reads = reads.clone();
                gate.start(async move {
                    tokio::time::sleep(Duration::from_secs(19)).await;
                    reads.fetch_add(1, Ordering::Relaxed);
                })
            })
            .count();
        assert_eq!((started, reads.load(Ordering::Relaxed)), (1, 0));
        assert!(gate.is_running());
        gate.idle().await;
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        assert!(!gate.is_running());
    }

    #[tokio::test(start_paused = true)]
    async fn a_read_that_panics_lets_the_next_one_start() {
        let gate = refresh();
        let read = gate.start(async { panic!("broken read") });
        assert!(read.expect("started").await.is_err());
        assert!(gate.start(async {}).is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn asking_for_new_numbers_joins_a_running_read() {
        let gate = refresh();
        gate.start(tokio::time::sleep(Duration::from_secs(5)));
        let own = std::sync::Arc::new(AtomicU64::new(0));
        let count = own.clone();
        gate.renew(async move {
            count.fetch_add(1, Ordering::Relaxed);
        })
        .await;
        assert_eq!(
            own.load(Ordering::Relaxed),
            0,
            "the running read was enough"
        );
        let count = own.clone();
        gate.renew(async move {
            count.fetch_add(1, Ordering::Relaxed);
        })
        .await;
        assert_eq!(own.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_figure_still_loading_is_unknown_and_raises_nothing() {
        let answer = overview(&Figures::empty(), Utc::now(), true, "r");
        assert_eq!(answer["overall"], "ok");
        assert_eq!(answer["attention"], json!([]));
        assert_eq!(answer["refreshing"], true);
        assert_eq!(answer["dumps"].as_array().map(Vec::len), Some(6));
        assert_eq!(answer["dumps"][0]["status"], "unknown");
        assert_eq!(answer["dumps"][0]["detail"], "loading");
    }

    #[test]
    fn a_failed_read_keeps_the_last_good_figure() {
        let now = Utc::now();
        let mut kept = Kept::default();
        kept.take("x", Err(sqlx::Error::PoolTimedOut));
        let never = dump_json(("x", "X", 3600), now, &kept);
        assert_eq!(
            (&never["status"], &never["detail"]),
            (&json!("crit"), &json!("query_failed"))
        );
        kept.take(
            "x",
            Ok(DumpMetric {
                rows_total: 7,
                latest_at: Some(now),
                ..DumpMetric::default()
            }),
        );
        kept.take("x", Err(sqlx::Error::PoolTimedOut));
        let after = dump_json(("x", "X", 3600), now, &kept);
        assert_eq!(after["status"], "ok");
        assert_eq!(after["rows_total"], 7);
        assert_eq!(after["detail"], "last good, refresh failed");
    }
}
