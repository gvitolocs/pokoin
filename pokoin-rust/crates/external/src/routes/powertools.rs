//! Power Tools session + pricer routes.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::Uri;
use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::{json, Value};

use crate::error::{clean_text, json_response, ApiError, ApiResult};
use crate::powertools as pt;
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
    let mut response = json_response(200, payload);
    response
        .headers_mut()
        .insert("Cache-Control", "private, max-age=30".parse().unwrap());
    Ok(response)
}


/// `POST /api/marketplace-cm-fetch` — Silver-only on-demand Cardmarket offer
/// fetch for cards missing from both the daily top-card dump and the weekly
/// catalog dump. Checks Postgres first so already-dumped cards never hit
/// live Cardmarket; forwards only truly missing items (up to 5 per call) to
/// the nespc probe relay when configured.
#[allow(clippy::result_large_err)]
pub async fn cm_fetch(
    State(state): State<DomainState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    require_silver(&state, &identity.uid).await?;
    let payload = body_json(&body).await?;
    let raw_items = payload
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| ApiError::bad_request("items array is required."))?;
    if raw_items.is_empty() {
        return Ok(json_response(
            200,
            json!({
                "ok": true,
                "configured": state.config.cm_probe_url.is_some(),
                "cached": [],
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

    #[derive(Clone)]
    struct ReqItem {
        card_id: String,
        game: String,
        condition: String,
        language: String,
        reverse: bool,
        first_edition: bool,
    }

    let mut req_items = Vec::new();
    for entry in raw_items.iter().take(5) {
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
        req_items.push(ReqItem {
            card_id,
            game,
            condition,
            language,
            reverse: entry.get("reverse") == Some(&Value::Bool(true))
                || entry.get("foil") == Some(&Value::Bool(true)),
            first_edition: entry.get("firstEdition") == Some(&Value::Bool(true)),
        });
    }

    let catalogs = crate::powertools_games::catalogs();
    let mut by_game: std::collections::HashMap<String, Vec<ReqItem>> =
        std::collections::HashMap::new();
    for it in req_items {
        by_game.entry(it.game.clone()).or_default().push(it);
    }

    let mut resolved: Vec<(ReqItem, i64)> = Vec::new();
    let mut missing_ids: Vec<String> = Vec::new();

    for (game, items) in by_game {
        let Some((_, table)) = catalogs.iter().find(|(g, _)| g == &game) else {
            for it in items {
                missing_ids.push(it.card_id);
            }
            continue;
        };
        let mut ct_map: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
        if game == "pokemon" {
            let num_ids: Vec<i64> = items
                .iter()
                .filter_map(|it| it.card_id.parse::<i64>().ok())
                .collect();
            if !num_ids.is_empty() {
                if let Ok(rows) = state
                    .db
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

        let cm_products = price_sources::fetch_cm_products(&state.db, &game, table, &ct_ids)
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

    let mut all_pids: Vec<i64> = resolved.iter().map(|(_, pid)| *pid).collect();
    all_pids.sort_unstable();
    all_pids.dedup();
    let existing = price_sources::fetch_cm_floors(&state.db, "pokemon", &all_pids)
        .await
        .unwrap_or_default();

    let mut cached_ids: Vec<String> = Vec::new();
    let mut to_probe: Vec<(ReqItem, i64)> = Vec::new();

    for (it, pid) in resolved {
        // Daily/weekly/monthly dumps and on-demand probes scrape every condition
        // and finish for the product/language in one page load. If Postgres already
        // has any fresh floor for this product and language (or wildcard `*`), a
        // missing condition/finish/sellerType simply means zero offers exist on
        // Cardmarket — treat as cached and never re-probe live.
        let has_fresh = existing.get(&pid).is_some_and(|floors| {
            floors
                .iter()
                .any(|f| f.language == it.language || f.language == "*")
        });
        if has_fresh {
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
                "configured": configured,
                "cached": cached_ids,
                "fetched": [],
                "missing": missing_ids,
                "challenge": false,
            }),
        ));
    }

    let probe_url = format!(
        "{}/probe/cm-offers",
        state.config.cm_probe_url.as_deref().unwrap_or("")
    );
    let probe_token = state.config.cm_probe_token.as_deref().unwrap_or("");
    let probe_items: Vec<Value> = to_probe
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

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(40))
        .build()
        .map_err(|e| ApiError::upstream(format!("probe client error: {e}")))?;

    let probed_pids: Vec<i64> = to_probe.iter().map(|(_, pid)| *pid).collect();
    let mut fetched_ids: Vec<String> = Vec::new();
    let mut challenge = false;
    match client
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
            for (it, _) in to_probe {
                missing_ids.push(it.card_id);
            }
        }
        Err(err) => {
            tracing::warn!(error = %err, "cm probe relay request failed");
            for (it, _) in to_probe {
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
            "configured": configured,
            "cached": cached_ids,
            "fetched": fetched_ids,
            "missing": missing_ids,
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
}
