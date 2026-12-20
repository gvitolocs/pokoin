//! Power Tools session + pricer routes.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::Uri;
use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::{json, Value};

use crate::db::DbPools;
use crate::error::{clean_text, json_response, ApiError, ApiResult};
use crate::powertools as pt;
use crate::price_check::{self, PriceItem};
use crate::price_sources;
use crate::pricing;
use crate::pricing_store;
use crate::pricing_strategies;
use crate::routes::util::{body_json, query_first, require_token};
use crate::state::DomainState;
use crate::time_util;

/// `GET /api/powertools-connect` — safe status + CardTrader account match.
pub async fn status(State(state): State<DomainState>, headers: HeaderMap) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    Ok(json_response(200, json!({ "ok": true, "status": status_for(&state, &identity.uid).await? })))
}

async fn status_for(state: &DomainState, uid: &str) -> ApiResult<Value> {
    let doc = pt::read_power_tools_doc(state.firestore.as_ref(), uid).await?;
    let mut result = pt::safe_power_tools_status(&doc);
    let connected = result.get("connected") == Some(&Value::Bool(true));
    let account = result.get("account").cloned().unwrap_or(Value::Null);
    result["cardtraderMatch"] = if connected {
        pt::cardtrader_match(state.firestore.as_ref(), uid, &account).await?
    } else {
        Value::Null
    };
    Ok(result)
}

/// `POST /api/powertools-connect` — password sign-in or a pasted session jwt.
pub async fn connect(
    State(state): State<DomainState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let payload = body_json(&body).await?;
    let using_password = payload
        .get("session")
        .and_then(Value::as_str)
        .map(|value| value.trim().is_empty())
        .unwrap_or(true);

    let jwt = if using_password {
        let doc = pt::read_power_tools_doc(state.firestore.as_ref(), &identity.uid).await?;
        let data = if doc.exists { doc.data.clone() } else { json!({}) };
        let (blocked, window_start, failed) = pt::login_throttle(&data, time_util::now_ms());
        if blocked {
            return Err(ApiError::new(
                429,
                "Too many Power Tools sign-in attempts. Try again in an hour.",
            )
            .with_code("powertools_login_throttled"));
        }
        let email = payload.get("email").and_then(Value::as_str).unwrap_or_default();
        let password = payload.get("password").and_then(Value::as_str).unwrap_or_default();
        match state.powertools.login_with_password(email, password).await {
            Ok(jwt) => jwt,
            Err(error) => {
                if error.code.as_deref() == Some("powertools_invalid_credentials") {
                    pt::record_failed_login(
                        state.firestore.as_ref(),
                        &identity.uid,
                        window_start,
                        failed,
                    )
                    .await;
                }
                return Err(error);
            }
        }
    } else {
        let raw = payload.get("session").and_then(Value::as_str).unwrap_or_default();
        pt::clean_session_token(raw)?
    };

    let account = state.powertools.fetch_user(&jwt).await.map_err(|mut error| {
        if error.code.as_deref() == Some("powertools_session_expired") {
            error.status = 401;
            error.message = "Power Tools did not accept that session.".into();
        }
        error
    })?;
    pt::store_power_tools_session(state.firestore.as_ref(), &identity.uid, &jwt, &account).await?;
    let status = status_for(&state, &identity.uid).await?;
    Ok(json_response(200, json!({ "ok": true, "status": status })))
}

/// `DELETE /api/powertools-connect` — forget the stored session.
pub async fn disconnect(State(state): State<DomainState>, headers: HeaderMap) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    pt::disconnect_power_tools(state.firestore.as_ref(), &identity.uid).await?;
    let status = status_for(&state, &identity.uid).await?;
    Ok(json_response(200, json!({ "ok": true, "status": status })))
}

/// The canonical Pokoin Silver check (matches `market/src/auth-profile.js`
/// and `pokoin_commerce::handlers::extension::profile_is_silver`): admin, or
/// an unexpired `silverUntil`.
pub fn profile_is_silver(profile: &Value, now_ms: i64) -> bool {
    let role = profile
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    let roles_admin = profile
        .get("roles")
        .and_then(Value::as_array)
        .map(|roles| {
            roles
                .iter()
                .filter_map(Value::as_str)
                .any(|row| row.eq_ignore_ascii_case("admin"))
        })
        .unwrap_or(false);
    let admin = profile.get("admin") == Some(&Value::Bool(true))
        || profile.get("isAdmin") == Some(&Value::Bool(true))
        || role == "admin"
        || roles_admin;
    let until_ms = profile.get("silverUntil").and_then(|v| {
        v.as_i64()
            .or_else(|| v.as_f64().filter(|n| n.is_finite()).map(|n| n as i64))
            .or_else(|| v.as_str().and_then(time_util::ms_from_iso))
    });
    admin || until_ms.map(|ms| ms > now_ms).unwrap_or(false)
}

#[allow(clippy::result_large_err)]
async fn require_silver(state: &DomainState, uid: &str) -> ApiResult<()> {
    let doc = state.firestore.get_doc("users", uid).await?.data;
    if !profile_is_silver(&doc, time_util::now_ms()) {
        return Err(
            ApiError::new(403, "Custom pricing is a Pokoin Silver feature.")
                .with_code("silver_required"),
        );
    }
    Ok(())
}

/// The seller's strategies as stored, upgraded to named strategies without
/// scope (`pricing::upgrade_stored_strategy`), and the raw user document.
async fn read_strategies(state: &DomainState, uid: &str) -> ApiResult<(Value, Vec<Value>)> {
    pricing_strategies::read(state.firestore.as_ref(), uid).await
}

async fn write_strategies(state: &DomainState, uid: &str, strategies: &[Value], extra: Value) -> ApiResult<()> {
    pricing_strategies::write(state.firestore.as_ref(), uid, strategies, extra).await
}

/// Once per seller: every strategy saved with a scope (game, live/paused,
/// condition, language) becomes a pricing group of the same name, holding
/// the listings that scope takes today, and loses its `legacyScope`.
/// Strategies without a scope get no group. Idempotent: the scope is
/// dropped only after its group is written.
async fn migrate_scoped_strategies(state: &DomainState, uid: &str, strategies: &mut [Value]) -> ApiResult<bool> {
    if !strategies.iter().any(|s| s.get("legacyScope").is_some()) {
        return Ok(false);
    }
    let db = state.db.writer()?;
    let rows = pricing_store::seller_rows(&db, uid).await?;
    let mut groups = pricing_store::list_groups(&db, uid).await?;
    let snapshot: Vec<Value> = strategies.to_vec();
    for strategy in strategies.iter_mut() {
        let Some(scope) = strategy.get("legacyScope").cloned() else { continue };
        let base = strategy["name"].as_str().unwrap_or("Strategy").to_string();
        let mut name = base.clone();
        let mut n = 2;
        while groups.iter().any(|g| g["name"].as_str().is_some_and(|other| other.to_lowercase() == name.to_lowercase())) {
            name = format!("{base} ({n})");
            n += 1;
        }
        let group = pricing::sanitize_group(&json!({ "name": name, "strategyId": strategy["id"] }), None, &snapshot, &groups)?;
        pricing_store::upsert_group(&db, uid, &group).await?;
        let ids: Vec<uuid::Uuid> = rows
            .iter()
            .filter(|row| pricing::legacy_scope_matches(&scope, row))
            .filter_map(|row| uuid::Uuid::parse_str(row["id"].as_str()?).ok())
            .collect();
        pricing_store::add_members(&db, uid, group["id"].as_str().unwrap_or(""), &ids).await?;
        groups.push(group);
        if let Some(object) = strategy.as_object_mut() {
            object.remove("legacyScope");
        }
    }
    Ok(true)
}

/// Strategies (each with its one-line summary and the groups using it),
/// groups and pricer settings.
async fn read_profile(state: &DomainState, uid: &str) -> ApiResult<Value> {
    let (data, mut strategies) = read_strategies(state, uid).await?;
    if migrate_scoped_strategies(state, uid, &mut strategies).await? {
        write_strategies(state, uid, &strategies, json!({ "pricingMigratedAt": time_util::iso_from_ms(time_util::now_ms()) })).await?;
    }
    let groups = match state.db.writer() {
        Ok(db) => pricing_store::list_groups(&db, uid).await?,
        Err(_) => Vec::new(),
    };
    let strategies: Vec<Value> = strategies
        .into_iter()
        .map(|mut strategy| {
            strategy["summary"] = json!(pricing::strategy_summary(&strategy));
            strategy["groupNames"] = json!(groups
                .iter()
                .filter(|g| g["strategyId"] == strategy["id"])
                .map(|g| g["name"].clone())
                .collect::<Vec<_>>());
            strategy
        })
        .collect();
    let settings = pricing::sanitize_settings(data.get("pricerSettings"));
    // The edge converts PKN to this currency; without a fresh rate the web
    // falls back to EUR rather than label a wrong number.
    let currency = settings["currency"].as_str().unwrap_or("EUR");
    let currency_rate = if currency == "EUR" {
        json!({ "rate": 1.0, "day": "" })
    } else {
        state
            .db
            .query("pokemon", price_sources::CURRENCY_RATE_SQL, &[json!(currency)])
            .await
            .ok()
            .and_then(|rows| rows.first().cloned())
            .unwrap_or(Value::Null)
    };
    Ok(json!({
        "silver": profile_is_silver(&data, time_util::now_ms()),
        "strategies": strategies,
        "groups": groups,
        "pricerSettings": settings,
        "currencyRate": currency_rate,
    }))
}

/// `GET /api/marketplace-pricing-strategies` — strategies, groups, settings.
pub async fn strategies_get(State(state): State<DomainState>, headers: HeaderMap) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    Ok(json_response(200, read_profile(&state, &identity.uid).await?))
}

/// `POST /api/marketplace-pricing-strategies` — `{ strategy }` creates or
/// edits a named strategy, `{ pricerSettings }` saves the board defaults.
pub async fn strategies_post(
    State(state): State<DomainState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let payload = body_json(&body).await?;
    let mut extra = serde_json::Map::new();
    if let Some(settings) = payload.get("pricerSettings") {
        extra.insert("pricerSettings".into(), pricing::sanitize_settings(Some(settings)));
    }
    let mut saved_id = Value::Null;
    if let Some(strategy) = payload.get("strategy") {
        require_silver(&state, &identity.uid).await?;
        let (saved, _) = pricing_strategies::save(state.firestore.as_ref(), &identity.uid, strategy, Value::Object(extra)).await?;
        saved_id = saved["id"].clone();
    } else if extra.is_empty() {
        return Err(ApiError::bad_request("strategy or pricerSettings body required."));
    } else {
        extra.insert("updatedAt".into(), json!(time_util::iso_from_ms(time_util::now_ms())));
        state.firestore.merge_doc("users", &identity.uid, Value::Object(extra)).await?;
    }
    let mut profile = read_profile(&state, &identity.uid).await?;
    profile["savedId"] = saved_id;
    Ok(json_response(200, profile))
}

/// `DELETE /api/marketplace-pricing-strategies?id=...` — refused (409
/// `strategy_in_use`) while a group uses it.
pub async fn strategies_delete(
    State(state): State<DomainState>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    require_silver(&state, &identity.uid).await?;
    let id = clean_text(Some(&query_first(&uri, "id").unwrap_or_default()), 40);
    if id.is_empty() {
        return Err(ApiError::bad_request("Strategy id is required."));
    }
    pricing_strategies::delete(state.firestore.as_ref(), &state.db.writer()?, &identity.uid, &id).await?;
    Ok(json_response(200, read_profile(&state, &identity.uid).await?))
}

/// `GET /api/marketplace-pricing-groups` — `{ groups, memberships:
/// [[listingId, groupId]] }`.
pub async fn groups_get(State(state): State<DomainState>, headers: HeaderMap) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let db = state.db.writer()?;
    let groups = pricing_store::list_groups(&db, &identity.uid).await?;
    let memberships = pricing_store::memberships(&db, &identity.uid).await?;
    Ok(json_response(200, json!({ "groups": groups, "memberships": memberships })))
}

/// `POST /api/marketplace-pricing-groups` — `{ group: { id?, name,
/// strategyId, autoDaily } }` creates or edits a group; with `add` (listing
/// ids) a new group starts with those listings. `{ groupId, add, remove }`
/// moves listings: `add` into the group (out of any other), `remove` out of
/// their group.
pub async fn groups_post(State(state): State<DomainState>, headers: HeaderMap, body: Bytes) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    require_silver(&state, &identity.uid).await?;
    let uid = identity.uid.as_str();
    let payload = body_json(&body).await?;
    let db = state.db.writer()?;
    let mut group_id = clean_text(payload.get("groupId").and_then(Value::as_str), 40);
    if let Some(input) = payload.get("group") {
        let (_, strategies) = read_strategies(&state, uid).await?;
        let groups = pricing_store::list_groups(&db, uid).await?;
        let id = clean_text(input.get("id").and_then(Value::as_str), 40);
        let existing = groups.iter().find(|g| !id.is_empty() && g["id"] == id.as_str()).cloned();
        if !id.is_empty() && existing.is_none() {
            return Err(ApiError::not_found("Pricing group not found.").with_code("pricing_group_unknown"));
        }
        if existing.is_none() && groups.len() >= pricing::MAX_GROUPS {
            return Err(ApiError::bad_request(format!("You can keep up to {} groups.", pricing::MAX_GROUPS)));
        }
        let others: Vec<Value> = groups.iter().filter(|g| g["id"] != id.as_str() || id.is_empty()).cloned().collect();
        let group = pricing::sanitize_group(input, existing.as_ref(), &strategies, &others)?;
        pricing_store::upsert_group(&db, uid, &group).await?;
        group_id = group["id"].as_str().unwrap_or("").to_string();
    }
    let add = pricing_store::listing_ids(payload.get("add").unwrap_or(&Value::Null));
    let remove = pricing_store::listing_ids(payload.get("remove").unwrap_or(&Value::Null));
    let mut added = 0;
    if !add.is_empty() {
        if pricing_store::group(&db, uid, &group_id).await?.is_none() {
            return Err(ApiError::not_found("Pricing group not found.").with_code("pricing_group_unknown"));
        }
        added = pricing_store::add_members(&db, uid, &group_id, &add).await?;
    }
    let removed = pricing_store::remove_members(&db, uid, &remove).await?;
    if payload.get("group").is_none() && add.is_empty() && remove.is_empty() {
        return Err(ApiError::bad_request("group, add or remove body required."));
    }
    let groups = pricing_store::list_groups(&db, uid).await?;
    let memberships = pricing_store::memberships(&db, uid).await?;
    Ok(json_response(200, json!({
        "groupId": if group_id.is_empty() { Value::Null } else { json!(group_id) },
        "added": added, "removed": removed, "groups": groups, "memberships": memberships,
    })))
}

/// `DELETE /api/marketplace-pricing-groups?id=pg_…` — its listings leave it
/// and keep their prices.
pub async fn groups_delete(State(state): State<DomainState>, headers: HeaderMap, uri: Uri) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    require_silver(&state, &identity.uid).await?;
    let id = clean_text(Some(&query_first(&uri, "id").unwrap_or_default()), 40);
    if id.is_empty() {
        return Err(ApiError::bad_request("Group id is required."));
    }
    let db = state.db.writer()?;
    if !pricing_store::delete_group(&db, &identity.uid, &id).await? {
        return Err(ApiError::not_found("Pricing group not found.").with_code("pricing_group_unknown"));
    }
    let groups = pricing_store::list_groups(&db, &identity.uid).await?;
    let memberships = pricing_store::memberships(&db, &identity.uid).await?;
    Ok(json_response(200, json!({ "groups": groups, "memberships": memberships })))
}

/// `GET /api/marketplace-price-check` — per-listing market comps.
pub async fn price_check(
    State(state): State<DomainState>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let items = query_first(&uri, "items").unwrap_or_default();
    let game = pokoin_api_common::game::parse_game_from_request(
        &pokoin_api_common::http::header_pairs(&headers),
        query_first(&uri, "game").as_deref(),
        query_first(&uri, "marketplaceGame").as_deref(),
    );
    // Comps net of this seller's own CardTrader commission when connected,
    // and excluding this seller's own CardTrader account from live floors so
    // an undercut strategy never undercuts the seller's own listings.
    let profile = crate::ct_fees::seller_ct_profile_cached(
        state.firestore.as_ref(),
        &state.db,
        &identity.uid,
    )
    .await;
    let channel = profile.as_ref().map(|entry| entry.channel);
    let exclude_ct_sellers = profile
        .and_then(|entry| entry.account_id)
        .into_iter()
        .collect();
    // A CardTrader Zero-only strategy reads the comp's Zero maps, which only
    // a Zero read produces: the desk asks for it when the picked rule says so.
    let unified = crate::price_check::parse_zero_only(query_first(&uri, "unified").as_deref());
    let opts = crate::price_check::ReadOpts {
        zero_only: unified
            || crate::price_check::parse_zero_only(query_first(&uri, "zeroOnly").as_deref()),
        all_sellers: unified
            || crate::price_check::parse_all_sellers(query_first(&uri, "allSellers").as_deref()),
        exclude_ct_sellers,
        use_price_book: true,
        unified,
        ..Default::default()
    };
    let payload = crate::price_check::handle_for_with_arc(
        &state.db,
        Some(state.firestore.clone()),
        &game,
        &items,
        &identity.uid,
        channel,
        opts,
    )
    .await
    .map_err(|error| *error)?;
    let mut response = json_response(200, payload);
    response
        .headers_mut()
        .insert("Cache-Control", "private, max-age=30".parse().unwrap());
    Ok(response)
}

/// `GET /api/scan-price-comps` — dedicated fast unified pricing endpoint for
/// ScanDesk prefetching and instant strategy switching. Returns all strategy
/// baselines (CardTrader Pro, CardTrader Zero, CardTrader All Sellers,
/// Cardmarket Offers, Cardmarket Price Guide, TCGplayer, Pokoin) in one payload
/// while skipping unused 30-day listed history queries.
#[allow(clippy::result_large_err)]
pub async fn scan_price_comps(
    State(state): State<DomainState>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let items = query_first(&uri, "items").unwrap_or_default();
    let game = pokoin_api_common::game::parse_game_from_request(
        &pokoin_api_common::http::header_pairs(&headers),
        query_first(&uri, "game").as_deref(),
        query_first(&uri, "marketplaceGame").as_deref(),
    );
    let profile = crate::ct_fees::seller_ct_profile_cached(
        state.firestore.as_ref(),
        &state.db,
        &identity.uid,
    )
    .await;
    let channel = profile.as_ref().map(|entry| entry.channel);
    let exclude_ct_sellers = profile
        .and_then(|entry| entry.account_id)
        .into_iter()
        .collect();
    let opts = crate::price_check::ReadOpts {
        zero_only: true,
        all_sellers: true,
        exclude_ct_sellers,
        use_price_book: true,
        unified: true,
        sources: crate::price_check::ReadSources {
            ct_listed: false,
            ..crate::price_check::ReadSources::ALL
        },
    };
    let payload = crate::price_check::handle_for_with_arc(
        &state.db,
        Some(state.firestore.clone()),
        &game,
        &items,
        &identity.uid,
        channel,
        opts,
    )
    .await
    .map_err(|error| *error)?;
    maybe_spawn_scan_cm_prefetch(&state, &identity.uid, &game, &items, &payload);
    let mut response = json_response(200, payload);
    response
        .headers_mut()
        .insert("Cache-Control", "private, max-age=30".parse().unwrap());
    Ok(response)
}

const CM_PREFETCH_DEDUP_TTL: Duration = Duration::from_secs(90);
const CM_PREFETCH_USER_WINDOW: Duration = Duration::from_secs(300);
const CM_PREFETCH_USER_LIMIT: usize = 80;
const CM_PREFETCH_MAX_ITEMS: usize = 20;
const CM_LIVE_MAX_ITEMS: usize = 5;

#[derive(Clone, Debug)]
struct CmPrefetchItem {
    card_id: String,
    game: String,
    condition: String,
    language: String,
    reverse: bool,
    first_edition: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CmFetchMode {
    Live,
    Prefetch,
}

fn parse_cm_fetch_mode(raw: Option<&str>) -> CmFetchMode {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("prefetch") | Some("async") | Some("enqueue") => CmFetchMode::Prefetch,
        _ => CmFetchMode::Live,
    }
}

#[derive(Default)]
struct CmPrefetchGuard {
    in_flight: HashMap<(i64, String), Instant>,
    user_hits: HashMap<String, Vec<Instant>>,
}

impl CmPrefetchGuard {
    fn claim(
        &mut self,
        uid: &str,
        items: Vec<(CmPrefetchItem, i64)>,
        now: Instant,
        dedup_ttl: Duration,
        user_window: Duration,
        user_limit: usize,
    ) -> (Vec<(CmPrefetchItem, i64)>, Vec<String>, bool) {
        self.in_flight
            .retain(|_, seen| now.saturating_duration_since(*seen) < dedup_ttl);
        let hits = self.user_hits.entry(uid.to_string()).or_default();
        hits.retain(|seen| now.saturating_duration_since(*seen) < user_window);
        if self.user_hits.len() > 2_000 {
            self.user_hits.retain(|_, list| {
                list.retain(|seen| now.saturating_duration_since(*seen) < user_window);
                !list.is_empty()
            });
        }

        let mut allowed = Vec::new();
        let mut deduped = Vec::new();
        let mut rate_limited = false;
        let hits = self.user_hits.entry(uid.to_string()).or_default();

        for (it, pid) in items {
            let key = (pid, it.language.clone());
            if self.in_flight.contains_key(&key) {
                deduped.push(it.card_id);
                continue;
            }
            if hits.len() >= user_limit {
                rate_limited = true;
                continue;
            }
            self.in_flight.insert(key, now);
            hits.push(now);
            allowed.push((it, pid));
        }
        (allowed, deduped, rate_limited)
    }
}

fn cm_prefetch_guard() -> &'static Mutex<CmPrefetchGuard> {
    static GUARD: OnceLock<Mutex<CmPrefetchGuard>> = OnceLock::new();
    GUARD.get_or_init(Default::default)
}

fn cm_hub_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(40))
            .build()
            .expect("cm hub reqwest client")
    })
}

fn is_cm_comp_daily_fresh(comp: Option<&Value>, today_utc: &str) -> bool {
    let Some(as_of) = comp
        .and_then(|c| c.get("sources"))
        .and_then(|s| s.get("cardmarketoffers"))
        .and_then(|cm| cm.get("asOf"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| s.len() >= 10)
    else {
        return false;
    };
    &as_of[..10] >= today_utc
}

fn collect_cold_scan_cm_items(
    default_game: &str,
    parsed_items: &[PriceItem],
    payload: &Value,
    today_utc: &str,
) -> Vec<CmPrefetchItem> {
    let prices = payload.get("prices").and_then(Value::as_object);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in parsed_items {
        if item.card_id.is_empty() || item.one_of_a_kind() {
            continue;
        }
        let item_key = price_check::price_check_key(item);
        let comp = prices.and_then(|map| map.get(&item_key).or_else(|| map.get(&item.card_id)));
        if is_cm_comp_daily_fresh(comp, today_utc) {
            continue;
        }
        let g = item
            .game
            .as_deref()
            .unwrap_or(default_game)
            .trim()
            .to_ascii_lowercase();
        let g = if g.is_empty() {
            "pokemon".to_string()
        } else {
            g
        };
        let lang = if item.language.trim().is_empty() {
            "EN".to_string()
        } else {
            item.language.trim().to_ascii_uppercase()
        };
        if !seen.insert((g.clone(), item.card_id.clone(), lang.clone())) {
            continue;
        }
        out.push(CmPrefetchItem {
            card_id: item.card_id.clone(),
            game: g,
            condition: if item.condition.is_empty() {
                "NM".to_string()
            } else {
                item.condition.clone()
            },
            language: lang,
            reverse: item.reverse || item.foil,
            first_edition: item.first_edition,
        });
        if out.len() >= CM_PREFETCH_MAX_ITEMS {
            break;
        }
    }
    out
}

async fn resolve_cm_products(
    db: &DbPools,
    req_items: Vec<CmPrefetchItem>,
) -> (Vec<(CmPrefetchItem, i64)>, Vec<String>) {
    let catalogs = crate::powertools_games::catalogs();
    let mut by_game: HashMap<String, Vec<CmPrefetchItem>> = HashMap::new();
    for it in req_items {
        by_game.entry(it.game.clone()).or_default().push(it);
    }

    let mut resolved: Vec<(CmPrefetchItem, i64)> = Vec::new();
    let mut missing_ids: Vec<String> = Vec::new();

    for (game, items) in by_game {
        let Some((_, table)) = catalogs.iter().find(|(g, _)| g == &game) else {
            for it in items {
                missing_ids.push(it.card_id);
            }
            continue;
        };
        let mut ct_map: HashMap<String, i64> = HashMap::new();
        if game == "pokemon" {
            let num_ids: Vec<i64> = items
                .iter()
                .filter_map(|it| it.card_id.parse::<i64>().ok())
                .collect();
            if !num_ids.is_empty() {
                if let Ok(rows) = db
                    .query(
                        "pokemon",
                        "select card_id::text as card_id, ct_id::bigint as ct_id from public.marketplace_cards where card_id = any($1::bigint[]) and ct_id is not null",
                        &[json!(num_ids)],
                    )
                    .await
                {
                    for row in rows {
                        if let (Some(cid), Some(ct)) = (
                            row.get("card_id").and_then(Value::as_str),
                            row.get("ct_id").and_then(Value::as_i64),
                        ) {
                            ct_map.insert(cid.to_string(), ct);
                        }
                    }
                }
            }
        }
        let mut ct_ids = Vec::new();
        for it in &items {
            let ct = ct_map.get(&it.card_id).copied().or_else(|| {
                it.card_id
                    .parse::<i64>()
                    .ok()
                    .map(|n| if n % 2 == 0 { n / 2 } else { n })
            });
            if let Some(ct_id) = ct {
                ct_map.insert(it.card_id.clone(), ct_id);
                ct_ids.push(ct_id);
            }
        }
        ct_ids.sort_unstable();
        ct_ids.dedup();

        let cm_products = price_sources::fetch_cm_products(db, &game, table, &ct_ids)
            .await
            .unwrap_or_default();

        for it in items {
            let cm_id = ct_map
                .get(&it.card_id)
                .and_then(|ct_id| cm_products.get(ct_id))
                .and_then(|ids| ids.first().copied());
            if let Some(pid) = cm_id {
                resolved.push((it, pid));
            } else {
                missing_ids.push(it.card_id);
            }
        }
    }

    (resolved, missing_ids)
}

async fn query_daily_cm_fresh(db: &DbPools, product_ids: &[i64]) -> HashSet<(i64, String)> {
    let mut fresh = HashSet::new();
    if product_ids.is_empty() {
        return fresh;
    }
    if let Ok(rows) = db
        .query(
            "pokemon",
            "select distinct cm_product_id::bigint as cm_product_id, language \
             from public.cardmarket_offer_minimums \
             where cm_product_id = any($1::bigint[]) \
               and observed_at >= now() - interval '24 hours'",
            &[json!(product_ids)],
        )
        .await
    {
        for row in rows {
            if let (Some(pid), Some(lang)) = (
                row.get("cm_product_id").and_then(Value::as_i64),
                row.get("language").and_then(Value::as_str),
            ) {
                fresh.insert((pid, lang.to_string()));
            }
        }
    }
    fresh
}

fn has_daily_cm_row(fresh: &HashSet<(i64, String)>, pid: i64, lang: &str) -> bool {
    fresh.contains(&(pid, lang.to_string())) || fresh.contains(&(pid, "*".to_string()))
}

fn maybe_spawn_scan_cm_prefetch(
    state: &DomainState,
    uid: &str,
    default_game: &str,
    raw_items: &str,
    payload: &Value,
) {
    let (Some(hub_url), Some(hub_token)) = (
        state.config.cm_probe_url.clone(),
        state.config.cm_probe_token.clone(),
    ) else {
        return;
    };
    let parsed = price_check::parse_items(raw_items);
    if parsed.is_empty() {
        return;
    }
    let today_utc = time_util::utc_day_key_from_ms(time_util::now_ms());
    let cold_items = collect_cold_scan_cm_items(default_game, &parsed, payload, &today_utc);
    if cold_items.is_empty() {
        return;
    }
    let db = state.db.clone();
    let uid = uid.to_string();
    tokio::spawn(async move {
        let (resolved, _) = resolve_cm_products(&db, cold_items).await;
        if resolved.is_empty() {
            return;
        }
        let mut all_pids: Vec<i64> = resolved.iter().map(|(_, pid)| *pid).collect();
        all_pids.sort_unstable();
        all_pids.dedup();
        let fresh = query_daily_cm_fresh(&db, &all_pids).await;
        let stale: Vec<(CmPrefetchItem, i64)> = resolved
            .into_iter()
            .filter(|(it, pid)| !has_daily_cm_row(&fresh, *pid, &it.language))
            .collect();
        if stale.is_empty() {
            return;
        }
        let (to_enqueue, _, _) = {
            let mut guard = cm_prefetch_guard()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.claim(
                &uid,
                stale,
                Instant::now(),
                CM_PREFETCH_DEDUP_TTL,
                CM_PREFETCH_USER_WINDOW,
                CM_PREFETCH_USER_LIMIT,
            )
        };
        if to_enqueue.is_empty() {
            return;
        }
        let enqueue_url = format!("{}/v1/fleet/enqueue", hub_url.trim_end_matches('/'));
        let body_items: Vec<Value> = to_enqueue
            .iter()
            .map(|(it, pid)| {
                json!({
                    "cardId": it.card_id,
                    "idProduct": pid,
                    "language": it.language,
                })
            })
            .collect();
        let _ = cm_hub_client()
            .post(&enqueue_url)
            .timeout(Duration::from_secs(6))
            .header("Authorization", format!("Bearer {hub_token}"))
            .json(&json!({ "items": body_items, "promote_daily": true }))
            .send()
            .await;
    });
}

/// `POST /api/marketplace-cm-fetch` — Authenticated on-demand Cardmarket offer
/// prefetch & live fetch for all users (normal users, testers, and Silver
/// sellers). Checks Postgres for a fresh daily (<24h) observation first so
/// already-dumped cards never hit Cardmarket; routes cold misses to the
/// load-balanced `pokoin-cm-hub` fleet (`POST /v1/fleet/enqueue` in non-blocking
/// `"prefetch"` mode, or `POST /probe/cm-offers` in synchronous `"live"` mode).
#[allow(clippy::result_large_err)]
pub async fn cm_fetch(
    State(state): State<DomainState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let payload = body_json(&body).await?;
    let mode = parse_cm_fetch_mode(payload.get("mode").and_then(Value::as_str));
    let mode_label = match mode {
        CmFetchMode::Prefetch => "prefetch",
        CmFetchMode::Live => "live",
    };
    let raw_items = payload
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| ApiError::bad_request("items array is required."))?;
    if raw_items.is_empty() {
        return Ok(json_response(
            200,
            json!({
                "ok": true,
                "mode": mode_label,
                "configured": state.config.cm_probe_url.is_some(),
                "cached": [],
                "queued": [],
                "inFlight": [],
                "fetched": [],
                "missing": [],
                "challenge": false,
            }),
        ));
    }

    let default_game =
        clean_text(payload.get("game").and_then(Value::as_str), 32).to_ascii_lowercase();
    let default_game = if default_game.is_empty() {
        "pokemon".to_string()
    } else {
        default_game
    };

    let max_items = match mode {
        CmFetchMode::Prefetch => CM_PREFETCH_MAX_ITEMS,
        CmFetchMode::Live => CM_LIVE_MAX_ITEMS,
    };
    let mut req_items = Vec::new();
    for entry in raw_items.iter().take(max_items) {
        let card_id = clean_text(entry.get("cardId").and_then(Value::as_str), 40);
        if card_id.is_empty() {
            continue;
        }
        let game = clean_text(entry.get("game").and_then(Value::as_str), 32).to_ascii_lowercase();
        let game = if game.is_empty() {
            default_game.clone()
        } else {
            game
        };
        let condition =
            clean_text(entry.get("condition").and_then(Value::as_str), 16).to_ascii_uppercase();
        let condition = match condition.as_str() {
            "NM" | "MT" | "MINT" => "NM",
            "SP" | "EX" | "LP" => "SP",
            "MP" | "GD" => "MP",
            "PL" => "PL",
            "PO" | "POOR" => "Poor",
            _ => "NM",
        }
        .to_string();
        let language =
            clean_text(entry.get("language").and_then(Value::as_str), 8).to_ascii_uppercase();
        let language = if language.is_empty() {
            "EN".to_string()
        } else {
            language
        };
        req_items.push(CmPrefetchItem {
            card_id,
            game,
            condition,
            language,
            reverse: entry.get("reverse") == Some(&Value::Bool(true))
                || entry.get("foil") == Some(&Value::Bool(true)),
            first_edition: entry.get("firstEdition") == Some(&Value::Bool(true)),
        });
    }

    let (resolved, mut missing_ids) = resolve_cm_products(&state.db, req_items).await;

    let mut all_pids: Vec<i64> = resolved.iter().map(|(_, pid)| *pid).collect();
    all_pids.sort_unstable();
    all_pids.dedup();
    let daily_fresh = query_daily_cm_fresh(&state.db, &all_pids).await;

    let mut cached_ids: Vec<String> = Vec::new();
    let mut to_probe: Vec<(CmPrefetchItem, i64)> = Vec::new();

    for (it, pid) in resolved {
        // Daily dumps and fleet scrapes capture every condition and finish for
        // the product/language in one page load. If Postgres already holds an
        // observation from the last 24 hours for this product and language (or
        // wildcard `*`), treat as cached and never re-scrape live.
        if has_daily_cm_row(&daily_fresh, pid, &it.language) {
            cached_ids.push(it.card_id);
        } else {
            to_probe.push((it, pid));
        }
    }

    let configured = state.config.cm_probe_url.is_some() && state.config.cm_probe_token.is_some();
    if to_probe.is_empty() || !configured {
        for (it, _) in to_probe {
            missing_ids.push(it.card_id);
        }
        return Ok(json_response(
            200,
            json!({
                "ok": true,
                "mode": mode_label,
                "configured": configured,
                "cached": cached_ids,
                "queued": [],
                "inFlight": [],
                "fetched": [],
                "missing": missing_ids,
                "challenge": false,
            }),
        ));
    }

    let hub_base = state
        .config
        .cm_probe_url
        .as_deref()
        .unwrap_or("")
        .trim_end_matches('/');
    let probe_token = state.config.cm_probe_token.as_deref().unwrap_or("");

    if mode == CmFetchMode::Prefetch {
        let (to_enqueue, mut in_flight_ids, rate_limited) = {
            let mut guard = cm_prefetch_guard()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.claim(
                &identity.uid,
                to_probe,
                Instant::now(),
                CM_PREFETCH_DEDUP_TTL,
                CM_PREFETCH_USER_WINDOW,
                CM_PREFETCH_USER_LIMIT,
            )
        };
        if to_enqueue.is_empty() {
            return Ok(json_response(
                200,
                json!({
                    "ok": true,
                    "mode": "prefetch",
                    "configured": configured,
                    "cached": cached_ids,
                    "queued": [],
                    "inFlight": in_flight_ids,
                    "fetched": [],
                    "missing": missing_ids,
                    "rateLimited": rate_limited,
                    "challenge": false,
                }),
            ));
        }
        let pid_to_card: HashMap<i64, String> = to_enqueue
            .iter()
            .map(|(it, pid)| (*pid, it.card_id.clone()))
            .collect();
        let enqueue_items: Vec<Value> = to_enqueue
            .iter()
            .map(|(it, pid)| {
                json!({
                    "cardId": it.card_id,
                    "idProduct": pid,
                    "language": it.language,
                })
            })
            .collect();
        let mut queued_ids: Vec<String> = Vec::new();
        let mut active_workers: u64 = 0;
        let enqueue_url = format!("{hub_base}/v1/fleet/enqueue");
        match cm_hub_client()
            .post(&enqueue_url)
            .timeout(Duration::from_secs(8))
            .header("Authorization", format!("Bearer {probe_token}"))
            .json(&json!({ "items": enqueue_items, "promote_daily": true }))
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => {
                if let Ok(val) = resp.json::<Value>().await {
                    active_workers = val
                        .get("active_workers")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    if let Some(arr) = val.get("queued").and_then(Value::as_array) {
                        for pid in arr.iter().filter_map(Value::as_i64) {
                            if let Some(cid) = pid_to_card.get(&pid) {
                                queued_ids.push(cid.clone());
                            }
                        }
                    }
                    if let Some(arr) = val.get("already_fresh").and_then(Value::as_array) {
                        for pid in arr.iter().filter_map(Value::as_i64) {
                            if let Some(cid) = pid_to_card.get(&pid) {
                                cached_ids.push(cid.clone());
                            }
                        }
                    }
                    if let Some(arr) = val.get("in_flight").and_then(Value::as_array) {
                        for pid in arr.iter().filter_map(Value::as_i64) {
                            if let Some(cid) = pid_to_card.get(&pid) {
                                in_flight_ids.push(cid.clone());
                            }
                        }
                    }
                    if let Some(arr) = val.get("unknown").and_then(Value::as_array) {
                        for pid in arr.iter().filter_map(Value::as_i64) {
                            if let Some(cid) = pid_to_card.get(&pid) {
                                missing_ids.push(cid.clone());
                            }
                        }
                    }
                }
            }
            Ok(resp) => {
                tracing::warn!(status = %resp.status(), "cm hub enqueue returned non-2xx");
                for (it, _) in to_enqueue {
                    missing_ids.push(it.card_id);
                }
            }
            Err(err) => {
                tracing::warn!(error = %err, "cm hub enqueue request failed");
                for (it, _) in to_enqueue {
                    missing_ids.push(it.card_id);
                }
            }
        }
        return Ok(json_response(
            200,
            json!({
                "ok": true,
                "mode": "prefetch",
                "configured": configured,
                "cached": cached_ids,
                "queued": queued_ids,
                "inFlight": in_flight_ids,
                "fetched": [],
                "missing": missing_ids,
                "activeWorkers": active_workers,
                "rateLimited": rate_limited,
                "challenge": false,
            }),
        ));
    }

    let (to_live, in_flight_ids, rate_limited) = {
        let mut guard = cm_prefetch_guard()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.claim(
            &identity.uid,
            to_probe,
            Instant::now(),
            CM_PREFETCH_DEDUP_TTL,
            CM_PREFETCH_USER_WINDOW,
            CM_PREFETCH_USER_LIMIT,
        )
    };
    if to_live.is_empty() {
        return Ok(json_response(
            200,
            json!({
                "ok": true,
                "mode": "live",
                "configured": configured,
                "cached": cached_ids,
                "queued": [],
                "inFlight": in_flight_ids,
                "fetched": [],
                "missing": missing_ids,
                "rateLimited": rate_limited,
                "challenge": false,
            }),
        ));
    }

    let probe_url = format!("{hub_base}/probe/cm-offers");
    let probe_items: Vec<Value> = to_live
        .iter()
        .map(|(it, pid)| {
            json!({
                "cardId": it.card_id,
                "idProduct": pid,
                "language": it.language,
                "condition": it.condition,
                "reverse": if it.reverse { "Y" } else { "N" },
                "firstEdition": if it.first_edition { "Y" } else { "*" },
            })
        })
        .collect();

    let probed_pids: Vec<i64> = to_live.iter().map(|(_, pid)| *pid).collect();
    let mut fetched_ids: Vec<String> = Vec::new();
    let mut challenge = false;
    match cm_hub_client()
        .post(&probe_url)
        .header("Authorization", format!("Bearer {probe_token}"))
        .json(&json!({ "items": probe_items }))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(val) = resp.json::<Value>().await {
                challenge = val.get("challenge") == Some(&Value::Bool(true));
                if let Some(arr) = val.get("fetched").and_then(Value::as_array) {
                    for v in arr {
                        if let Some(cid) = v.as_str() {
                            fetched_ids.push(cid.to_string());
                        }
                    }
                }
                if let Some(arr) = val.get("missing").and_then(Value::as_array) {
                    for v in arr {
                        if let Some(cid) = v.as_str() {
                            missing_ids.push(cid.to_string());
                        }
                    }
                }
            }
        }
        Ok(resp) => {
            tracing::warn!(status = %resp.status(), "cm probe relay returned non-2xx");
            for (it, _) in to_live {
                missing_ids.push(it.card_id);
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "cm probe relay request failed");
            for (it, _) in to_live {
                missing_ids.push(it.card_id);
            }
        }
    }

    if !fetched_ids.is_empty() {
        price_sources::invalidate_cm_floors(&probed_pids);
    }

    Ok(json_response(
        200,
        json!({
            "ok": true,
            "mode": "live",
            "configured": configured,
            "cached": cached_ids,
            "queued": [],
            "inFlight": in_flight_ids,
            "fetched": fetched_ids,
            "missing": missing_ids,
            "rateLimited": rate_limited,
            "challenge": challenge,
        }),
    ))
}

#[cfg(test)]
mod silver_tests {
    use super::*;

    #[test]
    fn profile_is_silver_matches_site_rule() {
        let now = 1_700_000_000_000i64;
        assert!(!profile_is_silver(&json!({}), now));
        assert!(!profile_is_silver(&json!({ "role": "silver" }), now));
        assert!(profile_is_silver(&json!({ "role": "admin" }), now));
        assert!(profile_is_silver(&json!({ "admin": true }), now));
        assert!(profile_is_silver(
            &json!({ "silverUntil": now + 60_000 }),
            now
        ));
        assert!(!profile_is_silver(
            &json!({ "silverUntil": now - 60_000 }),
            now
        ));
        assert!(profile_is_silver(
            &json!({ "silverUntil": "2099-01-01T00:00:00Z" }),
            now
        ));
        assert!(!profile_is_silver(
            &json!({ "silverUntil": "2000-01-01T00:00:00Z" }),
            now
        ));
    }

    #[test]
    fn cm_prefetch_mode_and_daily_freshness_behave_as_expected() {
        assert_eq!(parse_cm_fetch_mode(None), CmFetchMode::Live);
        assert_eq!(parse_cm_fetch_mode(Some("live")), CmFetchMode::Live);
        assert_eq!(parse_cm_fetch_mode(Some("prefetch")), CmFetchMode::Prefetch);
        assert_eq!(parse_cm_fetch_mode(Some("PREFETCH")), CmFetchMode::Prefetch);

        let today = "2026-12-20";
        assert!(!is_cm_comp_daily_fresh(None, today));
        assert!(!is_cm_comp_daily_fresh(
            Some(&json!({ "sources": {} })),
            today
        ));
        assert!(!is_cm_comp_daily_fresh(
            Some(&json!({ "sources": { "cardmarketoffers": { "asOf": "2026-12-18" } } })),
            today
        ));
        assert!(is_cm_comp_daily_fresh(
            Some(&json!({ "sources": { "cardmarketoffers": { "asOf": "2026-12-20" } } })),
            today
        ));
    }

    #[test]
    fn cm_prefetch_guard_deduplicates_and_rate_limits_per_user() {
        let mut guard = CmPrefetchGuard::default();
        let t0 = Instant::now();
        let make = |cid: &str, pid: i64| {
            (
                CmPrefetchItem {
                    card_id: cid.to_string(),
                    game: "pokemon".to_string(),
                    condition: "NM".to_string(),
                    language: "EN".to_string(),
                    reverse: false,
                    first_edition: false,
                },
                pid,
            )
        };
        let (allowed, deduped, limited) = guard.claim(
            "tester-1",
            vec![
                make("1", 101),
                make("1-dup", 101),
                make("2", 102),
                make("3", 103),
            ],
            t0,
            Duration::from_secs(90),
            Duration::from_secs(300),
            2,
        );
        assert_eq!(allowed.len(), 2);
        assert_eq!(deduped, vec!["1-dup".to_string()]);
        assert!(limited);
        // A different normal user still has their own budget, though pid 101 is globally deduped.
        let (allowed2, deduped2, limited2) = guard.claim(
            "normal-user-2",
            vec![make("1", 101), make("4", 104)],
            t0,
            Duration::from_secs(90),
            Duration::from_secs(300),
            2,
        );
        assert_eq!(allowed2.len(), 1);
        assert_eq!(allowed2[0].1, 104);
        assert_eq!(deduped2, vec!["1".to_string()]);
        assert!(!limited2);
    }
}
