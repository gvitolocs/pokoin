//! Applying the pricer: a pricing group (or a strategy on chosen listings)
//! priced from the market comps the web's price check shows
//! (`pokoin_external::price_check::read_prices`, net of the seller's own
//! CardTrader commission), by the rules in `pokoin_external::pricing`, and
//! written through the seller's own listing update (`update_listing_guarded`: the
//! same path as an edit on the board, so CardTrader links, caches and
//! seller-API events follow).
//!
//! Used by `POST /api/marketplace-pricing-groups/apply` (the Pricer tab's
//! dry run and Apply), the daily job (`job pricing-groups-daily`) and a batch
//! that arrives with a group or strategy (Card Rails `list`, the Scan desk).

#![allow(clippy::result_large_err)]

use std::collections::{HashMap, HashSet};

use futures_util::stream::{self, StreamExt};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::{json, Value};
use uuid::Uuid;

use pokoin_external::firebase::FirestoreRest;
use pokoin_external::pokoin_sold::{self, SoldFeed};
use pokoin_external::pricing::{self, PlanOutcome};
use pokoin_external::{facet_store, price_check, pricing_store};

use crate::error::ApiError;
use crate::state::DomainState;

/// Chunk size when the live DB path runs (the PKP3 fast-path processes a whole game in one call).
const CHUNK: usize = 400;
/// Bounded DB concurrency for chunked comp reads.
const COMP_CONCURRENCY: usize = 4;
/// Bounded DB concurrency for independent listing price writes on Apply.
const APPLY_CONCURRENCY: usize = 12;
/// One apply prices at most this many listings.
pub const MAX_APPLY: usize = 5_000;

pub(crate) fn from_external(error: pokoin_external::ApiError) -> ApiError {
    let status = axum::http::StatusCode::from_u16(error.status)
        .unwrap_or(axum::http::StatusCode::BAD_GATEWAY);
    let out = ApiError::new(status, error.message);
    match error.code {
        Some(code) => out.with_code(code),
        None => out,
    }
}

fn external_pools(state: &DomainState) -> pokoin_external::db::DbPools {
    pokoin_external::db::DbPools::lazy(state.read_db().clone(), state.write_db().clone())
}

/// The seller's strategies (upgraded as the strategies route reads them).
pub async fn seller_strategies(uid: &str) -> Result<Vec<Value>, ApiError> {
    let fs = FirestoreRest::from_env()
        .ok_or_else(|| ApiError::internal("Firebase Admin credentials are not configured."))?;
    let doc = pokoin_external::firebase::FirestoreStore::get_doc(&fs, "users", uid)
        .await
        .map_err(from_external)?;
    let mut strategies: Vec<Value> = Vec::new();
    let now = pokoin_external::time_util::iso_from_ms(pokoin_external::time_util::now_ms());
    if doc.exists {
        for row in doc
            .data
            .get("pricingStrategies")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let upgraded = pricing::upgrade_stored_strategy(row, &strategies, &now);
            strategies.push(upgraded);
        }
    }
    Ok(strategies)
}

/// What the seller nets on CardTrader and their CardTrader account id, when
/// connected: comps are netted at that rate and exclude the seller's own
/// CardTrader offers so an undercut strategy never undercuts itself.
///
/// "Not connected" and "could not tell" are different answers, and the old code
/// collapsed both into `(None, [])`: an Apply that could not read the integration
/// priced against the seller's own live offers and undercut itself by a cent per
/// run, with nothing in the response to show for it.
enum CtProfile {
    /// No usable CardTrader integration: nothing to net, nothing to exclude.
    Absent,
    /// Connected, and the account whose offers must stay out of the comps.
    Connected {
        channel: pokoin_external::ct_fees::Channel,
        account_id: String,
    },
    /// Firestore would not answer (or answered with a connected doc that carries
    /// no account id), so the seller's own offers cannot be identified.
    Unverified(&'static str),
}

async fn seller_ct_profile(state: &DomainState, uid: &str) -> CtProfile {
    let Some(fs) = FirestoreRest::from_env() else {
        return CtProfile::Unverified("no Firebase Admin credentials");
    };
    let Ok(doc) = pokoin_external::cardtrader::integration::read_pricing_doc(&fs, uid).await else {
        return CtProfile::Unverified("the CardTrader integration could not be read");
    };
    let status = pokoin_external::cardtrader::integration::safe_status_from_doc(&doc);
    if !doc.exists || status.get("connected") != Some(&Value::Bool(true)) {
        return CtProfile::Absent;
    }
    let Some(account_id) = pokoin_external::ct_fees::seller_ct_account_id(&doc.data) else {
        // Enabled with a token but no `metadata.user.id`: whatever the comps
        // say, this seller's own offers are in them unlabelled.
        return CtProfile::Unverified("the connected integration has no CardTrader account id");
    };
    let channel =
        pokoin_external::ct_fees::resolve_seller_channel_pool(state.read_db(), &doc.data).await;
    CtProfile::Connected {
        channel,
        account_id,
    }
}

/// The Apply refusal: the seller's own CardTrader offers cannot be identified,
/// so pricing them would be writing a self-undercut.
fn apply_identity_error(reason: &'static str) -> ApiError {
    const MESSAGE: &str = "Could not verify your CardTrader account, so nothing was written.";
    ApiError::new(axum::http::StatusCode::BAD_GATEWAY, MESSAGE)
        .with_code("ct_identity_unavailable")
        .with_meta(json!({ "reason": reason }))
}

/// The comp read's `(channel, exclude)` from the profile. `apply` fails closed on
/// an unverifiable identity: a dry run that shows a slightly wrong comp is
/// recoverable, a written price that raced its own undercut is not.
fn ct_comps(
    profile: CtProfile,
    apply: bool,
) -> Result<(Option<pokoin_external::ct_fees::Channel>, Vec<String>), Box<ApiError>> {
    match profile {
        CtProfile::Absent => Ok((None, Vec::new())),
        CtProfile::Connected {
            channel,
            account_id,
        } => Ok((Some(channel), vec![account_id])),
        CtProfile::Unverified(reason) if !apply => {
            tracing::warn!(reason, "pricer: CardTrader identity unverified");
            Ok((None, Vec::new()))
        }
        CtProfile::Unverified(reason) => Err(Box::new(apply_identity_error(reason))),
    }
}

/// Pokoin's own sold feed (the last 90 days of `marketplace_sales`), through
/// the shared cache: one Firestore query per 10 minutes, the cached sales
/// otherwise. Never fails the pricing — no client or a failed query just
/// leaves the `pokoin` source `unavailable`.
async fn pokoin_sales(state: &DomainState) -> SoldFeed {
    if let Some(sales) = pokoin_sold::cached_fresh() {
        return SoldFeed::Available(sales);
    }
    let fs = match state.firestore() {
        Ok(fs) => fs,
        Err(error) => {
            tracing::warn!(error = %error, "pokoin sold feed: no Firestore client");
            return SoldFeed::Unavailable;
        }
    };
    let since = pokoin_sold::window_start_iso();
    let query = crate::firestore::StructuredQuery::collection(pokoin_sold::SALES_COLLECTION)
        .where_filter(crate::firestore::Filter::new(
            "soldAt",
            crate::firestore::FilterOp::GreaterThanOrEqual,
            json!(since),
        ))
        .limit(pokoin_sold::MAX_SALES);
    pokoin_sold::recent_from(async move {
        fs.run_query(&query)
            .await
            .map_err(|error| pokoin_external::ApiError::new(500, error.to_string()))
    })
    .await
}

/// The comp of every row, by listing id: the price check of each game, the
/// row's own facet key first, else the bare card id (as the web's
/// `compFor`). A row with no numeric card id has none. `zero_only` prices from
/// the CardTrader Zero offers only (`pricing::zero_only`).
///
/// The error is boxed because an unboxed `ApiError` makes this signature result
/// large enough for clippy's `result_large_err`; every call site unboxes it.
pub async fn comps_for(
    state: &DomainState,
    uid: &str,
    rows: &[Value],
    zero_only: bool,
) -> Result<HashMap<String, Value>, Box<ApiError>> {
    comps_for_opts(
        state,
        uid,
        rows,
        price_check::ReadOpts {
            zero_only,
            all_sellers: false,
            exclude_ct_sellers: Vec::new(),
            use_price_book: true,
            sources: price_check::ReadSources::ALL,
            unified: false,
        },
        // A read for the board, not a write: an unverified CardTrader identity
        // shows the comp as it is, it does not fail the request.
        false,
    )
    .await
    .map(|(comps, _)| comps)
}

/// Strategy-scoped comp reader: only fetches the external source(s) `strategy`
/// actually needs (skipping Firestore sold feeds, Cardmarket, TCGplayer, etc.
/// for CardTrader offer strategies) and uses the in-memory PKP3 price book
/// fast-path with seller self-exclusion. `apply` is whether the caller writes the
/// prices it gets: an Apply cannot price without its own CardTrader identity.
pub async fn comps_for_strategy(
    state: &DomainState,
    uid: &str,
    rows: &[Value],
    strategy: &Value,
    apply: bool,
) -> Result<HashMap<String, Value>, Box<ApiError>> {
    comps_for_strategy_with_channel(state, uid, rows, strategy, apply)
        .await
        .map(|(comps, _)| comps)
}

/// [`comps_for_strategy`], and the CardTrader channel the comps were netted at —
/// `None` when the seller has no CardTrader profile. A `feeExclusive: false`
/// rule prices from the competitor's ask, and only this channel says which
/// commission to come back from (`pricing::plan_row_for_channel`).
pub async fn comps_for_strategy_with_channel(
    state: &DomainState,
    uid: &str,
    rows: &[Value],
    strategy: &Value,
    apply: bool,
) -> Result<
    (
        HashMap<String, Value>,
        Option<pokoin_external::ct_fees::Channel>,
    ),
    Box<ApiError>,
> {
    let (source, basis) = pricing::source_and_basis(strategy);
    let sources = price_check::ReadSources::for_strategy(source, basis);
    let zero_only = pricing::zero_only(strategy);
    comps_for_opts(
        state,
        uid,
        rows,
        price_check::ReadOpts {
            zero_only,
            all_sellers: false,
            exclude_ct_sellers: Vec::new(),
            use_price_book: true,
            sources,
            unified: false,
        },
        apply,
    )
    .await
}

async fn comps_for_opts(
    state: &DomainState,
    uid: &str,
    rows: &[Value],
    base_opts: price_check::ReadOpts,
    require_ct: bool,
) -> Result<
    (
        HashMap<String, Value>,
        Option<pokoin_external::ct_fees::Channel>,
    ),
    Box<ApiError>,
> {
    let pools = external_pools(state);
    let need_ct = base_opts.sources.ct_offers || base_opts.sources.ct_sold;
    let (ct_profile, sales) = tokio::join!(
        async {
            if need_ct {
                seller_ct_profile(state, uid).await
            } else {
                CtProfile::Absent
            }
        },
        async {
            if base_opts.sources.pokoin_sold {
                pokoin_sales(state).await
            } else {
                SoldFeed::Unavailable
            }
        }
    );
    let (channel, exclude_ct_sellers) = ct_comps(ct_profile, require_ct)?;

    // Group rows by game and deduplicate PriceItems by `price_check_key` so
    // multiple copies of the same card/condition/language/finish are only
    // priced once.
    let mut by_game: HashMap<String, Vec<(&Value, price_check::PriceItem, String)>> =
        HashMap::new();
    for row in rows {
        let item = facet_store::item_from_listing(row);
        if item.card_id.is_empty() || !item.card_id.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let game = row["marketplace_game"]
            .as_str()
            .unwrap_or("pokemon")
            .to_string();
        let key = price_check::price_check_key(&item);
        by_game.entry(game).or_default().push((row, item, key));
    }

    let one_shot_fast = base_opts.use_price_book
        && base_opts.sources.ct_offers
        && !base_opts.sources.cardmarket
        && !base_opts.sources.ct_listed
        && !base_opts.sources.ct_sold;

    let mut out = HashMap::with_capacity(rows.len());
    for (game, entries) in by_game {
        let mut seen: HashSet<&str> = HashSet::with_capacity(entries.len());
        let mut unique_items: Vec<price_check::PriceItem> = Vec::with_capacity(entries.len());
        for (_, item, key) in &entries {
            if seen.insert(key.as_str()) {
                unique_items.push(item.clone());
            }
        }
        let chunk_size = if one_shot_fast {
            unique_items.len().max(1)
        } else {
            CHUNK
        };
        let chunks: Vec<Vec<price_check::PriceItem>> = unique_items
            .chunks(chunk_size)
            .map(|c| c.to_vec())
            .collect();
        let sales_slice = sales.as_slice();
        let mut game_prices: serde_json::Map<String, Value> =
            serde_json::Map::with_capacity(unique_items.len() * 2);

        let mut results = stream::iter(chunks.into_iter().map(|items| {
            let pools_ref = &pools;
            let game_ref = &game;
            let excl = exclude_ct_sellers.clone();
            let opts = price_check::ReadOpts {
                exclude_ct_sellers: excl,
                ..base_opts.clone()
            };
            async move {
                price_check::read_prices_with(pools_ref, game_ref, &items, uid, sales_slice, opts)
                    .await
                    .map_err(|error| Box::new(from_external(*error)))
            }
        }))
        .buffer_unordered(COMP_CONCURRENCY);

        while let Some(res) = results.next().await {
            let mut prices = res?;
            if let (Some(channel), Some(map)) = (channel, prices.as_object_mut()) {
                for comp in map.values_mut() {
                    price_check::renet(comp, channel);
                }
            }
            if let Some(map) = prices.as_object() {
                for (k, v) in map {
                    game_prices.insert(k.clone(), v.clone());
                }
            }
        }

        for (row, item, key) in entries {
            let comp = game_prices
                .get(&key)
                .or_else(|| game_prices.get(&item.card_id))
                .filter(|comp| comp.is_object());
            if let (Some(comp), Some(id)) = (comp, row["id"].as_str()) {
                out.insert(id.to_string(), comp.clone());
            }
        }
    }
    Ok((out, channel))
}

/// The plan for `rows` under `strategy`, and with `apply` its changes
/// written. Returns `{ plan, scoped, noComp, unchanged, applied, failed,
/// explain }` — `explain` carries the rule and the number it found, by listing
/// id, for every scoped row — and beside it the change number of every listing
/// this run wrote, by listing id. That map answers 6.1 for a caller that replies
/// with this listing's version; a caller that only shows the plan drops it, and
/// the JSON carries no number, because a run can write a whole shelf.
/// `group`: the group being applied. Each write then holds only while the
/// listing is still in it (a manual price that took it out meanwhile wins:
/// PO2 ManualPriceKept); such a listing is counted in `left`.
pub async fn run_plan(
    state: &DomainState,
    uid: &str,
    rows: &[Value],
    strategy: &Value,
    apply: bool,
    group: Option<&str>,
) -> Result<(Value, HashMap<String, i64>), ApiError> {
    let (comps, channel) = comps_for_strategy_with_channel(state, uid, rows, strategy, apply)
        .await
        .map_err(|error| *error)?;
    let mut plan = Vec::new();
    let mut explain = json!({});
    let (mut no_comp, mut unchanged, mut scoped) = (0, 0, 0);
    for row in rows.iter().take(MAX_APPLY) {
        let id = row["id"].as_str().unwrap_or("");
        let comp = comps.get(id);
        let outcome = pricing::plan_row_for_channel(row, comp, strategy, channel);
        if outcome == PlanOutcome::Skipped {
            continue;
        }
        explain[id] = pricing::plan_explain(comp, strategy);
        match outcome {
            PlanOutcome::Skipped => continue,
            PlanOutcome::NoComp => no_comp += 1,
            PlanOutcome::Unchanged => unchanged += 1,
            PlanOutcome::Change { current, comp_pkn, target, activate } => plan.push(json!({
                "listingId": id, "cardId": row["card_id"], "cardName": row["card_name"], "setName": row["set_name"],
                "cardImageUrl": row["card_image_url"],
                "collectorNumber": row["collector_number"], "condition": row["condition"], "language": row["language"],
                "game": row["marketplace_game"], "status": row["status"],
                "current": current, "compPkn": comp_pkn,
                "askPkn": comp.and_then(|comp| comp["ctMatchedGrossPkn"].as_f64()),
                "target": target, "activate": activate,
            })),
        }
        scoped += 1;
    }
    let mut applied = 0;
    let mut applied_ids: Vec<String> = Vec::new();
    let mut revisions: HashMap<String, i64> = HashMap::new();
    let mut left = 0;
    let mut failed = Vec::new();
    if apply && !plan.is_empty() {
        // Group plan entries by CardTrader `source_listing_id` so siblings sharing
        // one CardTrader product stay strictly serialized for link handover, while
        // independent listings execute concurrently across the DB pool.
        let source_by_id: HashMap<&str, &str> = rows
            .iter()
            .filter_map(|row| {
                let id = row["id"].as_str()?;
                let src = row["source_listing_id"].as_str().unwrap_or("").trim();
                Some((id, src))
            })
            .collect();
        let mut buckets: Vec<Vec<(String, Value)>> = Vec::with_capacity(plan.len());
        let mut shared_bucket: HashMap<&str, usize> = HashMap::new();
        for entry in &plan {
            let id = entry["listingId"].as_str().unwrap_or("").to_string();
            let update = pricing::plan_update(
                entry["target"].as_f64().unwrap_or(0.0),
                entry["activate"] == true,
            );
            let src = source_by_id.get(id.as_str()).copied().unwrap_or("");
            if src.is_empty() {
                buckets.push(vec![(id, update)]);
            } else if let Some(&idx) = shared_bucket.get(src) {
                buckets[idx].push((id, update));
            } else {
                let idx = buckets.len();
                shared_bucket.insert(src, idx);
                buckets.push(vec![(id, update)]);
            }
        }
        let claims = crate::Claims {
            uid: uid.to_string(),
            ..Default::default()
        };
        let guard = group.map_or(GroupGuard::None, |g| GroupGuard::Run(g.to_string()));
        let mut any_queued = false;
        let mut results = stream::iter(buckets.into_iter().map(|bucket| {
            let claims_ref = &claims;
            let guard_ref = &guard;
            async move {
                let mut b_applied = 0usize;
                let mut b_applied_ids: Vec<String> = Vec::new();
                let mut b_revisions: Vec<(String, i64)> = Vec::new();
                let mut b_left = 0usize;
                let mut b_queued = false;
                let mut b_failed: Vec<Value> = Vec::new();
                for (id, update) in bucket {
                    match super::listings::update_listing_run_price(
                        state, claims_ref, &id, &update, guard_ref,
                    )
                    .await
                    {
                        Ok(Some(write)) => {
                            b_applied += 1;
                            // 6.1: the number off the statement that wrote this row, so a caller
                            // answering with it names a version no later writer moved there.
                            if let Some(revision) = write.revision {
                                b_revisions.push((id.clone(), revision));
                            }
                            b_applied_ids.push(id);
                            if write.queued {
                                b_queued = true;
                            }
                        }
                        Ok(None) => b_left += 1,
                        Err(error) => {
                            b_failed.push(json!({ "listingId": id, "error": error.message }))
                        }
                    }
                }
                (
                    b_applied,
                    b_applied_ids,
                    b_revisions,
                    b_left,
                    b_queued,
                    b_failed,
                )
            }
        }))
        .buffer_unordered(APPLY_CONCURRENCY);
        while let Some((b_applied, b_applied_ids, b_revisions, b_left, b_queued, b_failed)) =
            results.next().await
        {
            applied += b_applied;
            applied_ids.extend(b_applied_ids);
            revisions.extend(b_revisions);
            left += b_left;
            if b_queued {
                any_queued = true;
            }
            failed.extend(b_failed);
        }
        if any_queued {
            super::listings::kick_sync(state);
        }
    }
    let activated = plan
        .iter()
        .filter(|entry| entry["activate"] == true)
        .count();
    let out = json!({
        "plan": plan, "scoped": scoped, "noComp": no_comp, "unchanged": unchanged,
        "activated": activated, "applied": applied, "appliedIds": applied_ids,
        "left": left, "failed": failed,
        "dryRun": !apply, "explain": explain,
    });
    // The change number each written listing stands at now, by listing id, off the statement that
    // wrote it (6.1). A seller-API `list` that priced its own new listing answers with it, so the
    // version it hands over is one whose row it has seen. Only filled when the run wrote a row: an
    // unchanged plan, a dry run and a group join leave a listing at the number it already had. It
    // rides beside the JSON, never inside it — a pricing screen of the seller's own shows this plan
    // to the seller, and up to a whole shelf of numbers would be noise there.
    Ok((out, revisions))
}

/// Apply a group: its strategy over its live and paused listings, and the
/// summary kept on the group. `only` narrows it to some of its listings
/// (a batch that just joined it). With [`run_plan`]'s number map beside the plan.
pub async fn apply_group(
    state: &DomainState,
    uid: &str,
    group_id: &str,
    only: Option<&[Uuid]>,
    apply: bool,
    trigger: &str,
) -> Result<(Value, HashMap<String, i64>), ApiError> {
    let db = state.write_db();
    let group = pricing_store::group(db, uid, group_id)
        .await
        .map_err(from_external)?
        .ok_or_else(|| {
            ApiError::not_found("Pricing group not found.").with_code("pricing_group_unknown")
        })?;
    let strategies = seller_strategies(uid).await?;
    let strategy = strategies
        .iter()
        .find(|s| s["id"] == group["strategyId"])
        .cloned()
        .ok_or_else(|| {
            ApiError::conflict("This group's strategy was deleted. Pick another one.")
                .with_code("pricing_strategy_unknown")
        })?;
    let mut rows = pricing_store::group_rows(db, uid, group_id)
        .await
        .map_err(from_external)?;
    if let Some(only) = only {
        let keep: std::collections::HashSet<String> = only.iter().map(Uuid::to_string).collect();
        rows.retain(|row| row["id"].as_str().is_some_and(|id| keep.contains(id)));
    }
    let (mut out, revisions) =
        run_plan(state, uid, &rows, &strategy, apply, Some(group_id)).await?;
    if apply {
        let count = |key: &str| out[key].as_u64().unwrap_or(0) as usize;
        let summary = pricing_store::applied_summary(
            out["applied"].as_u64().unwrap_or(0) as usize,
            count("activated"),
            count("noComp"),
            count("unchanged"),
            out["failed"].as_array().map_or(0, Vec::len),
            trigger,
        );
        pricing_store::record_applied(db, uid, group_id, &summary)
            .await
            .map_err(from_external)?;
    }
    out["groupId"] = json!(group_id);
    out["groupName"] = group["name"].clone();
    out["strategyId"] = strategy["id"].clone();
    out["strategyName"] = strategy["name"].clone();
    Ok((out, revisions))
}

/// A strategy on chosen listings, outside any group. With [`run_plan`]'s number
/// map beside the plan.
pub async fn apply_strategy(
    state: &DomainState,
    uid: &str,
    strategy_id: &str,
    ids: &[Uuid],
    apply: bool,
) -> Result<(Value, HashMap<String, i64>), ApiError> {
    let strategies = seller_strategies(uid).await?;
    let strategy = strategies
        .iter()
        .find(|s| s["id"] == strategy_id)
        .cloned()
        .ok_or_else(|| {
            ApiError::bad_request("Pick one of your strategies.")
                .with_code("pricing_strategy_unknown")
        })?;
    let rows = pricing_store::listing_rows(state.write_db(), uid, ids)
        .await
        .map_err(from_external)?;
    let (mut out, revisions) = run_plan(state, uid, &rows, &strategy, apply, None).await?;
    out["strategyId"] = json!(strategy_id);
    Ok((out, revisions))
}

/// What a batch upload asked for: a group (its listings join it and are
/// priced by its strategy) or a strategy alone (priced once). Unknown ids
/// are refused before anything is created.
#[derive(Clone, Debug, PartialEq)]
pub enum BatchPricing {
    None,
    Group(String),
    Strategy(String),
}

impl BatchPricing {
    /// From `pricingGroupId` / `pricingStrategyId` (the group wins).
    pub fn from_fields(value: &Value) -> Self {
        let text = |key: &str| {
            value[key]
                .as_str()
                .map(str::trim)
                .unwrap_or("")
                .chars()
                .take(40)
                .collect::<String>()
        };
        let (group, strategy) = (text("pricingGroupId"), text("pricingStrategyId"));
        if !group.is_empty() {
            BatchPricing::Group(group)
        } else if !strategy.is_empty() {
            BatchPricing::Strategy(strategy)
        } else {
            BatchPricing::None
        }
    }

    /// Refuse an id that is not the seller's.
    pub async fn check(&self, state: &DomainState, uid: &str) -> Result<(), ApiError> {
        match self {
            BatchPricing::None => Ok(()),
            BatchPricing::Group(id) => match pricing_store::group(state.write_db(), uid, id)
                .await
                .map_err(from_external)?
            {
                Some(_) => Ok(()),
                None => Err(ApiError::bad_request("Unknown pricing group.")
                    .with_code("pricing_group_unknown")),
            },
            BatchPricing::Strategy(id) => {
                if seller_strategies(uid)
                    .await?
                    .iter()
                    .any(|s| s["id"] == id.as_str())
                {
                    Ok(())
                } else {
                    Err(ApiError::bad_request("Unknown pricing strategy.")
                        .with_code("pricing_strategy_unknown"))
                }
            }
        }
    }

    /// The listings just created join the group and get their price, with
    /// [`run_plan`]'s number map beside the plan: a caller that answers about one
    /// of these listings can name the version this run left it at.
    pub async fn price_new_listings(
        &self,
        state: &DomainState,
        uid: &str,
        ids: &[Uuid],
    ) -> Result<(Value, HashMap<String, i64>), ApiError> {
        match self {
            BatchPricing::None => Ok((json!({ "applied": 0 }), HashMap::new())),
            BatchPricing::Group(group_id) => {
                pricing_store::add_members(state.write_db(), uid, group_id, ids)
                    .await
                    .map_err(from_external)?;
                apply_group(state, uid, group_id, Some(ids), true, "batch").await
            }
            BatchPricing::Strategy(strategy_id) => {
                apply_strategy(state, uid, strategy_id, ids, true).await
            }
        }
    }
}

/// One write of a run (`RunWrite` in specs/tla/price-ownership): the planned
/// `update` of a listing, through the seller's own listing update. With a
/// `group`, it holds only while the listing is still in that group, checked
/// under the row lock; `Ok(false)` when the listing left it (PO2
/// ManualPriceKept: a manual price that took it out meanwhile wins).
pub async fn write_run_price(
    state: &DomainState,
    uid: &str,
    group: Option<&str>,
    listing_id: &str,
    update: &Value,
) -> Result<bool, ApiError> {
    let claims = crate::Claims {
        uid: uid.to_string(),
        ..Default::default()
    };
    let guard = group.map_or(GroupGuard::None, |g| GroupGuard::Run(g.to_string()));
    match super::listings::update_listing_guarded(state, &claims, listing_id, update, &guard).await
    {
        Ok(_) => Ok(true),
        Err(error) if error.code.as_deref() == Some("pricing_group_left") => Ok(false),
        Err(error) => Err(error),
    }
}

/// A price the seller set by hand: positive, and not the price the listing
/// already has. A write that resends the price it read (a whole-form edit, a
/// tool resending its mirror) is not one. Prices compare to the cent of a PKN.
pub fn is_manual_price(stored_pkn: f64, new_pkn: Option<f64>) -> bool {
    match new_pkn {
        Some(pkn) if pkn.is_finite() && pkn > 0.0 => {
            !(stored_pkn.is_finite() && (stored_pkn - pkn).abs() < 0.005)
        }
        _ => false,
    }
}

/// The group a listing write names in `pricingGroupId`: `None` when the key
/// is absent, `Some("")` for an explicit `null` or empty id ("price it
/// myself"), else the trimmed id.
pub fn named_group(item: &Value) -> Option<String> {
    match item.get("pricingGroupId")? {
        Value::Null => Some(String::new()),
        Value::String(id) => Some(id.trim().chars().take(40).collect()),
        _ => None,
    }
}

/// What a listing write does to the listing's pricing group.
#[derive(Clone, Debug, PartialEq)]
pub enum GroupMove {
    Keep,
    /// Out of its group: the price is the seller's from now on.
    Leave,
    /// Into this group (out of any other).
    Join(String),
}

/// One rule for every hand-made write (a Card Rails `update`, an edit in
/// MyPokoin): a manual price takes the listing out of its group, or the next
/// Apply or the daily `pricing-groups-daily` run overwrites it, unless the
/// same write names that group. Naming another group moves the listing there;
/// naming none (`pricingGroupId: null`) takes it out at any price.
pub fn group_move(current: Option<&str>, named: Option<&str>, manual_price: bool) -> GroupMove {
    match named {
        Some("") if current.is_some() => GroupMove::Leave,
        Some("") => GroupMove::Keep,
        Some(id) if current == Some(id) => GroupMove::Keep,
        Some(id) => GroupMove::Join(id.to_string()),
        None if manual_price && current.is_some() => GroupMove::Leave,
        None => GroupMove::Keep,
    }
}

/// What a listing write does about the listing's pricing group. It is
/// decided and applied in the write's own transaction, under the listing's
/// row lock, so a run, a hand-made price and a board move on one listing
/// never interleave (specs/tla/price-ownership: `GuardedRun`, `AtomicManual`).
#[derive(Clone, Debug, PartialEq)]
pub enum GroupGuard {
    /// Not about groups (stock, unlist, CardTrader sync).
    None,
    /// A group run's price: written only while the listing is still in that
    /// group (PO2 ManualPriceKept). Otherwise the write is refused with
    /// `pricing_group_left` and the run counts it as left.
    Run(String),
    /// A hand-made write (MyPokoin edit, Card Rails `update`): the group it
    /// names (`named_group`), and whether naming another group joins it.
    Manual {
        named: Option<String>,
        may_join: bool,
    },
}

/// What a [`GroupGuard`] did: the group (`id`, `name`) the listing left, and
/// whether its membership changed at all.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GroupOutcome {
    pub left: Option<(String, String)>,
    pub moved: bool,
}

/// Apply `guard` to listing `id` inside a transaction that already holds the
/// listing's row lock; `stored_pkn` is its price read under that lock.
pub async fn apply_guard(
    tx: &mut sqlx::PgConnection,
    uid: &str,
    id: Uuid,
    stored_pkn: f64,
    body: &Value,
    guard: &GroupGuard,
) -> Result<GroupOutcome, ApiError> {
    let (named, may_join) = match guard {
        GroupGuard::None => return Ok(GroupOutcome::default()),
        GroupGuard::Run(group) => {
            let still: bool = sqlx::query_scalar(
                "select exists(select 1 from public.seller_pricing_group_members \
                 where listing_id = $1 and group_id = $2 and seller_uid = $3)",
            )
            .bind(id)
            .bind(group)
            .bind(uid)
            .fetch_one(&mut *tx)
            .await?;
            if !still {
                return Err(ApiError::conflict("This listing left the pricing group.")
                    .with_code("pricing_group_left"));
            }
            return Ok(GroupOutcome::default());
        }
        GroupGuard::Manual { named, may_join } => (named.clone(), *may_join),
    };
    let price = body
        .get("pricePkn")
        .map(crate::listing_live::number)
        .filter(|pkn| pkn.is_finite() && *pkn > 0.0);
    if named.is_none() && price.is_none() {
        // No price and no group named: nothing to decide (PO3).
        return Ok(GroupOutcome::default());
    }
    // A database without the pricing tables (a test of another feature) has no groups.
    let grouped: bool =
        sqlx::query_scalar("select to_regclass('public.seller_pricing_group_members') is not null")
            .fetch_one(&mut *tx)
            .await?;
    if !grouped {
        return Ok(GroupOutcome::default());
    }
    let current: Option<(String, String)> = sqlx::query_as(
        "select m.group_id, g.name from public.seller_pricing_group_members m \
         join public.seller_pricing_groups g on g.id = m.group_id and g.seller_uid = m.seller_uid \
         where m.listing_id = $1 and m.seller_uid = $2",
    )
    .bind(id)
    .bind(uid)
    .fetch_optional(&mut *tx)
    .await?;
    let movement = group_move(
        current.as_ref().map(|(g, _)| g.as_str()),
        named.as_deref(),
        is_manual_price(stored_pkn, price),
    );
    match movement {
        GroupMove::Keep => Ok(GroupOutcome::default()),
        GroupMove::Join(_) if !may_join => Ok(GroupOutcome::default()),
        GroupMove::Leave => {
            sqlx::query("delete from public.seller_pricing_group_members where listing_id = $1 and seller_uid = $2")
                .bind(id)
                .bind(uid)
                .execute(&mut *tx)
                .await?;
            Ok(GroupOutcome {
                left: current,
                moved: true,
            })
        }
        GroupMove::Join(group) => {
            let joined = sqlx::query(
                "insert into public.seller_pricing_group_members (listing_id, group_id, seller_uid) \
                 select $1, g.id, $3 from public.seller_pricing_groups g where g.id = $2 and g.seller_uid = $3 \
                 on conflict (listing_id) do update set group_id = excluded.group_id, added_at = now() \
                   where seller_pricing_group_members.seller_uid = excluded.seller_uid",
            )
            .bind(id)
            .bind(&group)
            .bind(uid)
            .execute(&mut *tx)
            .await?;
            if joined.rows_affected() == 0 {
                return Err(ApiError::bad_request("Unknown pricing group.")
                    .with_code("pricing_group_unknown"));
            }
            Ok(GroupOutcome {
                left: None,
                moved: true,
            })
        }
    }
}

/// `POST /api/marketplace-pricing-groups/apply` — `{ groupId | strategyId,
/// listingIds?, dryRun }`. A dry run returns the plan; otherwise the plan is
/// written and the result says what was applied and what failed.
pub async fn apply_post(
    State(state): State<DomainState>,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let result = async {
        let claims = super::listings::auth(&state, &headers).await?;
        let silver = claims.has_admin_access() || {
            let profile = crate::store::read_user(state.firestore()?, &claims.uid).await?;
            super::extension::profile_is_silver(&profile, state.now_ms())
        };
        if !silver {
            return Err(
                ApiError::forbidden("Custom pricing is a Pokoin Silver feature.")
                    .with_code("silver_required"),
            );
        }
        let body = super::listings::parse_body(&headers, &bytes)?;
        let apply = body["dryRun"] != true;
        let ids = pricing_store::listing_ids(&body["listingIds"]);
        match BatchPricing::from_fields(
            &json!({ "pricingGroupId": body["groupId"], "pricingStrategyId": body["strategyId"] }),
        ) {
            BatchPricing::Group(group_id) => {
                let only = (!ids.is_empty()).then_some(ids.as_slice());
                // The seller's pricing screen reads the plan; it never answers for one
                // listing, so the number map is dropped here.
                apply_group(&state, &claims.uid, &group_id, only, apply, "apply")
                    .await
                    .map(|(plan, _)| plan)
            }
            BatchPricing::Strategy(strategy_id) => {
                if ids.is_empty() {
                    return Err(ApiError::bad_request(
                        "listingIds are required with a strategy.",
                    ));
                }
                apply_strategy(&state, &claims.uid, &strategy_id, &ids, apply)
                    .await
                    .map(|(plan, _)| plan)
            }
            BatchPricing::None => Err(ApiError::bad_request("groupId or strategyId is required.")),
        }
    }
    .await;
    super::listings::response(result, true)
}

/// The daily run: every group with `autoDaily`, oldest apply first. One
/// group's failure is counted and the run goes on.
pub async fn run_daily(state: &DomainState, apply: bool) -> Result<Value, ApiError> {
    let groups = pricing_store::daily_groups(state.write_db())
        .await
        .map_err(from_external)?;
    let (mut done, mut failed, mut changed) = (0, Vec::new(), 0);
    let mut drops_by_seller: std::collections::BTreeMap<
        String,
        Vec<super::price_drop_alerts::DropCandidate>,
    > = std::collections::BTreeMap::new();
    for (uid, group_id) in &groups {
        // The daily run counts what changed and alerts on drops; no caller of it
        // answers for one listing, so the number map is dropped here.
        match apply_group(state, uid, group_id, None, apply, "daily").await {
            Ok((out, _)) => {
                done += 1;
                changed += if apply {
                    out["applied"].as_u64().unwrap_or(0)
                } else {
                    out["plan"].as_array().map_or(0, |p| p.len() as u64)
                };
                if apply {
                    let drops = super::price_drop_alerts::collect_drop_candidates(&out);
                    if !drops.is_empty() {
                        drops_by_seller
                            .entry(uid.clone())
                            .or_default()
                            .extend(drops);
                    }
                }
            }
            Err(error) => failed.push(json!({ "groupId": group_id, "error": error.message })),
        }
    }
    let mut drop_alerts = 0usize;
    if apply {
        for (uid, mut candidates) in drops_by_seller {
            let listing_ids: Vec<Uuid> = candidates.iter().map(|c| c.listing_id).collect();
            if let Ok(rows) =
                pricing_store::listing_rows(state.write_db(), &uid, &listing_ids).await
            {
                if let Ok((comps, _)) = comps_for_opts(
                    state,
                    &uid,
                    &rows,
                    price_check::ReadOpts {
                        zero_only: false,
                        all_sellers: true,
                        exclude_ct_sellers: Vec::new(),
                        use_price_book: true,
                        sources: price_check::ReadSources::default(),
                        unified: false,
                    },
                    false,
                )
                .await
                {
                    super::price_drop_alerts::attach_insights(&mut candidates, &comps);
                }
            }
            drop_alerts +=
                super::price_drop_alerts::record_and_notify_seller(state, &uid, candidates).await;
        }
    }
    Ok(json!({
        "groups": groups.len(),
        "done": done,
        "changed": changed,
        "dropAlerts": drop_alerts,
        "failed": failed,
        "apply": apply,
    }))
}

#[cfg(test)]
mod tests {
    use super::{ct_comps, CtProfile};
    use axum::http::StatusCode;
    use pokoin_external::ct_fees::Channel;

    #[test]
    fn a_connected_identity_nets_at_its_rate_and_excludes_itself() {
        let (channel, exclude) = ct_comps(
            CtProfile::Connected {
                channel: Channel::Direct,
                account_id: "9911".into(),
            },
            true,
        )
        .expect("Apply proceeds on a verified identity");
        assert_eq!(channel, Some(Channel::Direct));
        assert_eq!(exclude, vec!["9911".to_string()]);
    }

    #[test]
    fn a_seller_without_cardtrader_prices_the_market_as_it_is() {
        for apply in [false, true] {
            let (channel, exclude) = ct_comps(CtProfile::Absent, apply).unwrap();
            assert_eq!(channel, None);
            assert!(exclude.is_empty());
        }
    }

    /// The self-undercut ratchet: with the identity unreadable the comps kept the
    /// seller's own live offers in them, so every Apply found its own ask and cut
    /// it by a cent.
    #[test]
    fn an_apply_that_cannot_verify_the_seller_writes_nothing() {
        for reason in [
            "no Firebase Admin credentials",
            "the CardTrader integration could not be read",
            "the connected integration has no CardTrader account id",
        ] {
            let error = ct_comps(CtProfile::Unverified(reason), true)
                .err()
                .unwrap_or_else(|| panic!("Apply must fail closed on {reason}"));
            assert_eq!(error.status, StatusCode::BAD_GATEWAY);
            assert_eq!(error.code.as_deref(), Some("ct_identity_unavailable"));
            assert_eq!(
                error.meta.as_ref().and_then(|meta| meta["reason"].as_str()),
                Some(reason),
                "the response says which read failed"
            );
        }
        // A dry run only shows numbers, so it keeps going and says nothing of its
        // own — it writes no price to regret.
        let (channel, exclude) = ct_comps(CtProfile::Unverified("read failed"), false).unwrap();
        assert_eq!(channel, None);
        assert!(exclude.is_empty());
    }
}
