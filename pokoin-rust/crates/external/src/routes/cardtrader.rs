//! CardTrader integration, inventory reconcile, webhook and Zero routes.

#![allow(clippy::result_large_err)]

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, Uri};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use crate::cardtrader::decisions::{self, DecisionRecord, MismatchKind, SyncDecision};
use crate::cardtrader::sync::ReconcileStore;
use crate::cardtrader::{client, integration, link, sync, sync_core, webhook, zero};
use crate::cardtrader_listings;
use crate::cardtrader_live;
use crate::error::{
    clean_text, clean_text_value, header_value, json_response, ApiError, ApiResult,
};
use crate::powertools;
use crate::routes::util::{body_json, query_first, query_pairs, require_token};
use crate::state::DomainState;

#[path = "../daily_refresh.rs"]
mod daily_refresh;
#[path = "../game_ingest.rs"]
mod game_ingest;
const IMPORT_DRY_RUN_LIMIT: i64 = 5;

/// `POST /api/cardtrader-connect` — validate + store a seller API token and
/// register the per-seller webhook URL. `DELETE` is the same as disconnect.
pub async fn connect(
    State(state): State<DomainState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let payload = body_json(&body).await?;
    let token = client::clean_token(
        payload
            .get("token")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    if token.len() < 16 {
        return Err(ApiError::bad_request("Enter a valid CardTrader API token.")
            .with_code("cardtrader_token_invalid"));
    }
    let info = state.cardtrader.validate_token(&token).await?;
    let email = identity.email.clone().unwrap_or_default();
    integration::store_connected_integration(
        state.firestore.as_ref(),
        &identity.uid,
        &email,
        &token,
        &info,
    )
    .await?;

    // Webhook registration is best-effort telemetry: a CardTrader outage must
    // not fail an otherwise valid connect.
    let webhook_url = state.webhook_url_for_uid(&identity.uid);
    let registration = state
        .cardtrader
        .update_app_webhook_url(&token, &webhook_url)
        .await;
    let (ok, error) = match registration {
        Ok(_) => (true, String::new()),
        Err(err) => (false, err.message.clone()),
    };
    integration::record_webhook_registration(
        state.firestore.as_ref(),
        &identity.uid,
        &webhook_url,
        ok,
        &error,
    )
    .await;

    let doc = integration::read_integration_doc(state.firestore.as_ref(), &identity.uid).await?;
    let status = integration::safe_status_from_doc(&doc);
    Ok(json_response(
        200,
        json!({ "ok": true, "integration": status }),
    ))
}

/// `POST /api/cardtrader-disconnect` (and the DELETE half of connect).
/// Unlinking removes the CardTrader-imported stock from Pokoin for good:
/// imported listings and 1-Day Ready assets are deleted (sold rows stay as
/// sales history); reconnect re-imports from the CardTrader export.
pub async fn disconnect(
    State(state): State<DomainState>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    integration::disconnect_integration(state.firestore.as_ref(), &identity.uid).await?;
    let (removed_listings, removed_assets) = match sync::delete_imported_cardtrader_stock(
        &state.db,
        &identity.uid,
    )
    .await
    {
        Ok(counts) => counts,
        Err(error) => {
            tracing::warn!(uid = %identity.uid, "cardtrader disconnect stock cleanup failed: {}", error.message);
            (0, 0)
        }
    };
    Ok(json_response(
        200,
        json!({
            "ok": true,
            "connected": false,
            "removedListings": removed_listings,
            "removedAssets": removed_assets,
        }),
    ))
}

/// `GET /api/cardtrader-status`.
pub async fn status(State(state): State<DomainState>, headers: HeaderMap) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let doc = integration::read_integration_doc(state.firestore.as_ref(), &identity.uid).await?;
    Ok(json_response(200, integration::safe_status_from_doc(&doc)))
}

/// `POST /api/cardtrader-import-dry-run` — read the seller export and return a
/// redacted summary. Never writes inventory.
pub async fn import_dry_run(
    State(state): State<DomainState>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let token = state.require_cardtrader_token(&identity.uid).await?;
    let export = state.cardtrader.fetch_products_export(&token).await?;
    let mut summary = client::import_dry_run_summary(&export);
    summary["dryRun"] = json!(true);
    summary["sampleLimit"] = json!(IMPORT_DRY_RUN_LIMIT);
    Ok(json_response(200, summary))
}

/// `GET /api/cardtrader-sync` — connection, inventory link and last known
/// sync state for the seller (the Node `cardtrader-sync.js` GET shape).
pub async fn sync_status(
    State(state): State<DomainState>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let doc = integration::read_integration_doc(state.firestore.as_ref(), &identity.uid).await?;
    let status = integration::safe_status_from_doc(&doc);
    let progress = state.sync_jobs.progress(&state.db, &identity.uid).await?;
    Ok(json_response(200, sync_status_payload(status, &progress)))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> ApiResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| ApiError::new(500, "Power Tools CSV processing failed."))
}

fn sync_status_payload(status: Value, progress: &Value) -> Value {
    let running = progress["running"] == true;
    let phase = progress["phase"].clone();
    let processed = progress["processed"].clone();
    let total = progress["total"].clone();
    let mut sync = match progress.get("row").filter(|row| row.is_object()) {
        Some(row) => json!({
            "lastSyncAt": row["last_sync_at"],
            "lastSyncOk": row["last_sync_ok"],
            "lastSyncIncomplete": row["last_sync_incomplete"],
            "lastSyncError": row["last_sync_error"],
            "lastCompleteExportAt": row["last_complete_export_at"],
            "lastExportProductCount": row["last_export_product_count"],
            "summary": if row["last_sync_summary"].is_object() { row["last_sync_summary"].clone() } else { json!({}) },
            "running": running,
            "phase": phase,
            "processed": processed,
            "total": total,
        }),
        None => json!({
            "running": running,
            "phase": phase,
            "processed": processed,
            "total": total,
            "summary": progress["summary"],
        }),
    };
    // A job that failed on this instance, or a stored run nobody finished, is
    // a failed sync even when its end could not be written.
    let failure = progress["lastError"]
        .as_str()
        .map(str::to_string)
        .or_else(|| {
            (progress["stale"] == true)
                .then(|| "The last CardTrader sync stopped before it finished.".to_string())
        });
    if let Some(message) = failure.filter(|_| !running) {
        sync["lastSyncOk"] = json!(false);
        sync["lastSyncError"] = json!(message);
        sync["phase"] = json!("failed");
        if sync["summary"].is_object() {
            sync["summary"]["running"] = json!(false);
            sync["summary"]["phase"] = json!("failed");
        }
    }
    json!({
        "ok": true,
        "status": status,
        "running": running,
        "phase": progress["phase"],
        "processed": progress["processed"],
        "total": progress["total"],
        "sync": sync,
    })
}

/// `POST /api/cardtrader-sync` — enqueue the background reconcile. The body
/// may also carry:
///
/// - `direction` (`ct_to_pokoin` | `pokoin_to_ct` | `both`): store which way
///   the inventory link copies new stock, then reconcile with it;
/// - `previewGames: true`: the games in the CardTrader export (no write);
/// - `powerToolsCsv` (`{ game: csv }`, with `stackSize`, `numberedInStack`,
///   `locationParse`): Power Tools locations for the matched listings, or with
///   `previewPowerTools: true` only what that import would do.
pub async fn sync_start(
    State(state): State<DomainState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let payload = body_json(&body).await?;
    let mut doc =
        integration::read_integration_doc(state.firestore.as_ref(), &identity.uid).await?;
    if integration::safe_status_from_doc(&doc)["connected"] != true {
        return Err(
            ApiError::bad_request("Connect CardTrader before syncing inventory.")
                .with_code("cardtrader_not_connected"),
        );
    }

    // A trailing number that could be the box name is never written on a guess,
    // and an import that ends in this 409 changes nothing at all: it is decided
    // here, ahead of the sync-direction write below, so a refused request
    // leaves the integration document, the job queue and every listing row as
    // it found them. A preview answers the same question without writing, so
    // the preview shapes keep detection's guess instead of being refused.
    let preview_shape = payload["previewPowerTools"] == true
        || payload["previewGames"] == true
        || payload["previewGamesOnly"] == true;
    let carries_csv = payload
        .get("powerToolsCsv")
        .or_else(|| payload.get("powerToolsByGame"))
        .is_some();
    if !preview_shape && carries_csv {
        let refusal = blocking({
            let payload = payload.clone();
            move || link::location_style_preflight(&payload)
        })
        .await?
        .map_err(|error| *error)?;
        if let Some(refusal) = refusal {
            return Ok(json_response(409, refusal));
        }
    }

    if let Some(raw) = payload.get("direction").filter(|value| !value.is_null()) {
        let direction =
            link::Direction::parse(raw.as_str().unwrap_or_default()).ok_or_else(|| {
                ApiError::bad_request(
                    "Choose CardTrader → Pokoin, Pokoin → CardTrader or both ways.",
                )
                .with_code("cardtrader_direction_invalid")
            })?;
        if direction.pushes() && integration::is_one_day_ready_integration(&doc) {
            return Err(ApiError::conflict(
                "CardTrader 1-Day Ready accounts are stocked by CardTrader: their cards can only come to Pokoin.",
            )
            .with_code("cardtrader_one_day_ready"));
        }
        link::store_direction(state.firestore.as_ref(), &identity.uid, direction).await?;
        doc = integration::read_integration_doc(state.firestore.as_ref(), &identity.uid).await?;
    }
    let status = integration::safe_status_from_doc(&doc);

    if payload["previewGames"] == true || payload["previewGamesOnly"] == true {
        let token = state.require_cardtrader_token(&identity.uid).await?;
        let export = state.cardtrader.fetch_products_export(&token).await?;
        return Ok(json_response(
            200,
            json!({
                "ok": true,
                "connected": true,
                "previewGamesOnly": true,
                "games": powertools::games_from_cardtrader_products(&export.products),
                "summary": {},
                "status": status,
            }),
        ));
    }

    // CSV parsing (up to the 10 MB body) is synchronous CPU work: keep it off
    // the API's few async workers.
    let preview_power_tools = payload["previewPowerTools"] == true;
    let (payload, game_detection) =
        crate::powertools_games::resolve_body(&state.db, payload).await?;
    // Unknown IDs must be reviewed instead of silently dropping locations on import.
    let recognized_only = payload["powerToolsRecognizedOnly"] == true;
    if !preview_power_tools
        && game_detection["unresolvedCount"].as_u64().unwrap_or(0) > 0
        && !recognized_only
    {
        return Err(ApiError::bad_request(
            "Some rows have no unique catalog game. Review them in the preview, upload per-game CSVs for the rest, or import recognized rows only.",
        )
        .with_code("powertools_game_unresolved"));
    }
    let import = blocking(move || link::parse_power_tools_body(&payload)).await??;
    if preview_power_tools {
        let Some(import) = import else {
            return Ok(json_response(
                400,
                json!({
                    "ok": false,
                    "error": "Upload at least one Power Tools CSV.",
                    "samples": [], "overflows": [], "occupancy": [],
                    "suggestedStackSize": 1, "locationDetection": Value::Null,
                    "gameDetection": game_detection,
                }),
            ));
        };
        // Without the export the preview still shows how locations read.
        let products = match state.require_cardtrader_token(&identity.uid).await {
            Ok(token) => state
                .cardtrader
                .fetch_products_export(&token)
                .await
                .map(|export| export.products)
                .unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        let mut preview = blocking(move || link::power_tools_preview(&import, &products)).await?;
        preview["gameDetection"] = game_detection;
        preview["connected"] = json!(true);
        preview["status"] = status;
        return Ok(json_response(200, preview));
    }

    // A trailing number that could be the box name is never written on a guess.
    if let Some(import) = import.as_ref() {
        if let Some(refusal) = link::location_style_refusal(import) {
            return Ok(json_response(409, refusal));
        }
    }
    let overflows = import
        .as_ref()
        .map(|import| import.overflows.clone())
        .unwrap_or_default();
    let power_tools = import.is_some();
    let (started, already_running) = state
        .enqueue_cardtrader_sync_with(&identity.uid, import.map(|import| import.by_game))
        .await?;
    Ok(json_response(
        200,
        json!({
            "ok": true,
            "connected": true,
            "async": true,
            "started": started,
            "alreadyRunning": already_running,
            "running": true,
            "incomplete": true,
            "destructiveSkipped": false,
            "powerTools": power_tools,
            "overflows": overflows,
            "error": Value::Null,
            "summary": { "running": true, "phase": "starting", "processed": 0, "total": 0, "overflows": overflows },
            "status": status,
        }),
    ))
}

/// `GET /api/cardtrader-assets` — 1-Day Ready inventory as dashboard assets.
pub async fn assets(State(state): State<DomainState>, headers: HeaderMap) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let rows = sync::read_one_day_ready_assets(&state.db, &identity.uid, 500).await?;
    Ok(json_response(
        200,
        json!({
            "ok": true,
            "assets": rows,
        }),
    ))
}

/// `GET /api/cardtrader-zero` — weekly merged Zero picking list.
/// `powertools=0` answers without Power Tools (the page asks for the overlay
/// next); `refresh=1` skips the per-seller cache. `Server-Timing` names each step.
pub async fn zero(
    State(state): State<DomainState>,
    uri: Uri,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let (list, timings) = zero::zero_list(
        &state.cardtrader,
        state.firestore.as_ref(),
        &state.db,
        &state.powertools,
        &identity.uid,
        zero_options(&uri),
    )
    .await?;
    let mut response = json_response(200, list);
    if let Ok(value) = axum::http::HeaderValue::from_str(&timings.header()) {
        response.headers_mut().insert("server-timing", value);
    }
    Ok(response)
}

fn zero_options(uri: &Uri) -> zero::ZeroOptions {
    let flag = |key: &str| query_first(uri, key).map(|v| v.trim().to_string());
    zero::ZeroOptions {
        power_tools: !matches!(flag("powertools").as_deref(), Some("0" | "false")),
        refresh: matches!(flag("refresh").as_deref(), Some("1" | "true")),
    }
}

/// `POST /api/cardtrader-zero-sort` — save the seller's picking sort
/// (`{fields}` / `{reset: true}`) and `smartLocations`. No CardTrader or
/// Power Tools call.
pub async fn zero_sort(
    State(state): State<DomainState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let payload = body_json(&body).await?;
    let (current, _) = zero::read_settings(state.firestore.as_ref(), &identity.uid).await;
    let next = zero::parse_sort_request(&payload, &current)?;
    let out = zero::save_settings(state.firestore.as_ref(), &identity.uid, &next).await?;
    Ok(json_response(200, out))
}

/// `POST /api/cardtrader-zero-pt-sort` — write the Pokoin picking order to
/// the seller's Power Tools picking list (`updateSorting`). User-triggered
/// only, throttled, never retried; `dryRun` reads without writing.
pub async fn zero_pt_sort(
    State(state): State<DomainState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let payload = body_json(&body).await?;
    let request = zero::parse_pt_sort_request(&payload)?;
    let out = zero::apply_pt_sort(
        state.firestore.as_ref(),
        &state.powertools,
        &identity.uid,
        &request,
    )
    .await?;
    Ok(json_response(200, out))
}

/// `POST /api/cardtrader-clean-listings` — deactivate CardTrader-linked stock.
pub async fn clean_listings(
    State(state): State<DomainState>,
    headers: HeaderMap,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let deactivated =
        sync::hide_imported_cardtrader_listings(&state.db, &identity.uid, false).await?;
    Ok(json_response(
        200,
        json!({ "ok": true, "deactivated": deactivated }),
    ))
}

/// `POST /api/cardtrader-webhook/:uid` — HMAC-verified order webhook.
pub async fn webhook(
    State(state): State<DomainState>,
    Path(uid): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let signature = header_value(&headers, "signature");
    let payload: Option<Value> = serde_json::from_slice(&body).ok();
    let out = webhook::handle_webhook(
        state.firestore.as_ref(),
        &state.db,
        &uid,
        &body,
        &signature,
        payload.as_ref(),
    )
    .await?;
    if webhook::wants_fallback_sync(&out) {
        // Best-effort, like Node: the 5-minute timer is the backstop.
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(error) = state.enqueue_cardtrader_sync(&uid).await {
                tracing::warn!(
                    uid,
                    "cardtrader-webhook fallback sync enqueue failed: {}",
                    error.message
                );
            }
        });
    }
    Ok(json_response(200, out))
}

/// `GET /api/cardtrader-blueprint-listings` — historical daily snapshots.
pub async fn blueprint_listings(State(state): State<DomainState>, uri: Uri) -> ApiResult<Response> {
    let request = cardtrader_listings::parse_request(&query_pairs(&uri))?;
    match cardtrader_listings::read_blueprint_listings(&state.db, &request).await {
        Ok(payload) => {
            let mut response = json_response(200, payload);
            response.headers_mut().insert(
                "Cache-Control",
                "public, max-age=15, s-maxage=120".parse().unwrap(),
            );
            Ok(response)
        }
        Err(error) if error.is_table_missing() => Ok(json_response(
            503,
            json!({
                "error": "CardTrader global market listing Oracle table is not installed yet.",
                "setupRequired": true,
                "migration": "oracle-postgres/schema/012_cardtrader_market_listings.sql",
                "code": error.code,
            }),
        )),
        Err(error) => Err(error),
    }
}

/// Upstream budget for the unauthenticated live route, per caller IP (/64 for
/// IPv6) and per origin. Only cache misses count: hits never reach CardTrader.
const LIVE_PER_IP_LIMIT: i64 = 30;
const LIVE_GLOBAL_LIMIT: i64 = 300;
const LIVE_WINDOW_SECONDS: i64 = 60;

fn live_rate_limited(retry_after_sec: u64) -> ApiError {
    let mut error = ApiError::new(429, "Too many live CardTrader lookups. Try again shortly.")
        .with_code("rate_limited");
    error.retry_after_sec = Some(retry_after_sec);
    error
}

/// The public route's gate before an upstream CardTrader call: per-IP budget,
/// then the catalog check (unknown ids never reach CardTrader), then the
/// origin-wide budget that protects the shared CardTrader token.
async fn guard_live_upstream(
    state: &DomainState,
    client: &str,
    game: &str,
    blueprint_id: &str,
) -> ApiResult<()> {
    use crate::routes::util::limit_best_effort;
    let per_ip = limit_best_effort(
        state,
        "ct-live-ip",
        client,
        LIVE_PER_IP_LIMIT,
        LIVE_WINDOW_SECONDS,
    )
    .await;
    if !per_ip.allowed {
        return Err(live_rate_limited(per_ip.retry_after_sec));
    }
    if !cardtrader_live::blueprint_exists(&state.db, game, blueprint_id).await? {
        return Err(
            ApiError::not_found("Unknown CardTrader blueprint.").with_code("unknown_blueprint")
        );
    }
    let global = limit_best_effort(
        state,
        "ct-live-global",
        "origin",
        LIVE_GLOBAL_LIMIT,
        LIVE_WINDOW_SECONDS,
    )
    .await;
    if !global.allowed {
        return Err(live_rate_limited(global.retry_after_sec));
    }
    Ok(())
}

/// `GET /api/cardtrader-live-listings` — live on-demand CardTrader listings.
pub async fn live_listings(
    State(state): State<DomainState>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Response> {
    let request = cardtrader_live::parse_request(&query_pairs(&uri))?;
    let game = crate::db::normalize_game(
        &query_first(&uri, "game").unwrap_or_else(|| "pokemon".to_string()),
    );
    let client = crate::routes::util::client_rate_identity(&headers);
    let payload = cardtrader_live::read_live_listings_guarded(
        &state.db,
        &state.cardtrader,
        state.redis.as_ref(),
        &request,
        &game,
        |blueprint_id| {
            let (state, client, game) = (&state, &client, &game);
            async move { guard_live_upstream(state, client, game, &blueprint_id).await }
        },
    )
    .await?;
    let mut response = json_response(200, payload);
    let headers = response.headers_mut();
    headers.insert("Access-Control-Allow-Origin", "*".parse().unwrap());
    headers.insert(
        "Cache-Control",
        "public, max-age=30, s-maxage=60".parse().unwrap(),
    );
    Ok(response)
}

/// `GET|POST /api/cardtrader-daily-listings-refresh` — secret-gated admin trigger.
pub async fn daily_refresh(
    State(state): State<DomainState>,
    headers: HeaderMap,
    uri: Uri,
    body: Bytes,
) -> Response {
    let result = async {
        daily_refresh::authorize(&headers)?;
        let payload = body_json(&body).await?;
        let options = daily_refresh::request_options(&uri, &payload);
        let result = daily_refresh::run(&state, &options).await?;
        Ok::<_, ApiError>(daily_refresh::response_metadata(&options, result))
    }
    .await;
    match result {
        Ok(payload) => json_response(200, payload),
        Err(error) => {
            if matches!(error.code.as_deref(), Some("42P01" | "42883")) {
                return json_response(
                    503,
                    json!({
                        "error": "CardTrader global market listing Oracle tables/functions are not installed yet.",
                        "setupRequired": true,
                        "migration": "oracle-postgres/schema/012_cardtrader_market_listings.sql",
                        "code": error.code,
                    }),
                );
            }
            let mut payload = json!({"error": error.message});
            if let Some(code) = error.code {
                payload["code"] = json!(code);
            }
            json_response(error.status, payload)
        }
    }
}

/// `GET|POST /api/cardtrader-game-ingest` — satellite-game ingest control.
pub async fn game_ingest(
    State(state): State<DomainState>,
    headers: HeaderMap,
    uri: Uri,
    method: Method,
    body: Bytes,
) -> Response {
    // The service guard precedes method dispatch, auth and JSON body access.
    let result = async {
        game_ingest::service_guard()?;
        let payload = body_json(&body).await?;
        game_ingest::handle(&state, &headers, &uri, &method, &payload).await
    }
    .await;
    match result {
        Ok((status, payload, allow)) => {
            let mut response = if status == 204 {
                crate::error::no_store(axum::http::StatusCode::NO_CONTENT.into_response())
            } else {
                json_response(status, payload)
            };
            if let Some(allow) = allow {
                response
                    .headers_mut()
                    .insert("allow", axum::http::HeaderValue::from_static(allow));
            }
            response
        }
        Err(error) => json_response(
            error.status,
            json!({"error": error.message, "code": error.code.unwrap_or_default()}),
        ),
    }
}

/// Accept either `Authorization: Bearer <secret>` or `x-cron-secret`.
fn secret_from(headers: &HeaderMap) -> String {
    let header = header_value(headers, "authorization");
    let bearer = header
        .strip_prefix("Bearer ")
        .or_else(|| header.strip_prefix("bearer "))
        .unwrap_or("")
        .trim()
        .to_string();
    if !bearer.is_empty() {
        return clean_text(Some(&bearer), 200);
    }
    clean_text(Some(&header_value(headers, "x-cron-secret")), 200)
}

/// CardTrader writes per `POST /api/cardtrader-sync-decisions` request; the
/// remainder of a big batch waits for the next reconcile, which carries the
/// persisted choice out.
const REMOVE_BATCH_CAP: usize = 50;
/// Pacing between CardTrader writes so a batch never trips the rate limit.
const REMOVE_PACE_MS: u64 = 200;
/// Rows the GET endpoint lists at most.
const DECISIONS_LIST_LIMIT: i64 = 500;

/// `GET /api/cardtrader-sync-decisions` — the recorded ask-and-remember
/// mismatches of the signed-in seller: `?status=pending` (the default) for the
/// undecided rows, `?status=all` for every recorded row.
pub async fn sync_decisions_get(
    State(state): State<DomainState>,
    headers: HeaderMap,
    uri: Uri,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let status = query_first(&uri, "status").unwrap_or_else(|| "pending".into());
    if status != "pending" && status != "all" {
        return Err(ApiError::bad_request("status must be pending or all.")
            .with_code("cardtrader_decisions_status_invalid"));
    }
    let filter = (status == "pending").then_some("pending");
    let items =
        decisions::list_decisions(&state.db, &identity.uid, filter, DECISIONS_LIST_LIMIT).await?;
    let pending_count = if status == "pending" {
        items.len() as i64
    } else {
        decisions::list_decisions(
            &state.db,
            &identity.uid,
            Some("pending"),
            DECISIONS_LIST_LIMIT,
        )
        .await?
        .len() as i64
    };
    Ok(json_response(
        200,
        json!({ "ok": true, "pendingCount": pending_count, "items": items }),
    ))
}

/// One requested decision value: anything but the three real choices is a 400.
fn parse_selection_decision(raw: &str) -> ApiResult<SyncDecision> {
    match SyncDecision::parse(raw) {
        Some(decision) if decision != SyncDecision::Pending => Ok(decision),
        _ => Err(
            ApiError::bad_request("Choose keep_ct_only, import_to_pokoin or remove_from_ct.")
                .with_code("cardtrader_decision_invalid"),
        ),
    }
}

/// The seller display name for imported listings, read off the integration doc
/// exactly like the sync job reads it.
async fn import_seller_name(state: &DomainState, uid: &str) -> String {
    let data = integration::read_integration_doc(state.firestore.as_ref(), uid)
        .await
        .ok()
        .map(|doc| doc.data)
        .unwrap_or(Value::Null);
    for path in [
        "/metadata/user/username",
        "/metadata/seller/name",
        "/userEmail",
    ] {
        let name = data
            .pointer(path)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if !name.is_empty() {
            return clean_text(Some(name), 160);
        }
    }
    "Pokoin seller".to_string()
}

/// The seller's ship-from country for imported listings: two uppercase
/// letters, never `EU` — the reconcile reads it the same way.
async fn import_seller_country(state: &DomainState, uid: &str) -> String {
    match state.firestore.get_doc("users", uid).await {
        Ok(user) if user.exists => {
            let raw = clean_text_value(user.data.get("shipFromCountry").unwrap_or(&Value::Null), 2)
                .to_uppercase();
            if raw.len() == 2 && raw.chars().all(|c| c.is_ascii_uppercase()) && raw != "EU" {
                raw
            } else {
                String::new()
            }
        }
        _ => String::new(),
    }
}

/// `POST /api/cardtrader-sync-decisions` — carry out the seller's choices.
/// Body: `{"decisions": [{"ctProductId": "…", "decision": "keep_ct_only |
/// import_to_pokoin | remove_from_ct"}]}` and/or `{"applyToAllPending":
/// "<decision>", "mismatchKind": "ct_only | off_sale_on_pokoin"}`. Every
/// choice is persisted first and then executed; what fails, or exceeds the
/// batch cap, lands in `failed` and the next reconcile retries it.
pub async fn sync_decisions_post(
    State(state): State<DomainState>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Response> {
    let identity = require_token(&state, &headers).await?;
    let uid = identity.uid.clone();
    let payload = body_json(&body).await?;

    // The selection: explicit decisions and/or every pending row.
    let mut selection: Vec<(String, SyncDecision)> = Vec::new();
    if let Some(list) = payload.get("decisions").and_then(Value::as_array) {
        for entry in list {
            let ct_product_id = clean_text(entry.get("ctProductId").and_then(Value::as_str), 80);
            let decision = parse_selection_decision(
                entry
                    .get("decision")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            )?;
            if ct_product_id.is_empty() {
                return Err(ApiError::bad_request("Each decision needs a ctProductId.")
                    .with_code("cardtrader_decision_invalid"));
            }
            selection.push((ct_product_id, decision));
        }
    }
    if let Some(raw) = payload.get("applyToAllPending").and_then(Value::as_str) {
        let decision = parse_selection_decision(raw)?;
        let kind = payload
            .get("mismatchKind")
            .and_then(Value::as_str)
            .and_then(MismatchKind::parse);
        let pending =
            decisions::list_decisions(&state.db, &uid, Some("pending"), DECISIONS_LIST_LIMIT)
                .await?;
        for record in pending {
            if kind.is_none_or(|want| want == record.mismatch_kind) {
                selection.push((record.ct_product_id, decision));
            }
        }
    }
    // Dedupe by product id; the first choice wins.
    let mut chosen: HashSet<String> = HashSet::new();
    selection.retain(|(ct_product_id, _)| chosen.insert(ct_product_id.clone()));
    if selection.is_empty() {
        return Err(ApiError::bad_request("Choose at least one card.")
            .with_code("cardtrader_decisions_empty"));
    }

    // Persist first: a choice that cannot be stored is never executed, so the
    // next reconcile cannot undo it by asking again.
    let store = sync::PgReconcileStore(&state.db);
    let mut records: HashMap<String, DecisionRecord> = HashMap::new();
    let mut persisted: HashSet<String> = HashSet::new();
    let mut applied: Vec<Value> = Vec::new();
    let mut failed: Vec<Value> = Vec::new();
    for (ct_product_id, decision) in &selection {
        match decisions::save_decision(&state.db, &uid, ct_product_id, *decision).await {
            Ok(Some(record)) => {
                records.insert(ct_product_id.clone(), record);
                persisted.insert(ct_product_id.clone());
            }
            Ok(None) => failed.push(json!({
                "ctProductId": ct_product_id,
                "decision": decision.as_str(),
                "error": "decisions table missing; run migration 167",
            })),
            Err(error) => failed.push(json!({
                "ctProductId": ct_product_id,
                "decision": decision.as_str(),
                "error": error.message,
            })),
        }
    }

    // Resolved once, only when a choice needs them.
    let mut ct_token: Option<String> = None;
    let mut export_products: Option<Vec<sync_core::NormalizedProduct>> = None;
    let mut seller_context: Option<(String, String)> = None;
    let mut remove_writes = 0usize;

    for (ct_product_id, decision) in &selection {
        if !persisted.contains(ct_product_id) {
            continue;
        }
        match decision {
            // Remembered: the row is settled, CardTrader keeps selling it.
            SyncDecision::KeepCtOnly => match decisions::mark_resolved(&state.db, &uid, ct_product_id).await {
                Ok(()) => applied.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str() })),
                Err(error) => failed.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "error": error.message })),
            },
            // Remembered: zero it and destroy it on CardTrader, mark the link
            // missing, settle the row. Gated like the reconcile's ghost pass
            // (an active sibling keeps its product), but this is a direct user
            // action, so the destructive env kill-switch does not apply.
            SyncDecision::RemoveFromCt => {
                if remove_writes >= REMOVE_BATCH_CAP {
                    failed.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "error": "deferred_to_next_sync" }));
                    continue;
                }
                let token = match ct_token.clone() {
                    Some(token) => token,
                    None => match state.require_cardtrader_token(&uid).await {
                        Ok(token) => {
                            ct_token = Some(token.clone());
                            token
                        }
                        Err(error) => {
                            failed.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "error": error.message }));
                            continue;
                        }
                    },
                };
                let has_sibling = store.has_active_sibling(&uid, ct_product_id).await.unwrap_or(true);
                if has_sibling {
                    failed.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "error": "active_sibling" }));
                    continue;
                }
                remove_writes += 1;
                let _ = state.cardtrader.update_product(&token, ct_product_id, json!({ "quantity": 0 })).await;
                let removed = match state.cardtrader.destroy_product(&token, ct_product_id).await {
                    Ok(_) => true,
                    // Already gone off CardTrader: settled.
                    Err(error) if error.code.as_deref() == Some("cardtrader_http_404") => true,
                    Err(error) => {
                        failed.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "error": error.message }));
                        false
                    }
                };
                tokio::time::sleep(Duration::from_millis(REMOVE_PACE_MS)).await;
                if !removed {
                    continue;
                }
                let blueprint_id = records.get(ct_product_id).map(|record| record.blueprint_id.clone()).unwrap_or_default();
                let listing_id = store
                    .find_existing_off_sale(&uid, ct_product_id)
                    .await
                    .ok()
                    .flatten()
                    .map(|(id, _, _)| id)
                    .unwrap_or_default();
                if !listing_id.is_empty() {
                    let _ = sync::upsert_product_link(&state.db, &uid, ct_product_id, &listing_id, &blueprint_id, 0, "user_removed", true).await;
                }
                match decisions::mark_resolved(&state.db, &uid, ct_product_id).await {
                    Ok(()) => applied.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str() })),
                    Err(error) => failed.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "error": error.message })),
                }
            }
            // Remembered: import into Pokoin with net prices and reactivation,
            // exactly like the reconcile's import path.
            SyncDecision::ImportToPokoin => {
                let products = match export_products.clone() {
                    Some(products) => products,
                    None => {
                        let token = match ct_token.clone() {
                            Some(token) => token,
                            None => match state.require_cardtrader_token(&uid).await {
                                Ok(token) => {
                                    ct_token = Some(token.clone());
                                    token
                                }
                                Err(error) => {
                                    failed.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "error": error.message }));
                                    continue;
                                }
                            },
                        };
                        match state.cardtrader.fetch_products_export(&token).await {
                            Ok(export) => {
                                let channel = match integration::read_pricing_doc(state.firestore.as_ref(), &uid).await {
                                    Ok(doc) => crate::ct_fees::resolve_seller_channel(&state.db, &doc.data).await,
                                    Err(_) => crate::ct_fees::seller_channel(&Value::Null),
                                };
                                let mut products = export.products;
                                sync::net_product_prices(&mut products, crate::ct_fees::rule(), channel);
                                export_products = Some(products.clone());
                                products
                            }
                            Err(error) => {
                                failed.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "error": error.message }));
                                continue;
                            }
                        }
                    }
                };
                let Some(product) = products.iter().find(|product| product.id == *ct_product_id) else {
                    failed.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "error": "not_in_export" }));
                    continue;
                };
                let card_id = sync_core::public_card_id_from_blueprint(&product.blueprint_id).unwrap_or_default();
                let game = sync_core::marketplace_game_for_product(product);
                let meta = {
                    let meta_map = sync::card_metadata_many(&state.db, std::slice::from_ref(&card_id), game).await;
                    meta_map.get(&card_id).cloned().unwrap_or(json!({}))
                };
                let (seller_name, seller_country) = match seller_context.clone() {
                    Some(context) => context,
                    None => {
                        let context = (import_seller_name(&state, &uid).await, import_seller_country(&state, &uid).await);
                        seller_context = Some(context.clone());
                        context
                    }
                };
                let location = sync_core::location_from_user_data_field(&product.user_data_field).unwrap_or_default();
                match sync::create_imported_listing(&state.db, &uid, &seller_name, &seller_country, product, &card_id, game, true, &meta, &location).await {
                    Ok(Some(row)) => {
                        let listing_id = clean_text_value(row.get("id").unwrap_or(&Value::Null), 80);
                        let _ = sync::upsert_product_link(&state.db, &uid, ct_product_id, &listing_id, &product.blueprint_id, product.quantity, "import", false).await;
                        match decisions::mark_resolved(&state.db, &uid, ct_product_id).await {
                            Ok(()) => applied.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "listingId": listing_id })),
                            Err(error) => failed.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "error": error.message })),
                        }
                    }
                    Ok(None) => failed.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "error": "import_failed" })),
                    Err(error) => failed.push(json!({ "ctProductId": ct_product_id, "decision": decision.as_str(), "error": error.message })),
                }
            }
            // Rejected at parse time; nothing to carry out.
            SyncDecision::Pending => {}
        }
    }

    let pending_count =
        decisions::list_decisions(&state.db, &uid, Some("pending"), DECISIONS_LIST_LIMIT)
            .await?
            .len() as i64;
    Ok(json_response(
        200,
        json!({ "ok": true, "applied": applied, "failed": failed, "pendingCount": pending_count }),
    ))
}
