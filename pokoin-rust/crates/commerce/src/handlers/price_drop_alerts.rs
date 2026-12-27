//! Daily repricing price-drop alerts (>=10% single-day drop) delivered via Poko chat.
//!
//! When `pricer::run_daily` applies a group's new prices, any listing whose net
//! `price_pkn` dropped by at least [`DROP_ALERT_MIN_PCT`] (10%) is enriched with
//! cross-market insights + Poko's downball opinion, recorded in
//! `public.seller_pricing_drop_alerts`, and bundled into ONE Poko chat message
//! per seller (`poko_conversations/{uid}/events/{batch_id}`).
//!
//! The seller can review the alert card inside Poko chat (`ChatDock` / `/messages`)
//! with the live card price graph, cross-market insights, and Poko's opinion, then:
//! - **Keep**: acknowledge the new price (listing stays in its auto-daily group).
//! - **Restore old price**: restore `old_price_pkn` via `listings::update_listing_guarded`
//!   with `GroupGuard::Manual`, which syncs the restored price back to CardTrader AND
//!   removes the listing from its auto-daily pricing group so the next daily run does
//!   not immediately re-drop it.

use std::collections::{HashMap, HashSet};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use uuid::Uuid;

use crate::error::ApiError;
use crate::state::DomainState;

/// Minimum single-day percentage drop that triggers a Poko chat alert.
pub const DROP_ALERT_MIN_PCT: f64 = 10.0;

#[derive(Clone, Debug, PartialEq)]
pub struct DropCandidate {
    pub group_id: String,
    pub group_name: String,
    pub strategy_id: String,
    pub strategy_name: String,
    pub listing_id: Uuid,
    pub card_id: String,
    pub game: String,
    pub card_name: String,
    pub set_name: String,
    pub card_image_url: String,
    pub condition: String,
    pub language: String,
    pub old_price_pkn: f64,
    pub new_price_pkn: f64,
    pub drop_pct: f64,
    pub insights: Value,
}

fn is_table_missing(error: &sqlx::Error) -> bool {
    error.as_database_error().and_then(|e| e.code()).as_deref() == Some("42P01")
}

/// Percentage drop from `old_price_pkn` to `new_price_pkn` when it meets or
/// exceeds [`DROP_ALERT_MIN_PCT`] (10%). Returns `None` for price increases,
/// invalid/non-positive baselines, or drops smaller than 10%.
pub fn drop_pct(old_price_pkn: f64, new_price_pkn: f64) -> Option<f64> {
    if !old_price_pkn.is_finite() || !new_price_pkn.is_finite() {
        return None;
    }
    if old_price_pkn <= 0.0 || new_price_pkn < 0.0 || new_price_pkn >= old_price_pkn {
        return None;
    }
    let raw = ((old_price_pkn - new_price_pkn) / old_price_pkn) * 100.0;
    if raw + 1e-9 < DROP_ALERT_MIN_PCT {
        return None;
    }
    let rounded = (raw * 10.0).round() / 10.0;
    Some(rounded.max(DROP_ALERT_MIN_PCT))
}

fn num_json(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9.007_199_254_740_992e15 {
        json!(value as i64)
    } else if value.is_finite() {
        json!((value * 100.0).round() / 100.0)
    } else {
        json!(0)
    }
}

fn positive_pkn(entry: Option<&Value>) -> Option<f64> {
    let obj = entry?.as_object()?;
    for key in ["pkn", "grossPkn"] {
        if let Some(v) = obj.get(key).and_then(Value::as_f64) {
            if v.is_finite() && v > 0.0 {
                return Some((v * 100.0).round() / 100.0);
            }
        }
    }
    None
}

fn first_facet_pkn(map: Option<&Value>, keys: &[&str]) -> Option<f64> {
    let obj = map?.as_object()?;
    for key in keys {
        if let Some(v) = positive_pkn(obj.get(*key)) {
            return Some(v);
        }
    }
    None
}

fn first_facet_offers(map: Option<&Value>, keys: &[&str]) -> Option<i64> {
    let obj = map?.as_object()?;
    for key in keys {
        if let Some(n) = obj
            .get(*key)
            .and_then(|entry| entry.get("offers"))
            .and_then(Value::as_i64)
        {
            if n > 0 {
                return Some(n);
            }
        }
    }
    None
}

fn pct_vs_anchor(new_price: f64, anchor: f64) -> Option<f64> {
    if !new_price.is_finite() || !anchor.is_finite() || anchor <= 0.0 {
        return None;
    }
    let pct = ((new_price - anchor) / anchor) * 100.0;
    Some((pct * 10.0).round() / 10.0)
}

/// Build structured cross-market insights and Poko's downball opinion for a
/// 10%+ price drop. Poko's wording stays neutral (never names external
/// European marketplaces) and quotes concrete comparisons.
pub fn build_insights(
    old_price_pkn: f64,
    new_price_pkn: f64,
    drop_pct_val: f64,
    comp: Option<&Value>,
) -> Value {
    const FACET_KEYS: &[&str] = &["CLFE", "CLF", "CL", "CF", "C", ""];
    const STRICT_FACET_KEYS: &[&str] = &["CLFE", "CLF", "CL", "CF", "C"];
    const GUIDE_KEYS: &[&str] = &["F", ""];
    const US_KEYS: &[&str] = &["FE", "F", ""];

    let sources = comp.and_then(|c| c.get("sources"));

    let sold_median_pkn = first_facet_pkn(
        sources
            .and_then(|s| s.get("cardtrader"))
            .and_then(|c| c.get("sold")),
        FACET_KEYS,
    )
    .or_else(|| {
        first_facet_pkn(
            sources
                .and_then(|s| s.get("pokoin"))
                .and_then(|p| p.get("sold")),
            &["CL", "C", ""],
        )
    });

    let cm_offers = sources.and_then(|s| s.get("cardmarketoffers"));
    let cm_pro = first_facet_pkn(cm_offers.and_then(|m| m.get("pro")), STRICT_FACET_KEYS);
    let cm_priv = first_facet_pkn(cm_offers.and_then(|m| m.get("private")), STRICT_FACET_KEYS);
    let market_floor_pkn = match (cm_pro, cm_priv) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    let cm_guide = sources.and_then(|s| s.get("cardmarket"));
    let market_trend_pkn = first_facet_pkn(cm_guide.and_then(|g| g.get("trend")), GUIDE_KEYS);
    let market_avg30_pkn = first_facet_pkn(cm_guide.and_then(|g| g.get("avg30")), GUIDE_KEYS);

    let us_market_pkn = first_facet_pkn(
        sources
            .and_then(|s| s.get("tcgplayer"))
            .and_then(|t| t.get("market")),
        US_KEYS,
    );

    let active_offers = comp.and_then(|c| {
        first_facet_offers(c.get("ctMatch"), FACET_KEYS)
            .or_else(|| first_facet_offers(c.get("ctMatchZero"), FACET_KEYS))
            .or_else(|| {
                c.get("listingCount")
                    .and_then(Value::as_i64)
                    .filter(|n| *n > 0)
            })
    });

    let vs_sold_pct = sold_median_pkn.and_then(|s| pct_vs_anchor(new_price_pkn, s));
    let vs_floor_pct = market_floor_pkn.and_then(|f| pct_vs_anchor(new_price_pkn, f));
    let vs_trend_pct = market_trend_pkn
        .or(market_avg30_pkn)
        .and_then(|t| pct_vs_anchor(new_price_pkn, t));

    let thin_book = active_offers.is_some_and(|n| n <= 2);
    let deep_below_sold = vs_sold_pct.is_some_and(|p| p <= -15.0);
    let deep_below_floor = vs_floor_pct.is_some_and(|p| p <= -15.0);
    let deep_below_trend_thin =
        vs_trend_pct.is_some_and(|p| p <= -20.0) && active_offers.is_some_and(|n| n <= 3);
    let cliff_on_thin = drop_pct_val >= 25.0 && thin_book;

    let mut anchors_checked = 0usize;
    let mut anchors_aligned = 0usize;
    for pct in [vs_sold_pct, vs_floor_pct, vs_trend_pct]
        .into_iter()
        .flatten()
    {
        anchors_checked += 1;
        if pct >= -10.0 {
            anchors_aligned += 1;
        }
    }

    let (verdict, recommended_action, confidence, opinion) = if deep_below_sold
        || deep_below_floor
        || deep_below_trend_thin
        || cliff_on_thin
    {
        let mut reasons: Vec<String> = Vec::new();
        if let Some(p) = vs_sold_pct.filter(|p| *p <= -10.0) {
            reasons.push(format!("{:.0}% below recent sales", p.abs()));
        }
        if let Some(p) = vs_floor_pct.filter(|p| *p <= -10.0) {
            reasons.push(format!("{:.0}% below the broader market floor", p.abs()));
        } else if let Some(p) = vs_trend_pct.filter(|p| *p <= -15.0) {
            reasons.push(format!("{:.0}% below the 30-day market trend", p.abs()));
        }
        if let Some(n) = active_offers.filter(|n| *n <= 3) {
            let noun = if n == 1 { "offer" } else { "offers" };
            reasons.push(format!("only {n} active {noun} on this slice"));
        }
        let detail = if reasons.is_empty() {
            format!("a sharp -{drop_pct_val:.1}% single-day cliff")
        } else {
            reasons.join(" and ")
        };
        let conf = if (deep_below_sold && deep_below_floor)
            || (deep_below_sold && thin_book)
            || (deep_below_floor && thin_book)
        {
            "high"
        } else {
            "medium"
        };
        (
                "likely_downballed",
                "restore",
                conf,
                format!(
                    "Looks downballed — the new price sits {detail}. Restoring your old price avoids selling into a temporary lowball."
                ),
            )
    } else if thin_book {
        let n = active_offers.unwrap_or(1);
        let noun = if n == 1 { "offer" } else { "offers" };
        (
                "thin_market",
                "restore",
                "medium",
                format!(
                    "Thin market — only {n} active {noun} moved this price down by {drop_pct_val:.1}% with limited sales confirmation. Check the chart before keeping the cut."
                ),
            )
    } else if anchors_checked > 0 && anchors_aligned == anchors_checked {
        let depth = active_offers
            .map(|n| format!(" across {n} active offers"))
            .unwrap_or_default();
        let conf = if anchors_checked >= 2 || active_offers.is_some_and(|n| n >= 5) {
            "high"
        } else {
            "medium"
        };
        (
                "market_dip",
                "keep",
                conf,
                format!(
                    "Looks like a real market dip — broader market levels line up with your new price{depth}. Keeping it keeps your listing competitive."
                ),
            )
    } else {
        let rec = if drop_pct_val >= 20.0 {
            "restore"
        } else {
            "keep"
        };
        let hint = if old_price_pkn > 0.0 && drop_pct_val >= 20.0 {
            "Check the 3-month chart below — a 20%+ single-day drop with sparse comps is worth reviewing before keeping."
        } else {
            "Limited cross-market history for this exact condition and language — inspect the 3-month chart below to decide."
        };
        ("unclear", rec, "low", hint.to_string())
    };

    let mut out = json!({
        "verdict": verdict,
        "recommendedAction": recommended_action,
        "confidence": confidence,
        "opinion": opinion,
    });
    if let Some(v) = sold_median_pkn {
        out["soldMedianPkn"] = num_json(v);
    }
    if let Some(v) = market_floor_pkn {
        out["marketFloorPkn"] = num_json(v);
    }
    if let Some(v) = market_trend_pkn {
        out["marketTrendPkn"] = num_json(v);
    }
    if let Some(v) = market_avg30_pkn {
        out["marketAvg30Pkn"] = num_json(v);
    }
    if let Some(v) = us_market_pkn {
        out["usMarketPkn"] = num_json(v);
    }
    if let Some(n) = active_offers {
        out["activeOffers"] = json!(n);
    }
    if let Some(v) = vs_sold_pct {
        out["vsSoldPct"] = json!(v);
    }
    if let Some(v) = vs_floor_pct {
        out["vsMarketFloorPct"] = json!(v);
    }
    if let Some(v) = vs_trend_pct {
        out["vsTrendPct"] = json!(v);
    }
    out
}

/// Attach cross-market insights and Poko's downball opinion to each drop
/// candidate using full cross-market comps keyed by `listing_id`.
pub fn attach_insights(candidates: &mut [DropCandidate], comps: &HashMap<String, Value>) {
    for item in candidates {
        let key = item.listing_id.to_string();
        item.insights = build_insights(
            item.old_price_pkn,
            item.new_price_pkn,
            item.drop_pct,
            comps.get(&key),
        );
    }
}

/// Extract all applied plan entries from one `apply_group` result whose price
/// dropped by at least 10%. Entries that were skipped, left their group, or
/// failed to write are excluded.
pub fn collect_drop_candidates(apply_out: &Value) -> Vec<DropCandidate> {
    let applied_ids: HashSet<&str> = apply_out["appliedIds"]
        .as_array()
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if applied_ids.is_empty() {
        return Vec::new();
    }
    let group_id = apply_out["groupId"].as_str().unwrap_or("").to_string();
    let group_name = apply_out["groupName"].as_str().unwrap_or("").to_string();
    let strategy_id = apply_out["strategyId"].as_str().unwrap_or("").to_string();
    let strategy_name = apply_out["strategyName"].as_str().unwrap_or("").to_string();

    let mut drops = Vec::new();
    let Some(plan) = apply_out["plan"].as_array() else {
        return drops;
    };
    for entry in plan {
        let Some(id_str) = entry["listingId"].as_str() else {
            continue;
        };
        if !applied_ids.contains(id_str) {
            continue;
        }
        let Ok(listing_id) = Uuid::parse_str(id_str) else {
            continue;
        };
        let old_price = entry["current"].as_f64().unwrap_or(0.0);
        let new_price = entry["target"].as_f64().unwrap_or(0.0);
        let Some(pct) = drop_pct(old_price, new_price) else {
            continue;
        };
        let insights = build_insights(old_price, new_price, pct, None);
        drops.push(DropCandidate {
            group_id: group_id.clone(),
            group_name: group_name.clone(),
            strategy_id: strategy_id.clone(),
            strategy_name: strategy_name.clone(),
            listing_id,
            card_id: entry["cardId"].as_str().unwrap_or("").to_string(),
            game: entry["game"].as_str().unwrap_or("pokemon").to_string(),
            card_name: entry["cardName"].as_str().unwrap_or("").to_string(),
            set_name: entry["setName"].as_str().unwrap_or("").to_string(),
            card_image_url: entry["cardImageUrl"].as_str().unwrap_or("").to_string(),
            condition: entry["condition"].as_str().unwrap_or("NM").to_string(),
            language: entry["language"].as_str().unwrap_or("EN").to_string(),
            old_price_pkn: old_price,
            new_price_pkn: new_price,
            drop_pct: pct,
            insights,
        });
    }
    drops
}

/// Plain-text Poko summary for a batch of >=10% daily price drops (no markdown).
pub fn alert_text(candidates: &[DropCandidate]) -> String {
    let count = candidates.len();
    let downballed = candidates
        .iter()
        .filter(|item| item.insights["verdict"] == "likely_downballed")
        .count();
    let examples: Vec<String> = candidates
        .iter()
        .take(4)
        .map(|item| {
            let name = if item.card_name.trim().is_empty() {
                "Listing"
            } else {
                item.card_name.trim()
            };
            format!("{name} (-{:.1}%)", item.drop_pct)
        })
        .collect();
    let sample = if examples.is_empty() {
        String::new()
    } else if count > examples.len() {
        format!(
            " ({}, and {} more)",
            examples.join(", "),
            count - examples.len()
        )
    } else {
        format!(" ({})", examples.join(", "))
    };
    let noun = if count == 1 { "listing" } else { "listings" };
    let flag_note = if downballed > 0 {
        let verb = if downballed == 1 { "looks" } else { "look" };
        format!(" {downballed} {verb} downballed.")
    } else {
        String::new()
    };
    format!(
        "Daily repricing lowered {count} {noun} by 10% or more{sample}.{flag_note} Open any card below to inspect its chart, market insights, and my take."
    )
}

fn candidate_to_card(item: &DropCandidate) -> Value {
    let path = if item.card_id.is_empty() {
        String::new()
    } else if item.game.is_empty() || item.game == "pokemon" {
        format!("/marketplace/en/cards/{}", item.card_id)
    } else {
        format!("/{}/marketplace/en/cards/{}", item.game, item.card_id)
    };
    json!({
        "kind": "card",
        "cardId": item.card_id,
        "name": item.card_name,
        "cardName": item.card_name,
        "setName": item.set_name,
        "condition": item.condition,
        "language": item.language,
        "canonicalPath": path,
        "path": path,
        "imageUrl": item.card_image_url,
        "pricePkn": num_json(item.new_price_pkn),
        "game": item.game,
    })
}

fn build_metadata(batch_id: &str, saved: &[(Uuid, &DropCandidate)]) -> Value {
    let items: Vec<Value> = saved
        .iter()
        .take(25)
        .map(|(alert_id, item)| {
            json!({
                "id": alert_id.to_string(),
                "listingId": item.listing_id.to_string(),
                "groupId": item.group_id,
                "groupName": item.group_name,
                "strategyId": item.strategy_id,
                "strategyName": item.strategy_name,
                "cardId": item.card_id,
                "game": item.game,
                "cardName": item.card_name,
                "setName": item.set_name,
                "cardImageUrl": item.card_image_url,
                "condition": item.condition,
                "language": item.language,
                "oldPricePkn": num_json(item.old_price_pkn),
                "newPricePkn": num_json(item.new_price_pkn),
                "dropPct": item.drop_pct,
                "insights": item.insights,
                "status": "pending",
            })
        })
        .collect();
    json!({
        "kind": "price_drop_alert",
        "batchId": batch_id,
        "thresholdPct": DROP_ALERT_MIN_PCT,
        "count": saved.len(),
        "items": items,
    })
}

const INSERT_ALERT_SQL: &str = "
  insert into public.seller_pricing_drop_alerts (
    seller_uid, batch_id, group_id, group_name, strategy_id, strategy_name,
    listing_id, card_id, marketplace_game, card_name, set_name, card_image_url,
    condition, language, old_price_pkn, new_price_pkn, drop_pct, insights,
    status, notified_event_id, notified_at
  ) values (
    $1, $2, $3, $4, $5, $6,
    $7, $8, $9, $10, $11, $12,
    $13, $14, $15, $16, $17, $18,
    'pending', $2, now()
  )
  returning id";

/// Persist one seller's >=10% drops from a daily run into Postgres and send ONE
/// batched Poko chat message. Errors are non-fatal to the daily run; returns the
/// number of alerts recorded.
pub async fn record_and_notify_seller(
    state: &DomainState,
    seller_uid: &str,
    mut candidates: Vec<DropCandidate>,
) -> usize {
    if candidates.is_empty() {
        return 0;
    }
    // Downballed cards first, then biggest percentage drops, then higher-value cards.
    candidates.sort_by(|a, b| {
        let rank = |item: &DropCandidate| match item.insights["verdict"].as_str() {
            Some("likely_downballed") => 0u8,
            Some("thin_market") => 1u8,
            Some("unclear") => 2u8,
            _ => 3u8,
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| b.drop_pct.total_cmp(&a.drop_pct))
            .then_with(|| b.old_price_pkn.total_cmp(&a.old_price_pkn))
            .then_with(|| a.card_name.cmp(&b.card_name))
    });

    let batch_id = format!(
        "price_drop_{}_{}",
        chrono::Utc::now().format("%Y%m%d"),
        &Uuid::new_v4().simple().to_string()[..8]
    );
    let db = state.write_db();
    let mut saved: Vec<(Uuid, usize)> = Vec::with_capacity(candidates.len());
    for (idx, item) in candidates.iter().enumerate() {
        match sqlx::query_scalar::<_, Uuid>(INSERT_ALERT_SQL)
            .bind(seller_uid)
            .bind(&batch_id)
            .bind(&item.group_id)
            .bind(&item.group_name)
            .bind(&item.strategy_id)
            .bind(&item.strategy_name)
            .bind(item.listing_id)
            .bind(&item.card_id)
            .bind(&item.game)
            .bind(&item.card_name)
            .bind(&item.set_name)
            .bind(&item.card_image_url)
            .bind(&item.condition)
            .bind(&item.language)
            .bind(item.old_price_pkn)
            .bind(item.new_price_pkn)
            .bind(item.drop_pct)
            .bind(&item.insights)
            .fetch_one(db)
            .await
        {
            Ok(id) => saved.push((id, idx)),
            Err(error) if is_table_missing(&error) => return 0,
            Err(error) => {
                eprintln!(
                    "price_drop_alerts: failed to insert alert for {seller_uid} listing {}: {error}",
                    item.listing_id
                );
            }
        }
    }
    if saved.is_empty() {
        return 0;
    }

    let saved_refs: Vec<(Uuid, &DropCandidate)> = saved
        .iter()
        .map(|(id, idx)| (*id, &candidates[*idx]))
        .collect();
    let ordered: Vec<DropCandidate> = saved_refs.iter().map(|(_, item)| (*item).clone()).collect();
    let text = alert_text(&ordered);
    let cards: Vec<Value> = ordered.iter().take(6).map(candidate_to_card).collect();
    let metadata = build_metadata(&batch_id, &saved_refs);
    let now_iso = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

    if let Ok(fs) = state.firestore() {
        if let Ok(event_path) =
            fs.nested_path(("poko_conversations", seller_uid), "events", &batch_id)
        {
            if let Err(error) = fs
                .set_document(
                    &event_path,
                    &json!({
                        "role": "assistant",
                        "text": text,
                        "cards": cards,
                        "images": [],
                        "source": "price_drop_alert",
                        "turnId": batch_id,
                        "clientTurnId": "",
                        "metadata": metadata,
                        "createdAt": now_iso,
                    }),
                )
                .await
            {
                eprintln!(
                    "price_drop_alerts: failed to write Poko chat event for {seller_uid}: {error}"
                );
            }
        }
        if let Ok(conv_path) = fs.document_path("poko_conversations", seller_uid) {
            let pending_count = count_pending(db, seller_uid)
                .await
                .unwrap_or(saved.len() as i64);
            if let Err(error) = fs
                .set_document(
                    &conv_path,
                    &json!({
                        "uid": seller_uid,
                        "updatedAt": now_iso,
                        "lastPriceDropEventId": batch_id,
                        "pendingPriceDropAlertsCount": pending_count,
                    }),
                )
                .await
            {
                eprintln!(
                    "price_drop_alerts: failed to update poko_conversations/{seller_uid}: {error}"
                );
            }
        }
    }

    saved.len()
}

const LIST_ALERTS_SQL: &str = "
  select jsonb_build_object(
    'id', id::text,
    'batchId', batch_id,
    'groupId', group_id,
    'groupName', group_name,
    'strategyId', strategy_id,
    'strategyName', strategy_name,
    'listingId', listing_id::text,
    'cardId', card_id,
    'game', marketplace_game,
    'cardName', card_name,
    'setName', set_name,
    'cardImageUrl', card_image_url,
    'condition', condition,
    'language', language,
    'oldPricePkn', old_price_pkn::float8,
    'newPricePkn', new_price_pkn::float8,
    'dropPct', drop_pct::float8,
    'insights', coalesce(insights, '{}'::jsonb),
    'status', status,
    'notifiedEventId', notified_event_id,
    'notifiedAt', to_char(notified_at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'),
    'decidedAt', to_char(decided_at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'),
    'createdAt', to_char(created_at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')
  )
  from public.seller_pricing_drop_alerts
  where seller_uid = $1
    and ($2::text is null or status = $2::text)
    and ($3::text is null or batch_id = $3::text)
  order by created_at desc, drop_pct desc, id
  limit $4";

async fn count_pending(db: &PgPool, uid: &str) -> Result<i64, sqlx::Error> {
    match sqlx::query_scalar::<_, i64>(
        "select count(*) from public.seller_pricing_drop_alerts where seller_uid = $1 and status = 'pending'",
    )
    .bind(uid)
    .fetch_one(db)
    .await
    {
        Ok(n) => Ok(n),
        Err(error) if is_table_missing(&error) => Ok(0),
        Err(error) => Err(error),
    }
}

/// `GET /api/marketplace-price-drop-alerts?status=pending|all&batchId=...&limit=...`
pub async fn alerts_get(
    State(state): State<DomainState>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let claims = super::listings::auth(&state, &headers).await?;
        let status_param = query
            .get("status")
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_else(|| "pending".to_string());
        let status_filter: Option<&str> = match status_param.as_str() {
            "" | "pending" => Some("pending"),
            "kept" => Some("kept"),
            "restored" => Some("restored"),
            "all" => None,
            _ => {
                return Err(ApiError::bad_request(
                    "status must be pending, kept, restored, or all.",
                ))
            }
        };
        let batch_filter: Option<String> = query
            .get("batchId")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let limit: i64 = query
            .get("limit")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(200)
            .clamp(1, 500);

        let db = state.write_db();
        let alerts = match sqlx::query_scalar::<_, Value>(LIST_ALERTS_SQL)
            .bind(&claims.uid)
            .bind(status_filter)
            .bind(batch_filter.as_deref())
            .bind(limit)
            .fetch_all(db)
            .await
        {
            Ok(rows) => rows,
            Err(error) if is_table_missing(&error) => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        let pending_count = count_pending(db, &claims.uid).await?;
        Ok(json!({
            "ok": true,
            "alerts": alerts,
            "pendingCount": pending_count,
        }))
    }
    .await;
    super::listings::response(result, true)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DropAction {
    Keep,
    Restore,
}

impl DropAction {
    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "keep" | "kept" => Some(Self::Keep),
            "restore" | "restored" => Some(Self::Restore),
            _ => None,
        }
    }

    fn status_str(self) -> &'static str {
        match self {
            Self::Keep => "kept",
            Self::Restore => "restored",
        }
    }
}

/// `POST /api/marketplace-price-drop-alerts`
///
/// Body:
/// - `{ decisions: [{ alertId, action: "keep" | "restore" }] }`
/// - or `{ applyToAllPending: "keep" | "restore", batchId?: "..." }`
pub async fn alerts_post(
    State(state): State<DomainState>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let result = async {
        let claims = super::listings::auth(&state, &headers).await?;
        let body = super::listings::parse_body(&headers, &bytes)?;
        let db = state.write_db();

        let mut work: Vec<(Uuid, DropAction)> = Vec::new();
        if let Some(bulk_raw) = body["applyToAllPending"].as_str() {
            let action = DropAction::parse(bulk_raw).ok_or_else(|| {
                ApiError::bad_request("applyToAllPending must be keep or restore.")
            })?;
            let batch_filter = body["batchId"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let ids = match sqlx::query_scalar::<_, Uuid>(
                "select id from public.seller_pricing_drop_alerts
                  where seller_uid = $1 and status = 'pending'
                    and ($2::text is null or batch_id = $2::text)
                  order by created_at desc, drop_pct desc
                  limit 200",
            )
            .bind(&claims.uid)
            .bind(batch_filter)
            .fetch_all(db)
            .await
            {
                Ok(rows) => rows,
                Err(error) if is_table_missing(&error) => Vec::new(),
                Err(error) => return Err(error.into()),
            };
            for id in ids {
                work.push((id, action));
            }
        } else if let Some(decisions) = body["decisions"].as_array() {
            if decisions.is_empty() {
                return Err(ApiError::bad_request("decisions must not be empty."));
            }
            for item in decisions.iter().take(200) {
                let raw_id = item["alertId"]
                    .as_str()
                    .or_else(|| item["id"].as_str())
                    .unwrap_or("")
                    .trim();
                let id = Uuid::parse_str(raw_id).map_err(|_| {
                    ApiError::bad_request("Each decision requires a valid alertId.")
                })?;
                let raw_action = item["action"]
                    .as_str()
                    .or_else(|| item["decision"].as_str())
                    .unwrap_or("");
                let action = DropAction::parse(raw_action).ok_or_else(|| {
                    ApiError::bad_request("Each decision action must be keep or restore.")
                })?;
                work.push((id, action));
            }
        } else {
            return Err(ApiError::bad_request(
                "Provide decisions[] or applyToAllPending.",
            ));
        }

        let mut updated: Vec<Value> = Vec::new();
        let mut failed: Vec<Value> = Vec::new();

        for (alert_id, action) in work {
            let row = match sqlx::query(
                "select listing_id, old_price_pkn::float8 as old_price_pkn, status
                   from public.seller_pricing_drop_alerts
                  where id = $1 and seller_uid = $2",
            )
            .bind(alert_id)
            .bind(&claims.uid)
            .fetch_optional(db)
            .await
            {
                Ok(Some(row)) => row,
                Ok(None) => {
                    failed.push(json!({
                        "alertId": alert_id.to_string(),
                        "error": "Alert not found.",
                    }));
                    continue;
                }
                Err(error) if is_table_missing(&error) => {
                    failed.push(json!({
                        "alertId": alert_id.to_string(),
                        "error": "Price drop alerts table is not ready yet.",
                    }));
                    continue;
                }
                Err(error) => return Err(error.into()),
            };

            let listing_id: Uuid = row.try_get("listing_id")?;
            let old_price_pkn: f64 = row.try_get("old_price_pkn")?;
            let current_status: String = row.try_get("status")?;

            if action == DropAction::Restore && current_status != "restored" {
                let patch = json!({ "pricePkn": old_price_pkn });
                let guard = super::pricer::GroupGuard::Manual {
                    named: None,
                    may_join: false,
                };
                if let Err(error) = super::listings::update_listing_guarded(
                    &state,
                    &claims,
                    &listing_id.to_string(),
                    &patch,
                    &guard,
                )
                .await
                {
                    failed.push(json!({
                        "alertId": alert_id.to_string(),
                        "listingId": listing_id.to_string(),
                        "error": error.message,
                    }));
                    continue;
                }
            }

            sqlx::query(
                "update public.seller_pricing_drop_alerts
                    set status = $3, decided_at = now(), updated_at = now()
                  where id = $1 and seller_uid = $2",
            )
            .bind(alert_id)
            .bind(&claims.uid)
            .bind(action.status_str())
            .execute(db)
            .await?;

            updated.push(json!({
                "alertId": alert_id.to_string(),
                "listingId": listing_id.to_string(),
                "status": action.status_str(),
            }));
        }

        let pending_count = count_pending(db, &claims.uid).await?;
        Ok(json!({
            "ok": true,
            "updated": updated,
            "failed": failed,
            "pendingCount": pending_count,
        }))
    }
    .await;
    super::listings::response(result, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_pct_triggers_at_or_above_ten_percent_only() {
        assert_eq!(drop_pct(100.0, 90.0), Some(10.0));
        assert_eq!(drop_pct(100.0, 84.6), Some(15.4));
        assert_eq!(drop_pct(100.0, 90.01), None);
        assert_eq!(drop_pct(100.0, 100.0), None);
        assert_eq!(drop_pct(100.0, 115.0), None);
        assert_eq!(drop_pct(0.0, 0.0), None);
        assert_eq!(drop_pct(-10.0, 5.0), None);
    }

    #[test]
    fn build_insights_flags_downball_and_stays_brand_neutral() {
        let comp = json!({
            "ctMatch": { "CL": { "pkn": 7500.0, "offers": 2 } },
            "sources": {
                "cardtrader": { "sold": { "CL": { "pkn": 10000.0 } } },
                "cardmarketoffers": {
                    "pro": { "CL": { "pkn": 9600.0 } },
                    "private": { "CL": { "pkn": 9400.0 } }
                },
                "cardmarket": { "trend": { "F": { "pkn": 9800.0 } } }
            }
        });
        let ins = build_insights(10000.0, 7500.0, 25.0, Some(&comp));
        assert_eq!(ins["verdict"], "likely_downballed");
        assert_eq!(ins["recommendedAction"], "restore");
        assert_eq!(ins["confidence"], "high");
        assert_eq!(ins["soldMedianPkn"], 10000);
        assert_eq!(ins["marketFloorPkn"], 9400);
        assert_eq!(ins["activeOffers"], 2);
        let opinion = ins["opinion"].as_str().unwrap().to_ascii_lowercase();
        assert!(opinion.contains("downball"));
        assert!(!opinion.contains("cardmarket"));
        assert!(!opinion.contains("cardtrader"));
    }

    #[test]
    fn build_insights_recognizes_real_market_dip() {
        let comp = json!({
            "ctMatch": { "CL": { "pkn": 8200.0, "offers": 12 } },
            "sources": {
                "cardtrader": { "sold": { "CL": { "pkn": 8400.0 } } },
                "cardmarketoffers": {
                    "pro": { "CL": { "pkn": 8300.0 } }
                }
            }
        });
        let ins = build_insights(10000.0, 8200.0, 18.0, Some(&comp));
        assert_eq!(ins["verdict"], "market_dip");
        assert_eq!(ins["recommendedAction"], "keep");
        assert_eq!(ins["confidence"], "high");
    }

    #[test]
    fn build_insights_flags_thin_market_when_few_offers_without_sales() {
        let comp = json!({
            "ctMatch": { "CL": { "pkn": 8500.0, "offers": 1 } }
        });
        let ins = build_insights(10000.0, 8500.0, 15.0, Some(&comp));
        assert_eq!(ins["verdict"], "thin_market");
        assert_eq!(ins["recommendedAction"], "restore");
    }

    #[test]
    fn collect_drop_candidates_only_includes_applied_ten_pct_drops() {
        let id_drop = Uuid::new_v4().to_string();
        let id_small = Uuid::new_v4().to_string();
        let id_failed = Uuid::new_v4().to_string();
        let out = json!({
            "groupId": "pg_1",
            "groupName": "1CENTULTRA",
            "strategyId": "st_1",
            "strategyName": "1CENTULTRA",
            "appliedIds": [id_drop, id_small],
            "plan": [
                {
                    "listingId": id_drop,
                    "cardId": "36700478",
                    "cardName": "Snorlax",
                    "setName": "Skyridge",
                    "cardImageUrl": "https://img/snorlax.webp",
                    "condition": "MP",
                    "language": "EN",
                    "game": "pokemon",
                    "current": 1000.0,
                    "target": 850.0,
                },
                {
                    "listingId": id_small,
                    "cardId": "111",
                    "cardName": "Pikachu",
                    "setName": "Base",
                    "cardImageUrl": "",
                    "condition": "NM",
                    "language": "EN",
                    "game": "pokemon",
                    "current": 1000.0,
                    "target": 920.0,
                },
                {
                    "listingId": id_failed,
                    "cardId": "222",
                    "cardName": "Charizard",
                    "setName": "Base",
                    "cardImageUrl": "",
                    "condition": "NM",
                    "language": "EN",
                    "game": "pokemon",
                    "current": 1000.0,
                    "target": 700.0,
                }
            ]
        });

        let drops = collect_drop_candidates(&out);
        assert_eq!(drops.len(), 1);
        assert_eq!(drops[0].card_name, "Snorlax");
        assert_eq!(drops[0].drop_pct, 15.0);
        assert_eq!(drops[0].group_name, "1CENTULTRA");
        assert_eq!(drops[0].card_image_url, "https://img/snorlax.webp");
    }

    #[test]
    fn alert_text_mentions_downball_count_and_stays_plain_text() {
        let item = DropCandidate {
            group_id: "pg_1".into(),
            group_name: "1CENTULTRA".into(),
            strategy_id: "st_1".into(),
            strategy_name: "1CENTULTRA".into(),
            listing_id: Uuid::new_v4(),
            card_id: "1".into(),
            game: "pokemon".into(),
            card_name: "Snorlax".into(),
            set_name: "Skyridge".into(),
            card_image_url: String::new(),
            condition: "MP".into(),
            language: "EN".into(),
            old_price_pkn: 1000.0,
            new_price_pkn: 840.0,
            drop_pct: 16.0,
            insights: json!({ "verdict": "likely_downballed" }),
        };
        let text = alert_text(&[item]);
        assert!(text.contains("1 listing by 10% or more"));
        assert!(text.contains("Snorlax (-16.0%)"));
        assert!(text.contains("1 looks downballed"));
        assert!(!text.contains("**"));
    }
}
