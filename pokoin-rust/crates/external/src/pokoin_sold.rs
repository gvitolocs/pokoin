//! Pokoin's own sold prices (Firestore `marketplace_sales`) as a price source
//! of the price-check comp (`sources.pokoin.sold`).
//!
//! Sale docs are written by `sale_docs_from_order` (commerce): `cardId` (the
//! public card id, unique across games), `condition`, `language`, `quantity`,
//! `unitPricePkn`, `unitPriceEURCents` (EUR orders), `soldAt` (ISO string) and
//! `voided`. A sale is a comp only while it is not voided and not older than
//! [`WINDOW_DAYS`] days; its price is `unitPricePkn`, else `unitPriceEURCents`
//! × 2 (200 PKN = €1) for EUR orders.
//!
//! The last 90 days' sales are cached process-wide and refreshed at most once
//! per [`REFRESH_AFTER`] through one Firestore query (`soldAt >= now-90d`,
//! limit [`MAX_SALES`]); concurrent callers share one refresh, and a failed
//! refresh keeps serving the previous load.

use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::error::ApiResult;
use crate::firebase::FirestoreStore;
use crate::price_check::condition_key;

/// The Firestore collection the order flow writes sale docs to.
pub const SALES_COLLECTION: &str = "marketplace_sales";
/// Only sales of the last 90 days are comps.
pub const WINDOW_DAYS: i64 = 90;
/// One refresh query reads at most this many docs.
pub const MAX_SALES: u32 = 50_000;
/// The cache is refreshed when the last load is older than this.
pub const REFRESH_AFTER: Duration = Duration::from_secs(600);

const DAY_MS: i64 = 86_400_000;

/// One parsed sale doc: the facets a comp is keyed by and its price in PKN.
#[derive(Clone, Debug, PartialEq)]
pub struct PokoinSale {
    pub card_id: String,
    pub condition: String,
    pub language: String,
    pub price_pkn: f64,
}

fn number(value: Option<&Value>) -> Option<f64> {
    match value? {
        Value::Number(n) => n.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|n| n.is_finite())
}

/// One `marketplace_sales` doc as a [`PokoinSale`], or `None` when it is not a
/// comp: voided, `soldAt` unparsable or older than 90 days, no card id, or no
/// positive price (`unitPricePkn`, else `unitPriceEURCents` × 2).
pub fn sale_from_doc(doc: &Value, now_ms: i64) -> Option<PokoinSale> {
    if doc.get("voided").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let sold_at = doc.get("soldAt").and_then(Value::as_str)?;
    let sold_ms = crate::time_util::ms_from_iso(sold_at)?;
    if now_ms - sold_ms > WINDOW_DAYS * DAY_MS {
        return None;
    }
    let card_id = doc
        .get("cardId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())?
        .to_string();
    let price_pkn = match number(doc.get("unitPricePkn")).filter(|v| *v > 0.0) {
        Some(pkn) => pkn,
        None => number(doc.get("unitPriceEURCents")).filter(|v| *v > 0.0).map(|cents| cents * 2.0)?,
    };
    let condition = condition_key(doc.get("condition").and_then(Value::as_str).unwrap_or(""));
    let language = doc
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_uppercase();
    Some(PokoinSale { card_id, condition, language, price_pkn })
}

/// `now - 90 days` as the ISO string the `soldAt >= …` query filters on.
pub fn window_start_iso() -> String {
    crate::time_util::iso_from_ms(crate::time_util::now_ms() - WINDOW_DAYS * DAY_MS)
}

#[derive(Default)]
struct Cache {
    sales: Vec<PokoinSale>,
    loaded_at: Option<Instant>,
    refreshing: bool,
}

fn cache() -> &'static RwLock<Cache> {
    static CACHE: OnceLock<RwLock<Cache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn refresh_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(Default::default)
}

fn fresh(guard: &Cache) -> bool {
    guard.loaded_at.is_some_and(|at| at.elapsed() < REFRESH_AFTER)
}

/// The outcome of a load: the sales to price with, or that there never was a
/// load (the source is then `unavailable`).
pub enum SoldFeed {
    Available(Vec<PokoinSale>),
    Unavailable,
}

impl SoldFeed {
    pub fn as_slice(&self) -> Option<&[PokoinSale]> {
        match self {
            SoldFeed::Available(sales) => Some(sales),
            SoldFeed::Unavailable => None,
        }
    }
}

/// Parse docs into sales and make them the current load. Returns how many
/// docs became sales.
pub fn absorb(docs: &[Value]) -> usize {
    let now = crate::time_util::now_ms();
    let sales: Vec<PokoinSale> = docs.iter().filter_map(|doc| sale_from_doc(doc, now)).collect();
    let count = sales.len();
    let mut guard = cache().write().unwrap_or_else(|poisoned| poisoned.into_inner());
    guard.sales = sales;
    guard.loaded_at = Some(Instant::now());
    count
}

/// The cached sales when the last load is still fresh, else `None`.
pub fn cached_fresh() -> Option<Vec<PokoinSale>> {
    let guard = cache().read().unwrap_or_else(|poisoned| poisoned.into_inner());
    fresh(&guard).then(|| guard.sales.clone())
}

/// Load the last 90 days' sales through `load` (one query returning the raw
/// docs), unless the cache is fresh. Concurrent callers share one refresh
/// (the lock is held across the query); on error the previous load keeps
/// serving, and with no previous load the feed is `Unavailable`.
pub async fn recent_from<Fut>(load: Fut) -> SoldFeed
where
    Fut: std::future::Future<Output = ApiResult<Vec<Value>>>,
{
    if let Some(sales) = cached_fresh() {
        return SoldFeed::Available(sales);
    }
    let _guard = refresh_lock().lock().await;
    if let Some(sales) = cached_fresh() {
        return SoldFeed::Available(sales);
    }
    match load.await {
        Ok(docs) => {
            absorb(&docs);
            match cached_fresh() {
                Some(sales) => SoldFeed::Available(sales),
                None => SoldFeed::Unavailable,
            }
        }
        Err(error) => {
            tracing::warn!(error = %error, "pokoin sold feed refresh failed; serving the previous load");
            let guard = cache().read().unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.loaded_at.is_some() {
                SoldFeed::Available(guard.sales.clone())
            } else {
                SoldFeed::Unavailable
            }
        }
    }
}

/// Load through the external Firestore store: one `soldAt >= now-90d` query
/// over `marketplace_sales`.
pub async fn recent(store: &dyn FirestoreStore) -> SoldFeed {
    let since = window_start_iso();
    recent_from(async move {
        let docs = store
            .query_where_gte(SALES_COLLECTION, "soldAt", &since, MAX_SALES)
            .await?;
        Ok(docs.into_iter().map(|doc| doc.data).collect::<Vec<_>>())
    })
    .await
}

/// Non-blocking stale-while-revalidate variant of [`recent`]: once warm in RAM,
/// serves the cached snapshot in ~1µs and refreshes Firestore in the background
/// whenever [`REFRESH_AFTER`] elapses.
pub async fn recent_arc(store: Arc<dyn FirestoreStore>) -> SoldFeed {
    {
        let mut guard = cache()
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if fresh(&guard) {
            return SoldFeed::Available(guard.sales.clone());
        }
        if guard.loaded_at.is_some() {
            let stale = guard.sales.clone();
            if !guard.refreshing {
                guard.refreshing = true;
                let store_bg = store.clone();
                tokio::spawn(async move {
                    let since = window_start_iso();
                    let _ = recent_from(async move {
                        let docs = store_bg
                            .query_where_gte(SALES_COLLECTION, "soldAt", &since, MAX_SALES)
                            .await?;
                        Ok(docs.into_iter().map(|doc| doc.data).collect::<Vec<_>>())
                    })
                    .await;
                    let mut g = cache()
                        .write()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    g.refreshing = false;
                });
            }
            return SoldFeed::Available(stale);
        }
    }
    recent(store.as_ref()).await
}

#[cfg(test)]
pub fn clear_cache_for_test() {
    let mut guard = cache().write().unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = Cache::default();
}
