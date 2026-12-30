//! Shared batch live-quote loader (`public.marketplace_tile_quote`).
//!
//! One cross-game Postgres read stamps active ungraded asks (`askListingId`,
//! `askPricePkn`, `askCondition`, `askLanguage`, `offers`) and open buy-order
//! bids (`bidPkn`, `bids`, `bidCondition`, `bidLanguage`) onto tile rows across
//! every browse desk (sets, artists, version sets, satellite homes, search,
//! suggest) and their `build-lists` snapshots.
//!
//! `marketplace_user_listings` and `marketplace_buy_orders` live in the primary
//! Pokémon marketplace database (`state.api.read()` / `state.db`), keyed by
//! cross-game `card_id`. Callers for satellite games MUST pass that primary
//! pool so native/imported satellite listings are quoted too.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

use serde_json::Value;
use sqlx::PgPool;

use super::js;

/// The nine batch quote keys, as `public.marketplace_tile_quote` names its SQL
/// columns and as `CardTile` / `tile-quote.js` reads them in camelCase.
pub const TILE_QUOTE_FIELDS: [(&str, &str); 9] = [
    ("ask_listing_id", "askListingId"),
    ("ask_price_pkn", "askPricePkn"),
    ("ask_condition", "askCondition"),
    ("ask_language", "askLanguage"),
    ("offers", "offers"),
    ("bid_pkn", "bidPkn"),
    ("bids", "bids"),
    ("bid_condition", "bidCondition"),
    ("bid_language", "bidLanguage"),
];

const WARN_EVERY_SECS: u64 = 60;

fn seconds_since_start() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs()
}

fn warn_due(last: &AtomicU64, now_secs: u64, every_secs: u64) -> bool {
    let claim = now_secs + 1;
    let stored = last.load(Ordering::Relaxed);
    if stored != 0 && claim.saturating_sub(stored) < every_secs {
        return false;
    }
    last.compare_exchange(stored, claim, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
}

fn missing_relation_or_function(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|e| matches!(e.code().as_deref(), Some("42P01") | Some("42883")))
}

fn row_card_id(row: &Value) -> Option<String> {
    let raw = row
        .get("card_id")
        .or_else(|| row.get("id"))
        .filter(|v| !v.is_null())?;
    let id = match raw {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if i > 0 {
                    i.to_string()
                } else {
                    return None;
                }
            } else if let Some(u) = n.as_u64() {
                if u > 0 {
                    u.to_string()
                } else {
                    return None;
                }
            } else {
                let f = n.as_f64()?;
                if f.is_finite() && f > 0.0 && f.fract() == 0.0 {
                    (f as i64).to_string()
                } else {
                    return None;
                }
            }
        }
        _ => return None,
    };
    (!id.is_empty()).then_some(id)
}

/// Extract unique, non-empty public card id strings from a slice of tile rows.
pub fn collect_card_ids(rows: &[Value]) -> Vec<String> {
    let mut seen = HashSet::with_capacity(rows.len());
    let mut ids = Vec::with_capacity(rows.len());
    for row in rows {
        if let Some(id) = row_card_id(row) {
            if seen.insert(id.clone()) {
                ids.push(id);
            }
        }
    }
    ids
}

/// Batch-read live asks and bids for `public_ids` from
/// `public.marketplace_tile_quote($1::text[])`.
///
/// The quote read is fail-open: a missing function/table, a statement past the
/// 300 ms server-side cap, or any transient error returns `None` (rate-limited
/// warning) so browse desks never fail when the quote scan degrades.
pub async fn read_tile_quotes(pool: &PgPool, public_ids: &[String]) -> Option<Vec<Value>> {
    let mut seen = HashSet::with_capacity(public_ids.len());
    let deduped: Vec<&str> = public_ids
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && seen.insert(*s))
        .collect();
    if deduped.is_empty() {
        return Some(Vec::new());
    }
    match fetch_tile_quotes(pool, &deduped).await {
        Ok(rows) => Some(rows),
        Err(error) => {
            if !missing_relation_or_function(&error) {
                static WARNED_AT: AtomicU64 = AtomicU64::new(0);
                static SUPPRESSED: AtomicU64 = AtomicU64::new(0);
                if warn_due(&WARNED_AT, seconds_since_start(), WARN_EVERY_SECS) {
                    let suppressed = SUPPRESSED.swap(0, Ordering::Relaxed);
                    tracing::warn!(error = %error, suppressed, "tile quote read skipped");
                } else {
                    SUPPRESSED.fetch_add(1, Ordering::Relaxed);
                }
            }
            None
        }
    }
}

async fn fetch_tile_quotes(pool: &PgPool, public_ids: &[&str]) -> Result<Vec<Value>, sqlx::Error> {
    // 300 ms server-side statement cap scoped to this transaction so a slow
    // scan is cancelled rather than stalling the HTTP response.
    let mut tx = pool.begin().await?;
    sqlx::query("set local statement_timeout='300ms'")
        .execute(&mut *tx)
        .await?;
    let rows = sqlx::query_scalar::<_, sqlx::types::Json<Value>>(
        "select to_jsonb(q) from public.marketplace_tile_quote($1::text[]) q",
    )
    .bind(public_ids)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(rows.into_iter().map(|r| r.0).collect())
}

/// Stamp non-null snake_case quote columns onto raw catalog rows (before
/// `react_card::to_react_cards` or `pokoin_catalog::react_record`).
pub fn apply_tile_quotes_snake(rows: &mut [Value], quotes: &[Value]) {
    if rows.is_empty() || quotes.is_empty() {
        return;
    }
    let by_id: HashMap<String, &Value> = quotes
        .iter()
        .filter_map(|q| Some((row_card_id(q)?, q)))
        .collect();
    for row in rows.iter_mut() {
        let Some(id) = row_card_id(row) else {
            continue;
        };
        let Some(q) = by_id.get(&id) else {
            continue;
        };
        let Some(obj) = row.as_object_mut() else {
            continue;
        };
        for (snake, _) in TILE_QUOTE_FIELDS {
            if let Some(value) = q.get(snake).filter(|v| !v.is_null()) {
                obj.insert(snake.to_string(), value.clone());
            }
        }
    }
}

/// Stamp non-null camelCase quote fields directly onto tile rows that bypass
/// `to_react_card` (such as `/api/marketplace-artist-cards`).
pub fn apply_tile_quotes_camel(rows: &mut [Value], quotes: &[Value]) {
    if rows.is_empty() || quotes.is_empty() {
        return;
    }
    let by_id: HashMap<String, &Value> = quotes
        .iter()
        .filter_map(|q| Some((row_card_id(q)?, q)))
        .collect();
    for row in rows.iter_mut() {
        let Some(id) = row_card_id(row) else {
            continue;
        };
        let Some(q) = by_id.get(&id) else {
            continue;
        };
        let Some(obj) = row.as_object_mut() else {
            continue;
        };
        for (snake, camel) in TILE_QUOTE_FIELDS {
            let Some(value) = q.get(snake).filter(|v| !v.is_null()) else {
                continue;
            };
            let is_numeric = matches!(snake, "ask_price_pkn" | "offers" | "bid_pkn" | "bids");
            if is_numeric {
                let n = js::number(Some(value));
                if n.is_finite() {
                    obj.insert(camel.to_string(), js::js_json_number(n));
                }
            } else {
                let text = js::js_string(value);
                if !text.is_empty() {
                    obj.insert(camel.to_string(), Value::String(text));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::shared::react_card;

    #[test]
    fn collect_card_ids_deduplicates_and_skips_invalid() {
        let rows = vec![
            json!({"card_id": 561928}),
            json!({"card_id": "561928"}),
            json!({"id": "551514"}),
            json!({"card_id": 0}),
            json!({"card_id": ""}),
            json!({}),
        ];
        assert_eq!(collect_card_ids(&rows), vec!["561928", "551514"]);
    }

    #[test]
    fn apply_tile_quotes_snake_flows_through_to_react_card() {
        let mut rows = vec![
            json!({"card_id": 561928, "ct_id": 1001, "name": "Pineco"}),
            json!({"card_id": 561926, "ct_id": 1002, "name": "Scyther"}),
        ];
        let quotes = vec![json!({
            "card_id": "561928",
            "ask_listing_id": "cb3721f8-f356-4fc3-92c5-f30770289b08",
            "ask_price_pkn": 19.00,
            "ask_condition": "NM",
            "ask_language": "IT",
            "offers": 3,
            "bid_pkn": null,
            "bid_condition": null,
            "bid_language": null,
            "bids": 0
        })];
        apply_tile_quotes_snake(&mut rows, &quotes);
        let cards = react_card::to_react_cards(&rows);

        assert_eq!(
            cards[0]["askListingId"],
            json!("cb3721f8-f356-4fc3-92c5-f30770289b08")
        );
        assert_eq!(cards[0]["askPricePkn"], json!(19));
        assert_eq!(cards[0]["askCondition"], json!("NM"));
        assert_eq!(cards[0]["askLanguage"], json!("IT"));
        assert_eq!(cards[0]["offers"], json!(3));
        assert!(cards[0].get("bidPkn").is_none());

        // Unquoted card carries no ask or bid keys so tile renders "Last sold".
        assert!(cards[1].get("askListingId").is_none());
        assert!(cards[1].get("askPricePkn").is_none());
        assert!(cards[1].get("bidPkn").is_none());
    }

    #[test]
    fn apply_tile_quotes_camel_stamps_artist_rows_without_fabricating_nulls() {
        let mut rows = vec![
            json!({"card_id": 551514, "name": "Turtwig"}),
            json!({"card_id": 551516, "name": "Grotle"}),
        ];
        let quotes = vec![json!({
            "card_id": "551514",
            "ask_listing_id": "07d113fc-cd56-4344-b153-573eb0c90675",
            "ask_price_pkn": 71.00,
            "ask_condition": "LP",
            "ask_language": "EN",
            "offers": 1,
            "bid_pkn": 55.5,
            "bid_condition": "NM",
            "bid_language": "EN",
            "bids": 2
        })];
        apply_tile_quotes_camel(&mut rows, &quotes);

        assert_eq!(
            rows[0]["askListingId"],
            json!("07d113fc-cd56-4344-b153-573eb0c90675")
        );
        assert_eq!(rows[0]["askPricePkn"], json!(71));
        assert_eq!(rows[0]["askCondition"], json!("LP"));
        assert_eq!(rows[0]["askLanguage"], json!("EN"));
        assert_eq!(rows[0]["offers"], json!(1));
        assert_eq!(rows[0]["bidPkn"], json!(55.5));
        assert_eq!(rows[0]["bidCondition"], json!("NM"));
        assert_eq!(rows[0]["bidLanguage"], json!("EN"));
        assert_eq!(rows[0]["bids"], json!(2));

        assert!(rows[1].get("askListingId").is_none());
        assert!(rows[1].get("askPricePkn").is_none());
    }
}
