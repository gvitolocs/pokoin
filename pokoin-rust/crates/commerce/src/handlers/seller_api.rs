//! Seller API: grant management for the signed-in seller, and the connector
//! an inventory tool calls with its grant.
//!
//! `GET|POST /api/seller-api-grants` — Firebase sign-in. List, create, revoke,
//! set a webhook URL, send a test webhook.
//!
//! `POST /api/cardrails/connector` and `POST /api/seller-api/v1` — `Bearer
//! pkn_…`. One body `{ action, … }`: `connect`, `locations`, `webhook`,
//! `listings`, `stock`, `list`, `update`, `unlist`, `sales`, `events`. The
//! Card Rails path only accepts a `cardrails:stock` grant; the generic path
//! accepts any grant.
use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::Response;
use serde_json::{json, Value};
use sqlx::Row;

use super::{parse_json_body, private_json, text_field};
use crate::domain::money::PKN_PER_EUR_CENT;
use crate::error::ApiError;
use crate::listing_live as live;
use crate::seller_api::{self as api, Grant};
use crate::state::{AuthedUser, DomainState};
use pokoin_external::facet_store::{self, Basis, FacetPrice};
use pokoin_external::price_check::{condition_key, Match, PriceItem};

const GRANT_COLUMNS: &str = "id, client, label, scope, token_prefix, webhook_url, created_at, last_used_at";

fn grant_json(row: &sqlx::postgres::PgRow) -> Result<Value, sqlx::Error> {
    let stamp = |column: &str| -> Value {
        row.try_get::<Option<chrono::DateTime<chrono::Utc>>, _>(column)
            .ok()
            .flatten()
            .map(|at| json!(at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)))
            .unwrap_or(Value::Null)
    };
    Ok(json!({
        "id": row.try_get::<uuid::Uuid, _>("id")?.to_string(),
        "client": row.try_get::<String, _>("client")?,
        "label": row.try_get::<String, _>("label")?,
        "scope": row.try_get::<String, _>("scope")?,
        "tokenPrefix": row.try_get::<String, _>("token_prefix")?,
        "webhookUrl": row.try_get::<String, _>("webhook_url")?,
        "createdAt": stamp("created_at"),
        "lastUsedAt": stamp("last_used_at"),
    }))
}

async fn list_grants(state: &DomainState, uid: &str) -> Result<Vec<Value>, ApiError> {
    let rows = sqlx::query(&format!(
        "select {GRANT_COLUMNS} from public.seller_api_grants where seller_uid = $1 and revoked_at is null order by created_at"
    ))
    .bind(uid)
    .fetch_all(state.write_db())
    .await
    .map_err(api::store_error)?;
    rows.iter().map(|row| grant_json(row).map_err(api::store_error)).collect()
}

/// `GET /api/seller-api-grants`
pub async fn seller_api_grants_get(State(state): State<DomainState>, AuthedUser(claims): AuthedUser) -> Result<Response, ApiError> {
    Ok(private_json(json!({ "grants": list_grants(&state, &claims.uid).await? })))
}

fn grant_id(body: &Value) -> Result<uuid::Uuid, ApiError> {
    uuid::Uuid::parse_str(&text_field(body, &["id", "grantId"], 80))
        .map_err(|_| ApiError::bad_request("Missing grant id."))
}

async fn create_grant(state: &DomainState, uid: &str, body: &Value) -> Result<Value, ApiError> {
    let client = api::clean_client(&text_field(body, &["client"], 80));
    if client.is_empty() {
        return Err(ApiError::bad_request("Name the app this token is for."));
    }
    let label = text_field(body, &["label"], 80);
    // The limit and the insert are one statement: two tabs cannot both pass it.
    Ok(api::issue_grant(state, uid, &client, &label).await?.public_json())
}

async fn revoke_grant(state: &DomainState, uid: &str, body: &Value) -> Result<Value, ApiError> {
    let id = grant_id(body)?;
    let mut tx = state.write_db().begin().await.map_err(api::store_error)?;
    let revoked = sqlx::query(
        "update public.seller_api_grants set revoked_at = now(), webhook_url = '' \
         where id = $1 and seller_uid = $2 and revoked_at is null",
    )
    .bind(id)
    .bind(uid)
    .execute(&mut *tx)
    .await
    .map_err(api::store_error)?
    .rows_affected();
    if revoked == 0 {
        return Err(ApiError::not_found("Token not found."));
    }
    sqlx::query("delete from public.seller_webhook_deliveries where grant_id = $1 and delivered_at is null")
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(api::store_error)?;
    tx.commit().await.map_err(api::store_error)?;
    Ok(json!({ "ok": true, "revoked": id.to_string() }))
}

async fn set_webhook(state: &DomainState, grant: uuid::Uuid, uid: &str, raw: &str) -> Result<String, ApiError> {
    let url = api::clean_webhook_url(raw)?;
    let updated = sqlx::query(
        "update public.seller_api_grants set webhook_url = $3 where id = $1 and seller_uid = $2 and revoked_at is null",
    )
    .bind(grant)
    .bind(uid)
    .bind(&url)
    .execute(state.write_db())
    .await
    .map_err(api::store_error)?
    .rows_affected();
    if updated == 0 {
        return Err(ApiError::not_found("Token not found."));
    }
    Ok(url)
}

/// Queue a `webhook.test` event for one grant only.
async fn test_webhook(state: &DomainState, uid: &str, body: &Value) -> Result<Value, ApiError> {
    let id = grant_id(body)?;
    let event_id = format!("webhook.test:{}", uuid::Uuid::new_v4());
    let envelope = api::envelope(&event_id, "webhook.test", "Grant", &id.to_string(), json!({"grant_id": id.to_string()}), state.now_ms());
    let queued = sqlx::query(
        "with ev as (insert into public.seller_api_events (seller_uid, event_id, cause, body) \
         select $1, $2, 'webhook.test', $3 where exists (select 1 from public.seller_api_grants \
         where id = $4 and seller_uid = $1 and revoked_at is null and webhook_url <> '') returning id) \
         insert into public.seller_webhook_deliveries (grant_id, event_pk) select $4, id from ev",
    )
    .bind(uid)
    .bind(&event_id)
    .bind(envelope)
    .bind(id)
    .execute(state.write_db())
    .await
    .map_err(api::store_error)?
    .rows_affected();
    if queued == 0 {
        return Err(ApiError::conflict("Set a webhook URL on this token first.").with_code("webhook_url_missing"));
    }
    Ok(json!({ "ok": true, "eventId": event_id }))
}

/// `POST /api/seller-api-grants` — `{ action: create | revoke | webhook | test }`
pub async fn seller_api_grants_post(
    State(state): State<DomainState>,
    AuthedUser(claims): AuthedUser,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let body = parse_json_body(&bytes)?;
    let out = match text_field(&body, &["action"], 20).as_str() {
        "create" => create_grant(&state, &claims.uid, &body).await?,
        "revoke" => revoke_grant(&state, &claims.uid, &body).await?,
        "webhook" => {
            let url = set_webhook(&state, grant_id(&body)?, &claims.uid, &text_field(&body, &["url", "webhookUrl"], 600)).await?;
            json!({ "ok": true, "webhookUrl": url })
        }
        "test" => test_webhook(&state, &claims.uid, &body).await?,
        _ => return Err(ApiError::bad_request("Unknown action.")),
    };
    Ok(private_json(out))
}

// ---------------------------------------------------------------------------
// Connector (grant bearer)
// ---------------------------------------------------------------------------

/// Storage locations on the seller's live stock, as the tool's shelf labels.
async fn locations(state: &DomainState, uid: &str) -> Result<Vec<Value>, ApiError> {
    let labels: Vec<String> = sqlx::query_scalar(
        "select distinct btrim(location) as label from public.marketplace_user_listings \
         where seller_uid = $1 and status in ('active', 'paused') and quantity_available > 0 \
         and btrim(coalesce(location, '')) <> '' order by 1 limit 2000",
    )
    .bind(uid)
    .fetch_all(state.read_db())
    .await?;
    Ok(labels
        .into_iter()
        .filter(|label| label.chars().count() <= 64)
        .map(|label| json!({ "label": label }))
        .collect())
}

/// The seller's public handle, their ship-from country, and the name their
/// listings carry.
async fn seller_profile(state: &DomainState, uid: &str) -> (String, String) {
    let mut name = String::new();
    let mut country = String::new();
    if let Ok(firestore) = state.firestore() {
        if let Ok(user) = crate::store::read_user(firestore, uid).await {
            name = live::first(&user, &["username", "displayName"], 120);
            country = live::first(&user, &["shipFromCountry", "ship_from_country"], 40).to_uppercase();
        }
    }
    if name.is_empty() || country.is_empty() {
        let row = sqlx::query(
            "select seller_name, seller_country from public.marketplace_user_listings \
             where seller_uid = $1 order by updated_at desc limit 1",
        )
        .bind(uid)
        .fetch_optional(state.read_db())
        .await
        .ok()
        .flatten();
        if let Some(row) = row {
            if name.is_empty() {
                name = row.try_get::<Option<String>, _>("seller_name").ok().flatten().unwrap_or_default();
            }
            if country.is_empty() {
                country = row.try_get::<Option<String>, _>("seller_country").ok().flatten().unwrap_or_default().to_uppercase();
            }
        }
    }
    (name, country)
}

async fn connect(state: &DomainState, grant: &Grant) -> Result<Value, ApiError> {
    let (name, _) = seller_profile(state, &grant.seller_uid).await;
    Ok(json!({
        "ok": true,
        "scope": grant.scope,
        "client": grant.client,
        "accountRef": grant.seller_uid,
        "accountName": if name.is_empty() { "Pokoin seller".to_string() } else { name },
        // Pokoin has no Cardmarket account link; a tool must not write there.
        "cardmarketLinked": false,
        "webhookUrl": grant.webhook_url,
        "sharedSecret": grant.shared_secret()?,
        "locations": locations(state, &grant.seller_uid).await?,
    }))
}

/// Read-only defaults for this grant's seller, using the same normalization
/// as Scan Connect. Never creates a batch or changes the seller's defaults.
async fn scan_settings(state: &DomainState, grant: &Grant) -> Result<Value, ApiError> {
    use pokoin_external::scan_connect as rules;
    let row = sqlx::query(
        "select id::text as id, defaults from public.scan_batches where seller_uid = $1 \
         and status <> 'discarded' order by (status = 'open') desc, updated_at desc, id desc limit 1"
    )
    .bind(&grant.seller_uid)
    .fetch_optional(state.write_db())
    .await?;
    let raw = row.as_ref().and_then(|r| r.try_get::<Value, _>("defaults").ok())
        .unwrap_or_else(rules::default_batch_defaults);
    let defaults = rules::normalize_defaults(&raw, &rules::default_batch_defaults());
    let batch_id = row.as_ref().and_then(|r| r.try_get::<String, _>("id").ok());
    Ok(json!({ "batchId": batch_id, "scanSettings": cardrails_settings(&defaults) }))
}

fn cardrails_settings(defaults: &Value) -> Value {
    let printing = match defaults["foilState"].as_str().unwrap_or("standard") {
        "standard" => "Standard", "holo" => "Holo", "reverse" => "Reverse Holo",
        other => other,
    };
    let condition = if defaults["condition"] == "Poor" { json!("PO") } else { defaults["condition"].clone() };
    json!({
        "game": defaults["game"], "language": defaults["language"], "condition": condition,
        "printing": printing, "firstEdition": defaults["firstEdition"], "signed": defaults["signed"],
        "altered": defaults["altered"], "storageLabel": defaults["location"],
        "stackSize": defaults["stackSize"], "stack": defaults["stack"],
        "startPosition": defaults["startPosition"], "quantity": defaults["quantity"],
        "mergeRepeats": defaults["mergeRepeats"], "paused": false,
        "locationConfigured": defaults["location"].as_str().is_some_and(|s| !s.is_empty()),
        // The batch's pricing (a group, or a strategy alone), `null` when none.
        "pricingGroupId": non_empty(&defaults["pricingGroupId"]),
        "pricingStrategyId": non_empty(&defaults["pricingStrategyId"]),
    })
}

fn non_empty(value: &Value) -> Value {
    match value.as_str().map(str::trim) {
        Some(text) if !text.is_empty() => json!(text),
        _ => Value::Null,
    }
}

/// Exact-variant key into `cardtrader_sold_daily`: blueprint, condition,
/// language, reverse, first edition. Never graded (a raw card is never a
/// comp for a graded slab) and never mixed across any of these.
type SoldVariantKey = (i64, String, String, bool, bool);

/// Pokoin's own card id is twice the CardTrader blueprint id (the low bit
/// marks the Card Rails/market variant split) — the same mapping the Poko
/// market tools use (`poko-market.js`'s `card_id / 2`).
fn blueprint_id_of(card_id: &Value) -> Option<i64> {
    let id = match card_id {
        Value::String(s) => s.parse::<i64>().ok(),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }?;
    Some(id / 2)
}

const LAST_SOLD_WINDOW_DAYS: i32 = 30;

/// The minimum confirmed Pokoin sale price (EUR cents) for each exact
/// card version/printing a listing in `rows` is, over the last
/// [`LAST_SOLD_WINDOW_DAYS`] days: `cardtrader_sold_daily` is Pokoin's own
/// sanitized, per-day aggregate of confirmed sales (schema 042; see
/// `docs/CARDTRADER_SELLER_SYNC.md` and the Poko market tools). A listing
/// with no matching row in the window is left out of the map — never a
/// guessed figure.
async fn last_sold_minimums(state: &DomainState, rows: &[Value]) -> HashMap<SoldVariantKey, i64> {
    let blueprint_ids: Vec<i64> = {
        let mut ids: Vec<i64> = rows.iter().filter_map(|r| blueprint_id_of(&r["card_id"])).collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    };
    if blueprint_ids.is_empty() {
        return HashMap::new();
    }
    let sold: Result<Vec<(i64, String, String, bool, bool, f64)>, _> = sqlx::query_as(
        "select blueprint_id, condition, language, reverse, first_edition, min(min_pkn)::float8 \
           from cardtrader_sold_daily \
          where blueprint_id = any($1::bigint[]) and graded = false and sold_qty > 0 \
            and observed_day >= current_date - $2::int \
          group by blueprint_id, condition, language, reverse, first_edition",
    )
    .bind(&blueprint_ids)
    .bind(LAST_SOLD_WINDOW_DAYS)
    .fetch_all(state.read_db())
    .await;
    match sold {
        Ok(rows) => rows
            .into_iter()
            .filter(|(_, _, _, _, _, min_pkn)| min_pkn.is_finite() && *min_pkn >= 0.0)
            .map(|(blueprint_id, condition, language, reverse, first_edition, min_pkn)| {
                // What that CardTrader seller netted, after CardTrader's commission.
                let gross = min_pkn / PKN_PER_EUR_CENT as f64;
                let net = pokoin_external::ct_fees::rule()
                    .net_cents(gross, pokoin_external::ct_fees::Channel::Direct)
                    .unwrap_or(0.0);
                let cents = (net.round() as i64).max(if gross > 0.0 { 1 } else { 0 });
                ((blueprint_id, condition, language, reverse, first_edition), cents)
            })
            .collect(),
        Err(err) => {
            // Never fails the connector call over this: the field is just
            // omitted, same as a printing with no sold data yet.
            tracing::warn!(error = %err, "last-sold-minimum lookup failed for a cardrails listings page");
            HashMap::new()
        }
    }
}

/// This grant's `list` idempotency keys for the given listings: the tool's
/// own item ids, reported back verbatim as `externalKey` (Card Rails sends `cardrails:<item id>`).
async fn external_keys(state: &DomainState, grant: uuid::Uuid, listing_ids: &[uuid::Uuid]) -> HashMap<String, String> {
    if listing_ids.is_empty() {
        return HashMap::new();
    }
    let rows: Result<Vec<(uuid::Uuid, String)>, _> = sqlx::query_as(
        "select listing_id, idempotency_key from public.seller_api_listing_keys \
         where grant_id = $1 and listing_id = any($2)",
    )
    .bind(grant)
    .bind(listing_ids)
    // The writer, not the replica: the key is written moments before the
    // listing exists, and the tool reads `listings` right after `list`.
    .fetch_all(state.write_db())
    .await;
    match rows {
        Ok(rows) => rows.into_iter().map(|(id, key)| (id.to_string(), key)).collect(),
        Err(error) => {
            // Never fails the page over this: the field stays null.
            tracing::warn!(error = %error, "external-key lookup failed for a cardrails listings page");
            HashMap::new()
        }
    }
}

/// The CardTrader products these listings are linked to, by listing id
/// (`marketplace_cardtrader_product_links`: imported, pushed or matched).
async fn ct_product_links(
    state: &DomainState,
    seller_uid: &str,
    listing_ids: &[uuid::Uuid],
) -> HashMap<String, String> {
    if listing_ids.is_empty() {
        return HashMap::new();
    }
    let rows: Result<Vec<(uuid::Uuid, String)>, _> = sqlx::query_as(
        "select listing_id, ct_product_id from public.marketplace_cardtrader_product_links \
         where seller_uid = $1 and listing_id = any($2)",
    )
    .bind(seller_uid)
    .bind(listing_ids)
    .fetch_all(state.write_db())
    .await;
    match rows {
        Ok(rows) => rows
            .into_iter()
            .map(|(id, product)| (id.to_string(), product))
            .collect(),
        Err(error) => {
            // Never fails the page over this: the source id still names imports.
            tracing::warn!(error = %error, "CardTrader product lookup failed for a cardrails listings page");
            HashMap::new()
        }
    }
}

/// A CardTrader product id as digits, or `None`.
fn ct_product_digits(raw: &str) -> Option<String> {
    let id = raw.trim();
    if id.is_empty()
        || id.len() > 20
        || !id.bytes().all(|b| b.is_ascii_digit())
        || id.trim_start_matches('0').is_empty()
    {
        return None;
    }
    Some(id.to_string())
}

/// The CardTrader product a listing is: its import id (`ct:<product>`), else
/// its product link. A tool that holds the same CardTrader stock matches its
/// copies on this, so the same card is never listed twice.
fn listing_ct_product(row: &Value, links: &HashMap<String, String>) -> Option<String> {
    live::field(row, "source_listing_id", 80)
        .strip_prefix("ct:")
        .and_then(ct_product_digits)
        .or_else(|| {
            links
                .get(&live::field(row, "id", 80))
                .and_then(|id| ct_product_digits(id))
        })
}

/// The CardTrader product a tool's item says it is (`ctProductId`).
fn item_ct_product(item: &Value) -> Option<String> {
    ct_product_digits(&live::first(
        item,
        &["ctProductId", "cardtraderProductId"],
        24,
    ))
}

/// Each listing's pricing group, keyed by listing id, as the tool shows it
/// ("Priced by Pokoin · <group>", price field locked). One query for the
/// page; the seller's strategies are read once, and only when a listing is
/// grouped. A failed read never fails the page: the fields stay null.
async fn listing_pricing(state: &DomainState, uid: &str, ids: &[uuid::Uuid]) -> HashMap<String, Value> {
    let rows = match pokoin_external::pricing_store::listing_groups(state.write_db(), uid, ids).await {
        Ok(rows) => rows,
        Err(error) => {
            tracing::warn!(error = %error.message, "pricing-group lookup failed for a cardrails listings page");
            return HashMap::new();
        }
    };
    if rows.is_empty() {
        return HashMap::new();
    }
    let strategies = super::pricer::seller_strategies(uid).await.unwrap_or_else(|error| {
        tracing::warn!(error = %error.message, "strategy names unavailable for a cardrails listings page");
        Vec::new()
    });
    rows.into_iter().map(|(id, group)| (id, pricing_view(&group, &strategies))).collect()
}

/// A grouped listing's pricing fields. `pricingStrategyName` is null when
/// the group's strategy was deleted (or the names could not be read).
fn pricing_view(group: &Value, strategies: &[Value]) -> Value {
    let strategy = strategies.iter().find(|s| s["id"] == group["strategyId"]);
    json!({
        "pricingGroupId": group["id"],
        "pricingGroupName": group["name"],
        "pricingStrategyId": group["strategyId"],
        "pricingStrategyName": strategy.map(|s| s["name"].clone()).unwrap_or(Value::Null),
        "pricingAutoDaily": group["autoDaily"] == true,
    })
}

/// A listing in no group: the seller prices it.
fn no_pricing() -> Value {
    json!({
        "pricingGroupId": null, "pricingGroupName": null, "pricingStrategyId": null,
        "pricingStrategyName": null, "pricingAutoDaily": false,
    })
}

fn tool_listing(
    row: &Value,
    sold: &HashMap<SoldVariantKey, i64>,
    external: &HashMap<String, String>,
    pricing: &HashMap<String, Value>,
) -> Value {
    let price_pkn = live::number(&row["price_pkn"]);
    let last_sold_min_eur_cents = blueprint_id_of(&row["card_id"]).and_then(|blueprint_id| {
        let key = (
            blueprint_id,
            live::field(row, "condition", 20),
            live::field(row, "language", 8),
            row["reverse"] == true,
            row["first_edition"] == true,
        );
        sold.get(&key).copied()
    });
    let mut out = json!({
        "listingId": row["id"],
        "cardId": row["card_id"],
        "game": if live::field(row, "marketplace_game", 40).is_empty() { json!("pokemon") } else { row["marketplace_game"].clone() },
        "name": row["card_name"],
        "setName": row["set_name"],
        "collectorNumber": row["collector_number"],
        "condition": row["condition"],
        "language": row["language"],
        "quantity": row["quantity_available"],
        "status": row["status"],
        "pricePkn": live::json_number(if price_pkn.is_finite() { price_pkn } else { 0.0 }),
        "priceEurCents": live::json_number(if price_pkn.is_finite() { (price_pkn / PKN_PER_EUR_CENT as f64).round() } else { 0.0 }),
        "reverse": row["reverse"] == true,
        "firstEdition": row["first_edition"] == true,
        "signed": row["signed"] == true,
        "altered": row["altered"] == true,
        "foilState": row["foil_state"],
        "location": row["location"],
        "updatedAt": row["updated_at"],
        // The minimum confirmed Pokoin sale price for this exact card
        // version/printing over the last 30 days, in EUR cents; absent when
        // Pokoin never sold a copy of it in that window.
        "lastSoldMinEurCents": last_sold_min_eur_cents,
        // The tool item this listing was created from (`list`'s
        // idempotency key on this grant); null when Pokoin did not make it.
        "externalKey": external.get(&live::field(row, "id", 80)).map(|key| json!(key)).unwrap_or(Value::Null),
    });
    // Its pricing group: while it is in one, Pokoin prices it
    // (docs/pricer-cardrails-contract.md, "Pricing on the pull").
    let group = pricing.get(&live::field(row, "id", 80)).cloned().unwrap_or_else(no_pricing);
    if let (Some(out), Some(group)) = (out.as_object_mut(), group.as_object()) {
        out.extend(group.clone());
    }
    out
}

/// The seller's live and sold-out listings, keyset-paged by id.
async fn listings(state: &DomainState, grant: &Grant, body: &Value) -> Result<Value, ApiError> {
    let cursor = uuid::Uuid::parse_str(&text_field(body, &["cursor"], 80)).ok();
    let limit = listings_limit(&body["limit"]);
    let rows: Vec<Value> = sqlx::query_scalar(
        "select to_jsonb(l) from public.marketplace_user_listings l where seller_uid = $1 \
         and status in ('active', 'paused', 'sold_out') and ($2::uuid is null or id > $2) order by id limit $3",
    )
    .bind(&grant.seller_uid)
    .bind(cursor)
    .bind(limit)
    .fetch_all(state.write_db())
    .await?;
    let next = if rows.len() as i64 == limit { rows.last().map(|row| row["id"].clone()) } else { None };
    let ids: Vec<uuid::Uuid> =
        rows.iter().filter_map(|row| uuid::Uuid::parse_str(&live::field(row, "id", 80)).ok()).collect();
    let external = external_keys(state, grant.id, &ids).await;
    let links = ct_product_links(state, &grant.seller_uid, &ids).await;
    let sold = last_sold_minimums(state, &rows).await;
    let pricing = listing_pricing(state, &grant.seller_uid, &ids).await;
    Ok(json!({
        "listings": rows
            .iter()
            .map(|row| {
                let mut listing = tool_listing(row, &sold, &external, &pricing);
                listing["ctProductId"] = listing_ct_product(row, &links).map(Value::String).unwrap_or(Value::Null);
                listing
            })
            .collect::<Vec<_>>(),
        "cursor": next.unwrap_or(Value::Null),
    }))
}

fn seller_claims(grant: &Grant) -> crate::Claims {
    crate::Claims { uid: grant.seller_uid.clone(), ..Default::default() }
}

fn only_pokoin(body: &Value) -> Result<(), ApiError> {
    match text_field(body, &["channel"], 40).as_str() {
        "" | "pokoin" => Ok(()),
        "cardmarket" => Err(ApiError::conflict("This Pokoin account has no linked Cardmarket account.").with_code("cardmarket_unlinked")),
        _ => Err(ApiError::bad_request("Unknown channel.")),
    }
}

/// What a `stock` call writes for the listing as it is now. `None`: nothing.
pub fn stock_patch(current: i64, status: &str, target: i64) -> Result<Option<Value>, ApiError> {
    match status {
        "active" | "paused" | "sold_out" => {}
        _ => return Err(ApiError::conflict("This listing was removed on Pokoin.").with_code("listing_removed")),
    }
    // Stock returning to a listing that ran out puts it back on sale. A
    // listing the seller paused with stock on it stays paused.
    let revive = target > 0 && (status == "sold_out" || (status == "paused" && current <= 0));
    if target == current && !revive {
        return Ok(None);
    }
    let mut patch = json!({ "quantityAvailable": target });
    if revive {
        patch["status"] = json!("active");
    }
    Ok(Some(patch))
}

/// Set a listing's absolute quantity. Repeating the call changes nothing.
async fn stock(state: &DomainState, grant: &Grant, body: &Value) -> Result<Value, ApiError> {
    only_pokoin(body)?;
    let id = text_field(body, &["listingId"], 80);
    let uuid = uuid::Uuid::parse_str(&id).map_err(|_| ApiError::bad_request("Listing id invalid."))?;
    let target = live::number(&body["targetQuantity"]);
    if !target.is_finite() || target.fract() != 0.0 || !(0.0..=99.0).contains(&target) {
        return Err(ApiError::bad_request("targetQuantity must be between 0 and 99."));
    }
    let row = sqlx::query(
        "select quantity_available, status, price_pkn::float8 AS price_pkn from public.marketplace_user_listings where id = $1 and seller_uid = $2",
    )
    .bind(uuid)
    .bind(&grant.seller_uid)
    .fetch_optional(state.write_db())
    .await?
    .ok_or_else(|| ApiError::not_found("Listing not found for this seller."))?;
    let current = i64::from(row.try_get::<i32, _>("quantity_available")?);
    let status: String = row.try_get("status")?;
    let Some(mut patch) = stock_patch(current, &status, target as i64)? else {
        return Ok(json!({ "confirmed": true, "listingId": id, "quantity": current, "status": status, "changed": false }));
    };
    if row.try_get::<f64, _>("price_pkn")? <= 0.0 && patch["status"] == "active" { patch["status"] = json!("paused"); }
    let listing = super::listings::update_listing(state, &seller_claims(grant), &uuid.to_string(), &patch).await?;
    let quantity = live::number(&listing["quantityAvailable"]);
    if !quantity.is_finite() {
        return Err(ApiError::internal("Pokoin did not confirm the stock update."));
    }
    Ok(json!({
        "confirmed": true,
        "listingId": id,
        "quantity": quantity as i64,
        "status": listing["status"],
        "changed": true,
    }))
}

/// The Pokoin listing body for a tool's inventory item.
pub fn listing_body(item: &Value, seller_name: &str, country: &str) -> Result<Value, ApiError> {
    let identity = &item["identity"];
    let card = live::first(identity, &["publicId", "pokoinId", "cardId"], 80);
    let card = if card.is_empty() { live::field(item, "cardId", 80) } else { card };
    if card.is_empty() {
        return Err(ApiError::bad_request("This item has no Pokoin card id (identity.publicId).").with_code("card_unmapped"));
    }
    let price_pkn = if item.get("pricePkn").is_some() {
        live::number(&item["pricePkn"])
    } else {
        let currency = live::field(item, "currency", 8).to_uppercase();
        if !currency.is_empty() && currency != "EUR" {
            return Err(ApiError::bad_request("Prices must be in EUR or PKN.").with_code("currency_unsupported"));
        }
        (if item.get("priceEurCents").is_some() { live::number(&item["priceEurCents"]) } else { live::number(&item["price"]) * 100.0 } * PKN_PER_EUR_CENT as f64).round()
    };
    let paused = item["status"] == "paused";
    if !price_pkn.is_finite() || price_pkn < 0.0 || (price_pkn == 0.0 && !paused) {
        return Err(ApiError::bad_request("This item has no valid price."));
    }
    let finish = live::first(item, &["finish", "printing"], 40).to_lowercase().replace([' ', '-'], "_");
    let location = match &item["location"] {
        Value::String(label) => label.trim().to_string(),
        _ => live::first(item, &["locationLabel", "locationCode"], 64),
    };
    let mut body = json!({
        "cardId": card,
        "pricePkn": price_pkn,
        "quantityAvailable": item["quantity"],
        "condition": live::field(item, "condition", 20).to_uppercase(),
        "language": live::field(item, "language", 10).to_uppercase(),
        "reverse": finish == "reverse" || finish == "reverse_holo",
        "firstEdition": item["firstEdition"] == true || finish == "first_edition",
        "foilState": if finish == "reverse" || finish == "reverse_holo" { "reverse" } else if finish == "holo" { "holo" } else if finish == "foil" { "foil" } else { "standard" },
        "signed": item["signed"] == true, "altered": item["altered"] == true,
        "status": if paused { "paused" } else { "active" },
        "shippingAvailable": price_pkn > 0.0,
        "sellerName": seller_name,
        "sellerCountry": country,
        "location": location.chars().take(64).collect::<String>(),
        "targets": { "pokoin": true, "cardtrader": false },
    });
    // CardRails already resolved the printing. Keep its verified metadata even
    // when the generic marketplace versions view has not indexed that card yet.
    for (destination, source, maximum) in [
        ("cardName", "name", 240),
        ("setName", "setName", 240),
        ("collectorNumber", "number", 80),
        ("cardImageUrl", "art", 800),
    ] {
        let value = live::field(identity, source, maximum);
        if !value.is_empty() { body[destination] = json!(value); }
    }
    let game = live::field(identity, "game", 40);
    if !game.is_empty() {
        body["marketplaceGame"] = json!(game);
    }
    // A copy of a CardTrader product is that product on Pokoin too: the same
    // `ct:<product>` id the CardTrader import and the reconcile key on, so the
    // import adopts this listing instead of adding a second one (144).
    if let Some(product) = item_ct_product(item) {
        body["sourceListingId"] = json!(format!("ct:{product}"));
    }
    Ok(body)
}

/// The price store rows of these cards, every game, from fresh runs only:
/// `(game, row)`. Empty when the store cannot answer (never a failed quote).
const FACET_QUOTE_SQL: &str = "select price.game, price.card_id, price.language, price.condition, price.foil, \
       price.first_edition, price.min_pkn::float8 as min_pkn, price.offers, price.basis \
     from public.cardtrader_facet_prices as price \
     join public.cardtrader_facet_price_runs as run \
       on run.game = price.game and run.refreshed_at > now() - interval '3 days' \
     where price.card_id = any($1::bigint[])";

async fn facet_rows(state: &DomainState, card_ids: &[i64]) -> Vec<(String, FacetPrice)> {
    if card_ids.is_empty() {
        return Vec::new();
    }
    let rows = sqlx::query(FACET_QUOTE_SQL).bind(card_ids).fetch_all(state.read_db()).await;
    match rows {
        Ok(rows) => rows
            .iter()
            .filter_map(|row| {
                let basis = match row.try_get::<String, _>("basis").ok()?.as_str() {
                    "pro" => Basis::Pro,
                    "zero" => Basis::Zero,
                    _ => return None,
                };
                Some((
                    row.try_get::<String, _>("game").ok()?,
                    FacetPrice {
                        card_id: row.try_get("card_id").ok()?,
                        language: row.try_get("language").ok()?,
                        condition: row.try_get("condition").ok()?,
                        foil: row.try_get("foil").ok()?,
                        first_edition: row.try_get("first_edition").ok()?,
                        min_pkn: row.try_get("min_pkn").ok()?,
                        offers: i64::from(row.try_get::<i32, _>("offers").unwrap_or(0)),
                        basis,
                    },
                ))
            })
            .collect(),
        Err(error) => {
            tracing::warn!(%error, "price store quote lookup failed");
            Vec::new()
        }
    }
}

/// A quote item as the pricer's facets: the same keys the inventory price
/// check sends (`price_check::parse_items`).
pub fn quote_item(item: &Value, game: &str) -> PriceItem {
    let finish = live::first(item, &["printing", "finish"], 40).to_lowercase().replace([' ', '-'], "_");
    let reverse = finish == "reverse" || finish == "reverse_holo";
    PriceItem {
        card_id: live::first(&item["identity"], &["publicId", "pokoinId", "cardId"], 80),
        condition: condition_key(&live::field(item, "condition", 20)),
        language: live::field(item, "language", 10).to_uppercase(),
        reverse,
        first_edition: item["firstEdition"] == true || finish == "first_edition",
        // Pokémon's only finish facet is reverse; "Holo" is the printing itself.
        foil: game != "pokemon" && (finish == "foil" || finish == "holo"),
        graded: false,
        signed: item["signed"] == true,
        altered: item["altered"] == true,
    }
}

/// The CardTrader reference price of one quote item from the price store, in
/// EUR cents: the cheapest professional (Pokémon) or CardTrader Zero (other
/// games) copy of its facets. The item's game when it names one; otherwise
/// the only game the store has that card id in (CardTrader blueprint ids are
/// unique across games), never a guess between two.
pub fn facet_quote(rows: &[(String, FacetPrice)], game: &str, item: &Value, seller: Option<pokoin_external::ct_fees::Channel>) -> Option<i64> {
    let card_id: i64 = live::first(&item["identity"], &["publicId", "pokoinId", "cardId"], 80).parse().ok()?;
    let of_card: Vec<&(String, FacetPrice)> = rows.iter().filter(|(_, row)| row.card_id == card_id).collect();
    let game = if game.is_empty() {
        let first = &of_card.first()?.0;
        if of_card.iter().any(|(other, _)| other != first) {
            return None;
        }
        first.clone()
    } else {
        game.to_string()
    };
    let prices: Vec<FacetPrice> =
        of_card.into_iter().filter(|(row_game, _)| *row_game == game).map(|(_, row)| row.clone()).collect();
    let priced = quote_item(item, &game);
    if priced.one_of_a_kind() {
        return None;
    }
    let (_, matched) = facet_store::comp(&prices, &priced);
    // What a seller nets at that ask on CardTrader, after its commission.
    let channel = seller.unwrap_or(prices.first()?.basis.channel());
    matched
        .and_then(|pkn| pokoin_external::ct_fees::rule().net_pkn(pkn, channel))
        .map(|pkn| ((pkn / PKN_PER_EUR_CENT as f64).round() as i64).max(1))
}

/// The grant's seller's own CardTrader channel (Zero or direct), when they
/// connected CardTrader: their quotes net their own commission.
async fn grant_channel(state: &DomainState, grant: &Grant) -> Option<pokoin_external::ct_fees::Channel> {
    let fs = pokoin_external::firebase::FirestoreRest::from_env()?;
    let doc = pokoin_external::cardtrader::integration::read_integration_doc(&fs, &grant.seller_uid).await.ok()?;
    if !doc.exists {
        return None;
    }
    Some(pokoin_external::ct_fees::resolve_seller_channel_pool(state.read_db(), &doc.data).await)
}

/// Quote new inventory with the same exact facets used for existing listings:
/// the cheapest confirmed sale of the last 30 days, else the CardTrader
/// reference price of the facets from the price store (every game), else
/// the cheapest CardTrader ask of the card (Pokémon tiles). Card Rails lists
/// a quoted copy at that price and active; an unquoted one stays paused.
async fn sold_prices(state:&DomainState,grant:&Grant,body:&Value)->Result<Value,ApiError> {
    let items=body["items"].as_array().ok_or_else(||ApiError::bad_request("items is required"))?;
    if items.len()>500 {return Err(ApiError::bad_request("At most 500 inventory items per quote"));}
    let rows:Vec<Value>=items.iter().map(|item| {
      let finish=live::first(item,&["printing","finish"],40).to_lowercase().replace([' ','-'],"_");
      let condition=live::field(item,"condition",20).to_uppercase();
      json!({"card_id":item["identity"]["publicId"],"condition":if condition=="PO" {"Poor"}else{condition.as_str()},
        "language":live::field(item,"language",10).to_uppercase(),"reverse":finish=="reverse_holo"||finish=="reverse",
        "first_edition":item["firstEdition"]==true})
    }).collect();
    let card_ids:Vec<i64>={
      let mut ids:Vec<i64>=items.iter().filter_map(|item|live::first(&item["identity"],&["publicId","pokoinId","cardId"],80).parse().ok()).collect();
      ids.sort_unstable();ids.dedup();ids
    };
    let (sold,facets,seller)=tokio::join!(last_sold_minimums(state,&rows),facet_rows(state,&card_ids),grant_channel(state,grant));
    let ids:Vec<i64>=rows.iter().filter_map(|r|blueprint_id_of(&r["card_id"])).collect();
    let fallback:HashMap<i64,f64>=sqlx::query_as::<_,(i64,f64)>("SELECT blueprint_id,min(cheapest_price_pkn)::float8 FROM cheapest_homepage_cache_blueprint WHERE blueprint_id=ANY($1) AND provider='cardtrader' AND cheapest_price_pkn>0 GROUP BY blueprint_id").bind(&ids).fetch_all(state.read_db()).await.unwrap_or_default().into_iter().collect();
    let prices:Vec<Value>=items.iter().zip(&rows).map(|(item,row)| {
      let game=live::first(item,&["game"],40);
      let game=if game.is_empty(){live::field(&item["identity"],"game",40)}else{game}.to_lowercase();
      // Every CardTrader figure is what a seller nets there, after CardTrader's commission.
      let net_cents=|cents:i64|pokoin_external::ct_fees::rule().net_cents(cents as f64,pokoin_external::ct_fees::Channel::Direct).map(|c|(c.round() as i64).max(1));
      let price=blueprint_id_of(&row["card_id"]).and_then(|id| sold.get(&(id,live::field(row,"condition",20),live::field(row,"language",10),row["reverse"]==true,row["first_edition"]==true))).copied();
      let facet=facet_quote(&facets,&game,item,seller);
      let tile=blueprint_id_of(&row["card_id"]).and_then(|id|fallback.get(&id)).filter(|v|v.is_finite()&&**v>0.0).map(|v|(v/PKN_PER_EUR_CENT as f64).round()as i64).and_then(net_cents);
      json!({"itemId":item["id"],"publicId":row["card_id"],"minEurCents":price.or(facet).or(tile),
        "priceSource":if price.is_some(){"sold_exact_30d"}else if facet.is_some(){"cardtrader_facet_floor"}else if tile.is_some(){"cardtrader_tile_minimum"}else{"unavailable"}})
    }).collect();
    Ok(json!({"prices":prices,"windowDays":LAST_SOLD_WINDOW_DAYS}))
}

/// The seller's listing on the shelf for this CardTrader product: the import
/// (`source_listing_id = 'ct:<product>'`) first, else a product link.
async fn shelf_listing_for_ct_product(
    state: &DomainState,
    seller_uid: &str,
    product: &str,
) -> Result<Option<uuid::Uuid>, sqlx::Error> {
    sqlx::query_scalar(
        "select l.id from public.marketplace_user_listings l \
         where l.seller_uid = $1 and l.status in ('active', 'paused', 'sold_out') \
           and (l.source_listing_id = 'ct:' || $2 or exists (select 1 from public.marketplace_cardtrader_product_links k \
                where k.seller_uid = $1 and k.ct_product_id = $2 and k.listing_id = l.id)) \
         order by (l.source_listing_id = 'ct:' || $2) desc, l.created_at limit 1",
    )
    .bind(seller_uid)
    .bind(product)
    .fetch_optional(state.write_db())
    .await
}

/// Create a listing from a tool's item, at most once per idempotency key.
///
/// The key row is claimed first (`seller_api_listing_keys`), and the listing
/// row is bound to it inside the insert's own transaction, only while it is
/// still unbound. So:
/// - a retry after the answer was lost finds the key bound and answers the
///   same listing (`created: false`);
/// - two attempts at once both insert, one binds, the other rolls back and
///   answers the bound listing;
/// - a crash anywhere leaves either no row (the key unbound: the next attempt
///   creates it) or the row and its bound key together. Before 2026-10-20 the
///   key was bound after the insert committed; a crash in between left the key
///   claimed and unbound, and every retry answered `list_in_doubt` for ever.
async fn list(state: &DomainState, grant: &Grant, body: &Value) -> Result<Value, ApiError> {
    only_pokoin(body)?;
    let key = text_field(body, &["idempotencyKey"], 200);
    if key.is_empty() {
        return Err(ApiError::bad_request("idempotencyKey is required."));
    }
    let db = state.write_db();
    let bound = || async {
        sqlx::query_scalar::<_, Option<uuid::Uuid>>(
            "select listing_id from public.seller_api_listing_keys where grant_id = $1 and idempotency_key = $2",
        )
        .bind(grant.id)
        .bind(&key)
        .fetch_optional(db)
        .await
        .map_err(api::store_error)
        .map(Option::flatten)
    };
    let existing = |id: uuid::Uuid| json!({ "confirmed": true, "listingId": id.to_string(), "stockMode": "absolute", "created": false });
    if let Some(id) = bound().await? {
        return Ok(existing(id));
    }
    let (name, country) = seller_profile(state, &grant.seller_uid).await;
    // A refused item never claims its key.
    let listing_body = listing_body(&body["item"], if name.is_empty() { "Pokoin seller" } else { &name }, &country)?;
    // The item is a CardTrader product this seller's shelf already has (the
    // CardTrader import listed it): answer that listing, never a second one.
    // Pricing never applies to it either — the shelf listing keeps its own
    // price and quantity. Before 2026-10-23 a tool holding the same CardTrader
    // stock re-listed every copy (12,115 duplicate listings on 2026-10-22).
    if let Some(product) = item_ct_product(&body["item"]) {
        let matched = shelf_listing_for_ct_product(state, &grant.seller_uid, &product)
            .await
            .map_err(api::store_error)?;
        if let Some(id) = matched {
            let claimed: Option<Option<uuid::Uuid>> = sqlx::query_scalar(
                "insert into public.seller_api_listing_keys (grant_id, idempotency_key, listing_id) values ($1, $2, $3) \
                 on conflict (grant_id, idempotency_key) do update set listing_id = excluded.listing_id \
                 where seller_api_listing_keys.listing_id is null returning listing_id",
            )
            .bind(grant.id)
            .bind(&key)
            .bind(id)
            .fetch_optional(db)
            .await
            .map_err(|error| match error.as_database_error().and_then(|e| e.constraint()) {
                // Another item of this tool already is that listing (144).
                Some("seller_api_listing_keys_listing_uidx") => ApiError::conflict(
                    "Another item of this tool is already this CardTrader product's listing.",
                )
                .with_code("ct_product_listed"),
                _ => api::store_error(error),
            })?;
            // Another attempt bound the key first: that listing.
            let id = match claimed.flatten() {
                Some(id) => id,
                None => bound().await?.unwrap_or(id),
            };
            let mut answer = existing(id);
            answer["matched"] = json!("cardtrader_product");
            return Ok(answer);
        }
    }
    // An unknown group or strategy is refused before the key is claimed.
    let unpriced = listing_body["status"] == "paused" && live::number(&listing_body["pricePkn"]) <= 0.0;
    let mut pricing = list_pricing(body);
    pricing.check(state, &grant.seller_uid).await?;
    let from_account = pricing == super::pricer::BatchPricing::None && unpriced;
    if from_account {
        // No choice on the item or the call: the account default prices an
        // unpriced item. A priced item keeps its price and no group.
        pricing = account_default_pricing(state, grant).await;
    }
    sqlx::query(
        "insert into public.seller_api_listing_keys (grant_id, idempotency_key) values ($1, $2) \
         on conflict (grant_id, idempotency_key) do nothing",
    )
    .bind(grant.id)
    .bind(&key)
    .execute(db)
    .await
    .map_err(api::store_error)?;
    let game = live::field(&listing_body, "marketplaceGame", 40);
    let created = super::listings::create_listing_keyed(
        state,
        &seller_claims(grant),
        &listing_body,
        if game.is_empty() { "pokemon" } else { &game },
        Some((grant.id, key.as_str())),
    )
    .await;
    let listing = match created {
        Ok(listing) => listing,
        // Another attempt with this key bound its row first: that listing.
        Err(error) if error.code.as_deref() == Some("list_key_bound") => {
            return match bound().await? {
                Some(id) => Ok(existing(id)),
                None => Err(error),
            };
        }
        // Refused before or by the insert: nothing exists, free the key.
        Err(error) if error.status.is_client_error() => {
            let _ = sqlx::query(
                "delete from public.seller_api_listing_keys where grant_id = $1 and idempotency_key = $2 and listing_id is null",
            )
            .bind(grant.id)
            .bind(&key)
            .execute(db)
            .await;
            return Err(error);
        }
        Err(error) => return Err(error),
    };
    let id = uuid::Uuid::parse_str(&live::field(&listing, "id", 80))
        .map_err(|_| ApiError::internal("Pokoin did not confirm the listing."))?;
    let mut out = json!({
        "confirmed": true,
        "listingId": id.to_string(),
        "stockMode": "absolute",
        "created": true,
        "quantity": listing["quantityAvailable"],
    });
    // The listing exists and the key is bound: pricing never undoes that.
    if pricing != super::pricer::BatchPricing::None {
        let priced = price_listed_item(state, &grant.seller_uid, &pricing, id, unpriced).await;
        if let Some(object) = out.as_object_mut() {
            object.extend(priced.as_object().cloned().unwrap_or_default());
            // Priced by the seller's account default, not the item or the call.
            object.insert("pricingFromAccountDefault".into(), json!(from_account));
        }
    }
    Ok(out)
}

/// The pricing a Card Rails `list` asked for: `item.pricingGroupId` /
/// `item.pricingStrategyId`, else the call's own (the batch default).
fn list_pricing(body: &Value) -> super::pricer::BatchPricing {
    match super::pricer::BatchPricing::from_fields(&body["item"]) {
        super::pricer::BatchPricing::None => super::pricer::BatchPricing::from_fields(body),
        chosen => chosen,
    }
}

/// The seller's account default (`scan-settings`' `pricingGroupId` /
/// `pricingStrategyId`), for an unpriced `list` item with no choice of its
/// own or on the call. A default whose group or strategy is gone, or that
/// cannot be read, is no default: the item stays paused at 0, as with none.
async fn account_default_pricing(state: &DomainState, grant: &Grant) -> super::pricer::BatchPricing {
    use super::pricer::BatchPricing;
    let settings = match scan_settings(state, grant).await {
        Ok(settings) => settings,
        Err(error) => {
            tracing::warn!(error = %error.message, "account default pricing unreadable for a cardrails list");
            return BatchPricing::None;
        }
    };
    let pricing = BatchPricing::from_fields(&settings["scanSettings"]);
    if pricing == BatchPricing::None {
        return pricing;
    }
    match pricing.check(state, &grant.seller_uid).await {
        Ok(()) => pricing,
        Err(error) => {
            tracing::warn!(error = %error.message, "account default pricing no longer exists; the item stays unpriced");
            BatchPricing::None
        }
    }
}

/// A just-listed item and its batch pricing: an unpriced item gets the
/// strategy's price (and goes on sale when the strategy says so and a comp
/// exists); a priced item keeps its price and only joins the group.
/// Answers `{ pricingGroupId?, pricingStrategyId?, priced, pricePkn, status, pricingError? }`.
async fn price_listed_item(
    state: &DomainState,
    uid: &str,
    pricing: &super::pricer::BatchPricing,
    id: uuid::Uuid,
    unpriced: bool,
) -> Value {
    use super::pricer::BatchPricing;
    let mut out = match pricing {
        BatchPricing::Group(group) => json!({ "pricingGroupId": group }),
        BatchPricing::Strategy(strategy) => json!({ "pricingStrategyId": strategy }),
        BatchPricing::None => json!({}),
    };
    let ids = [id];
    let result = if unpriced {
        pricing.price_new_listings(state, uid, &ids).await.map(|plan| plan["applied"].as_u64().unwrap_or(0) > 0)
    } else if let BatchPricing::Group(group) = pricing {
        pokoin_external::pricing_store::add_members(state.write_db(), uid, group, &ids)
            .await
            .map(|_| false)
            .map_err(super::pricer::from_external)
    } else {
        Ok(false)
    };
    match result {
        Ok(priced) => out["priced"] = json!(priced),
        Err(error) => {
            out["priced"] = json!(false);
            out["pricingError"] = json!(error.message);
        }
    }
    if let Ok(Some(row)) = sqlx::query_as::<_, (f64, String)>(
        "select price_pkn::float8, status from public.marketplace_user_listings where id = $1",
    )
    .bind(id)
    .fetch_optional(state.write_db())
    .await
    {
        out["pricePkn"] = json!(row.0);
        // The euro price of that PKN price, rounded as `price-quote` does.
        out["priceEurCents"] = json!((row.0 / PKN_PER_EUR_CENT as f64).round());
        out["status"] = json!(row.1);
    }
    out
}

/// `pricing-groups`: the seller's groups and strategies, for a tool's
/// "pricing" picker before a batch is loaded.
async fn pricing_groups(state: &DomainState, grant: &Grant) -> Result<Value, ApiError> {
    let strategies = super::pricer::seller_strategies(&grant.seller_uid).await?;
    let groups = pokoin_external::pricing_store::list_groups(state.write_db(), &grant.seller_uid)
        .await
        .map_err(super::pricer::from_external)?;
    Ok(pricing_groups_view(&groups, &strategies))
}

/// At most this many items per `cm-undercut`.
const MAX_CM_ITEMS: usize = 2_000;

/// How `cm-undercut` picks its rows: exactly one of these.
#[derive(Debug, PartialEq)]
enum CmMode {
    Items,
    Group(String),
    Listings,
}

/// The single row-picker the call names, else a 400.
#[allow(clippy::result_large_err)]
fn cm_mode(body: &Value) -> Result<CmMode, ApiError> {
    let group = body["pricingGroupId"]
        .as_str()
        .filter(|id| !id.trim().is_empty());
    let named = usize::from(body.get("items").is_some())
        + usize::from(group.is_some())
        + usize::from(body["listings"] == true);
    if named != 1 {
        return Err(ApiError::bad_request(
            "Send exactly one of items, pricingGroupId or listings: true.",
        ));
    }
    if body.get("items").is_some() {
        let items = body["items"]
            .as_array()
            .ok_or_else(|| ApiError::bad_request("items must be an array."))?;
        if items.is_empty() || items.len() > MAX_CM_ITEMS {
            return Err(ApiError::bad_request(format!(
                "Send 1 to {MAX_CM_ITEMS} items."
            )));
        }
        Ok(CmMode::Items)
    } else if let Some(group) = group {
        Ok(CmMode::Group(group.trim().to_string()))
    } else {
        Ok(CmMode::Listings)
    }
}

/// Rows per `cm-undercut` page: 200 by default, at most 500.
fn cm_limit(body: &Value) -> usize {
    body["limit"].as_i64().unwrap_or(200).clamp(1, 500) as usize
}

/// The window of `items` this call answers: `offset .. offset + limit`, and
/// the offset to ask for the rest (`None` at the end).
fn cm_item_page(body: &Value, len: usize) -> (usize, usize, Option<usize>) {
    let offset = body["offset"].as_u64().unwrap_or(0).min(len as u64) as usize;
    let end = (offset + cm_limit(body)).min(len);
    (offset, end, (end < len).then_some(end))
}

/// The cursor to echo for the listing pickers: the last listing id of a full
/// page, else nothing, because a short page is the end.
fn cm_cursor(rows: &[Value], limit: usize) -> Value {
    if rows.len() == limit {
        rows.last()
            .map(|row| row["id"].clone())
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    }
}

/// One seller type of one row: 1 cent under its cheapest Cardmarket offer, in
/// cents and PKN, beside the minimum and the facet it was read at. A 1-cent
/// (or smaller) minimum has nothing to undercut and is no answer, so a tool
/// never sees a 0.
fn cm_side(entry: &Value) -> Value {
    let Some(gross_pkn) = entry["grossPkn"].as_f64() else {
        return Value::Null;
    };
    let min_eur_cents = (gross_pkn / 2.0).round() as i64;
    if min_eur_cents <= 1 {
        return Value::Null;
    }
    json!({
        "minEurCents": min_eur_cents,
        "undercutEurCents": min_eur_cents - 1,
        "undercutPkn": (min_eur_cents - 1) * PKN_PER_EUR_CENT,
        "offers": entry["offers"],
        "countsComplete": entry["countsComplete"],
        "facet": {
            "condition": entry["condition"], "language": entry["language"],
            "finish": entry["finish"], "firstEdition": entry["firstEdition"],
        },
    })
}

/// One answer row: what the listing is, the comp key it was read at, and each
/// seller type's undercut price (`None` where Cardmarket has no such offer).
fn cm_response_row(
    input: &Value,
    row: Option<&Value>,
    comp: Option<&Value>,
    m: Match,
    listed: bool,
) -> Value {
    let row_value = row.cloned().unwrap_or_else(|| json!({}));
    let item = facet_store::item_from_listing(&row_value);
    let game = row_value["marketplace_game"].as_str().unwrap_or("pokemon");
    // A graded, signed or altered copy is no scanned facet's copy, so every
    // source, this one included, holds only the any-copy key for it.
    let key = if item.one_of_a_kind() { Match::ANY } else { m }.key();
    let offers = comp
        .and_then(|comp| comp.get("sources"))
        .and_then(|sources| sources.get("cardmarketoffers"))
        .cloned()
        .unwrap_or(Value::Null);
    let private = cm_side(&offers["private"][&key]);
    let pro = cm_side(&offers["pro"][&key]);
    let status = if row.is_none() || comp.is_none() {
        "card_unmapped"
    } else if comp.is_some_and(|comp| comp["sourceStatus"]["cardmarketoffers"] == "unavailable") {
        "unavailable"
    } else if !private.is_null() || !pro.is_null() {
        "priced"
    } else {
        "no_offers"
    };
    json!({
        "itemId": if listed { Value::Null } else { input["itemId"].clone() },
        "listingId": if listed { row_value["id"].clone() } else { Value::Null },
        "cardId": if item.card_id.is_empty() { Value::Null } else { json!(item.card_id) },
        "game": game,
        "condition": item.condition,
        "language": item.language,
        "finish": if pokoin_external::price_sources::item_finish(&item, game) { "Y" } else { "N" },
        "firstEdition": if item.first_edition { "Y" } else { "N" },
        "quantity": if listed {
            row_value["quantity_available"].as_i64().unwrap_or(1)
        } else {
            input["quantity"].as_i64().unwrap_or(1).max(1)
        },
        "key": key,
        "status": status,
        "private": private,
        "pro": pro,
    })
}

/// The quantity-weighted value of the page under each seller type.
fn cm_totals(rows: &[Value]) -> Value {
    let mut out = json!({});
    for side in ["private", "pro"] {
        let (mut cents, mut pkn, mut priced) = (0i64, 0i64, 0usize);
        for row in rows {
            if let Some(undercut_pkn) = row[side]["undercutPkn"].as_i64() {
                let quantity = row["quantity"].as_i64().unwrap_or(1);
                cents += row[side]["undercutEurCents"].as_i64().unwrap_or(0) * quantity;
                pkn += undercut_pkn * quantity;
                priced += 1;
            }
        }
        out[side] = json!({ "eurCents": cents, "pkn": pkn, "priced": priced, "missing": rows.len() - priced });
    }
    out
}

/// `cm-undercut`: 1 cent under the cheapest Cardmarket offer of each row, from
/// private and from professional sellers, for a script or for valuing a lot.
/// Read-only, and it prices nothing: no strategy and no write.
#[allow(clippy::result_large_err)]
async fn cm_undercut(state: &DomainState, grant: &Grant, body: &Value) -> Result<Value, ApiError> {
    use pokoin_external::pricing_store;
    let mode = cm_mode(body)?;
    let m = pokoin_external::pricing::strategy_match(body);
    let limit = cm_limit(body);
    let listed = mode != CmMode::Items;
    let (mut next_offset, mut cursor) = (None, Value::Null);
    let mut as_of: Option<&str> = None;
    let (inputs, rows): (Vec<Value>, Vec<Option<Value>>) = match mode {
        CmMode::Items => {
            let items = body["items"].as_array().expect("validated items");
            let (start, end, next) = cm_item_page(body, items.len());
            next_offset = next;
            let inputs = items[start..end].to_vec();
            let rows = inputs
                .iter()
                .enumerate()
                .map(|(index, item)| quote_row(item, start + index))
                .collect();
            (inputs, rows)
        }
        mode => {
            let group = match &mode {
                CmMode::Group(id) => {
                    if pricing_store::group(state.write_db(), &grant.seller_uid, id)
                        .await
                        .map_err(super::pricer::from_external)?
                        .is_none()
                    {
                        return Err(ApiError::bad_request("Pricing group not found.")
                            .with_code("pricing_group_unknown"));
                    }
                    Some(id.clone())
                }
                _ => None,
            };
            let after = uuid::Uuid::parse_str(&text_field(body, &["cursor"], 80)).ok();
            let rows: Vec<Value> = sqlx::query_scalar(
                "select to_jsonb(l) from public.marketplace_user_listings l \
                  where l.seller_uid = $1 and l.status in ('active', 'paused') \
                    and ($2::uuid is null or l.id > $2) \
                    and ($3::text is null or exists (select 1 from public.seller_pricing_group_members m \
                           where m.listing_id = l.id and m.seller_uid = $1 and m.group_id = $3)) \
                  order by l.id limit $4",
            )
            .bind(grant.seller_uid.as_str())
            .bind(after)
            .bind(group)
            .bind(limit as i64)
            .fetch_all(state.write_db())
            .await?;
            cursor = cm_cursor(&rows, limit);
            let inputs = rows.clone();
            (inputs, rows.into_iter().map(Some).collect())
        }
    };
    let listing_rows: Vec<Value> = rows
        .iter()
        .filter_map(|row| row.as_ref())
        .cloned()
        .collect();
    let comps = super::pricer::comps_for(state, &grant.seller_uid, &listing_rows, false)
        .await
        .map_err(|error| *error)?;
    let out: Vec<Value> = inputs
        .iter()
        .zip(&rows)
        .map(|(input, row)| {
            let comp = row
                .as_ref()
                .and_then(|row| row["id"].as_str())
                .and_then(|id| comps.get(id));
            // The day the offers were seen, newest of the page: rows age apart.
            if let Some(day) =
                comp.and_then(|comp| comp["sources"]["cardmarketoffers"]["asOf"].as_str())
            {
                as_of = Some(as_of.map_or(day, |seen| seen.max(day)));
            }
            cm_response_row(input, row.as_ref(), comp, m, listed)
        })
        .collect();
    Ok(json!({
        "rows": out,
        "totals": cm_totals(&out),
        "asOf": as_of,
        "nextOffset": next_offset,
        "cursor": cursor,
        "pknPerEurCent": PKN_PER_EUR_CENT,
    }))
}

/// At most this many rows per `price-quote`.
const MAX_QUOTE_ITEMS: usize = 500;

/// `price-quote`: what the pricer would price each row at, before upload.
/// Read-only. Each row is priced by its own group or strategy, else the
/// call's; a group's strategy is used for its rows. The engine is the one
/// Pokoin listings use (`handlers::pricer::comps_for` + `pokoin_external::pricing`).
async fn price_quote(state: &DomainState, grant: &Grant, body: &Value) -> Result<Value, ApiError> {
    use super::pricer::BatchPricing;
    let uid = grant.seller_uid.as_str();
    let items = body["items"].as_array().cloned().unwrap_or_default();
    if items.is_empty() || items.len() > MAX_QUOTE_ITEMS {
        return Err(ApiError::bad_request(format!("Send 1 to {MAX_QUOTE_ITEMS} items.")));
    }
    let default = BatchPricing::from_fields(body);
    default.check(state, uid).await?;
    let strategies = super::pricer::seller_strategies(uid).await?;
    let groups = pokoin_external::pricing_store::list_groups(state.write_db(), uid)
        .await
        .map_err(super::pricer::from_external)?;
    // Each row as a listing row the pricer reads, plus what prices it.
    let mut rows = Vec::new();
    let mut quotes: Vec<Value> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let item_id = item["itemId"].clone();
        let chosen = match BatchPricing::from_fields(item) {
            BatchPricing::None => default.clone(),
            own => own,
        };
        let (strategy, group_id, status) = match &chosen {
            BatchPricing::None => (None, Value::Null, "no_pricing"),
            BatchPricing::Group(id) => match groups.iter().find(|g| g["id"] == id.as_str()) {
                Some(group) => match strategies.iter().find(|s| s["id"] == group["strategyId"]) {
                    Some(strategy) => (Some(strategy.clone()), json!(id), ""),
                    None => (None, json!(id), "unknown_strategy"),
                },
                None => (None, json!(id), "unknown_group"),
            },
            BatchPricing::Strategy(id) => match strategies.iter().find(|s| s["id"] == id.as_str()) {
                Some(strategy) => (Some(strategy.clone()), Value::Null, ""),
                None => (None, Value::Null, "unknown_strategy"),
            },
        };
        let mut quote = json!({
            "itemId": item_id, "strategyId": strategy.as_ref().map(|s| s["id"].clone()).unwrap_or(Value::Null),
            "pricingGroupId": group_id, "status": status,
            "compPkn": Value::Null, "askPkn": Value::Null, "pricePkn": Value::Null, "priceEurCents": Value::Null,
        });
        if strategy.is_some() {
            match quote_row(item, index) {
                Some(row) => rows.push((index, row, strategy.clone().unwrap_or(Value::Null))),
                None => quote["status"] = json!("card_unmapped"),
            }
        }
        quotes.push(quote);
    }
    // Each row is quoted by its own strategy, and a zero-only one must be read
    // from the live book: a stored facet holds no per-offer Zero data.
    let mut plain: Vec<Value> = Vec::new();
    let mut zero_only: Vec<Value> = Vec::new();
    for (_, row, strategy) in &rows {
        if pokoin_external::pricing::zero_only(strategy) {
            zero_only.push(row.clone());
        } else {
            plain.push(row.clone());
        }
    }
    let mut comps = super::pricer::comps_for(state, uid, &plain, false)
        .await
        .map_err(|error| *error)?;
    if !zero_only.is_empty() {
        let zero_comps = super::pricer::comps_for(state, uid, &zero_only, true)
            .await
            .map_err(|error| *error)?;
        comps.extend(zero_comps);
    }
    for (index, row, strategy) in &rows {
        let comp = comps.get(row["id"].as_str().unwrap_or(""));
        let quote = &mut quotes[*index];
        let comp_pkn = comp.and_then(|comp| pokoin_external::pricing::strategy_comp(comp, strategy));
        let target = pokoin_external::pricing::evaluate_strategy_target(comp_pkn, strategy);
        quote["compPkn"] = json!(comp_pkn);
        quote["askPkn"] = json!(comp.and_then(|comp| quote_ask(comp, strategy)));
        quote["pricePkn"] = json!(target);
        quote["priceEurCents"] = json!(target.map(|pkn| (pkn / PKN_PER_EUR_CENT as f64).round()));
        quote["status"] = json!(match (comp_pkn, target) {
            (None, _) => "no_comp",
            (Some(_), None) => "no_price",
            _ => "priced",
        });
    }
    Ok(json!({ "quotes": quotes, "pknPerEurCent": PKN_PER_EUR_CENT }))
}

/// A connector item as the listing row the price check reads (the same
/// identity and facets as `list`), or `None` without a Pokoin card id.
fn quote_row(item: &Value, index: usize) -> Option<Value> {
    let body = listing_body(&with_quote_defaults(item), "", "").ok()?;
    let game = live::first(&item["identity"], &["game"], 40);
    let game = if game.is_empty() { live::field(item, "game", 40) } else { game };
    Some(json!({
        "id": format!("q{index}"), "card_id": body["cardId"], "condition": body["condition"],
        "language": body["language"], "foil_state": body["foilState"], "reverse": body["reverse"],
        "first_edition": body["firstEdition"], "signed": body["signed"], "altered": body["altered"],
        "graded": false, "marketplace_game": if game.is_empty() { "pokemon".to_string() } else { game.to_lowercase() },
        "status": "paused", "price_pkn": 0,
    }))
}

/// `listing_body` wants a quantity and a price; a quote has neither.
fn with_quote_defaults(item: &Value) -> Value {
    let mut item = item.clone();
    if let Some(object) = item.as_object_mut() {
        object.entry("quantity").or_insert(json!(1));
        object.insert("status".into(), json!("paused"));
        object.insert("priceEurCents".into(), json!(0));
        object.remove("pricePkn");
        object.remove("price");
    }
    item
}

/// The CardTrader ask of the offer a strategy priced from (its toggles'
/// `ctMatch` entry), for the tool to show beside the net.
fn quote_ask(comp: &Value, strategy: &Value) -> Option<f64> {
    // Only CardTrader offers have an ask (an unknown source reads as CardTrader).
    if !matches!(strategy["source"].as_str(), None | Some("cardtrader")) || strategy["basis"] == "sold" {
        return None;
    }
    let key = pokoin_external::pricing::strategy_match(strategy).key();
    comp.get("ctMatch")
        .and_then(|map| map.get(&key))
        .and_then(|entry| entry["grossPkn"].as_f64())
        .or_else(|| (key == "CLFE").then(|| comp["ctMatchedGrossPkn"].as_f64()).flatten())
}

/// `pricing-strategy-save` / `pricing-strategy-delete`: the same strategies,
/// and the same checks, as the Pricer on Pokoin.
async fn pricing_strategy_write(state: &DomainState, grant: &Grant, body: &Value, delete: bool) -> Result<Value, ApiError> {
    use pokoin_external::pricing_strategies as strategies;
    let fs = pokoin_external::firebase::FirestoreRest::from_env()
        .ok_or_else(|| ApiError::internal("Firebase Admin credentials are not configured."))?;
    let uid = grant.seller_uid.as_str();
    if delete {
        let id = text_field(body, &["id"], 40);
        let left = strategies::delete(&fs, state.write_db(), uid, &id).await.map_err(super::pricer::from_external)?;
        return Ok(json!({ "strategies": left.iter().map(strategies::view).collect::<Vec<_>>() }));
    }
    if !body["strategy"].is_object() {
        return Err(ApiError::bad_request("Send the strategy in `strategy`."));
    }
    let (saved, all) = strategies::save(&fs, uid, &body["strategy"], json!({})).await.map_err(super::pricer::from_external)?;
    Ok(json!({ "strategy": strategies::view(&saved), "strategies": all.iter().map(strategies::view).collect::<Vec<_>>() }))
}

fn pricing_groups_view(groups: &[Value], strategies: &[Value]) -> Value {
    let strategy = |id: &Value| strategies.iter().find(|s| &s["id"] == id);
    json!({
        "groups": groups.iter().map(|group| {
            let used = strategy(&group["strategyId"]);
            json!({
                "id": group["id"], "name": group["name"], "strategyId": group["strategyId"],
                "strategyName": used.map(|s| s["name"].clone()).unwrap_or(Value::Null),
                "summary": used.map(|s| json!(pokoin_external::pricing::strategy_summary(s))).unwrap_or(Value::Null),
                "autoDaily": group["autoDaily"], "listingCount": group["listingCount"],
            })
        }).collect::<Vec<_>>(),
        // The whole strategy, so a tool shows the rule without its own engine.
        "strategies": strategies.iter().map(pokoin_external::pricing_strategies::view).collect::<Vec<_>>(),
    })
}

/// A connector listing id the grant can never name: unknown, not malformed.
fn listing_uuid(id: &str) -> Result<uuid::Uuid, ApiError> {
    uuid::Uuid::parse_str(id)
        .map_err(|_| ApiError::not_found("Listing not found for this seller.").with_code("listing_not_found"))
}

/// The seller's raw listing row. Another seller's listing does not exist,
/// exactly like the marketplace update path answers.
async fn seller_listing_row(state: &DomainState, seller_uid: &str, id: uuid::Uuid) -> Result<Value, ApiError> {
    sqlx::query_scalar::<_, Value>(
        "select to_jsonb(l) from public.marketplace_user_listings l where id = $1 and seller_uid = $2",
    )
    .bind(id)
    .bind(seller_uid)
    .fetch_optional(state.write_db())
    .await?
    .ok_or_else(|| ApiError::not_found("Listing not found for this seller.").with_code("listing_not_found"))
}

/// The `update` patch for a tool's item: only the fields the item carries
/// change, mapped exactly like `list` (`listing_body`). A price of 0 or less
/// is unpriced inventory: it pauses the listing and sends no price.
pub fn update_patch(item: &Value) -> Result<Value, ApiError> {
    let given = |key: &str| item.get(key).is_some_and(|value| !value.is_null());
    let mut patch = json!({});
    // An exact PKN price wins over euro cents, as in `list`: an odd PKN
    // price has no exact cent (docs/pricer-cardrails-contract.md).
    if given("pricePkn") {
        let pkn = live::number(&item["pricePkn"]);
        if !pkn.is_finite() || pkn < 0.0 {
            return Err(ApiError::bad_request("This item has no valid price."));
        }
        if pkn <= 0.0 {
            patch["status"] = json!("paused");
        } else {
            patch["pricePkn"] = json!((pkn * 100.0).round() / 100.0);
        }
    } else if given("priceEurCents") {
        let cents = live::number(&item["priceEurCents"]);
        if !cents.is_finite() {
            return Err(ApiError::bad_request("This item has no valid price."));
        }
        if cents <= 0.0 {
            patch["status"] = json!("paused");
        } else {
            patch["pricePkn"] = json!((cents * PKN_PER_EUR_CENT as f64).round());
        }
    }
    if given("condition") {
        let condition = live::field(item, "condition", 20).to_uppercase();
        // The marketplace update resets an empty condition/language to its
        // default; normalize here so a repeat of the same item is a no-op.
        patch["condition"] = json!(if condition.is_empty() { "NM" } else { &condition });
    }
    if given("language") {
        let language = live::field(item, "language", 10).to_uppercase();
        patch["language"] = json!(if language.is_empty() { "EN" } else { &language });
    }
    if given("printing") || given("finish") {
        let finish = live::first(item, &["finish", "printing"], 40).to_lowercase().replace([' ', '-'], "_");
        patch["reverse"] = json!(finish == "reverse" || finish == "reverse_holo");
        patch["foilState"] =
            json!(if finish == "reverse" || finish == "reverse_holo" { "reverse" } else if finish == "holo" { "holo" } else if finish == "foil" { "foil" } else { "standard" });
        if finish == "first_edition" {
            patch["firstEdition"] = json!(true);
        }
    }
    if given("firstEdition") {
        patch["firstEdition"] = json!(item["firstEdition"] == true);
    }
    if given("signed") {
        patch["signed"] = json!(item["signed"] == true);
    }
    if given("altered") {
        patch["altered"] = json!(item["altered"] == true);
    }
    if given("location") {
        let location = match &item["location"] {
            Value::String(label) => label.trim().to_string(),
            _ => live::first(item, &["locationLabel", "locationCode"], 64),
        };
        patch["location"] = json!(location.chars().take(64).collect::<String>());
    }
    Ok(patch)
}

/// A listing that is paused only because it had no price (Card Rails lists
/// an unquoted copy as `paused` at 0, and Pokoin cannot sell at 0) goes on
/// sale when an update gives it a price. A listing the seller paused with a
/// price on it stays paused: only a price of 0 marks "paused for no price".
pub fn activate_priced(row: &Value, patch: &mut Value) {
    let unpriced = live::number(&row["price_pkn"]);
    let priced = patch.get("pricePkn").map(live::number).is_some_and(|pkn| pkn.is_finite() && pkn > 0.0);
    if live::field(row, "status", 20) == "paused"
        && !(unpriced.is_finite() && unpriced > 0.0)
        && priced
        && patch.get("status").is_none()
        && live::number(&row["quantity_available"]) > 0.0
    {
        patch["status"] = json!("active");
    }
}

/// Would this patch change the stored listing? Repeating the same `update`
/// must answer `changed: false`, so a retry never rewrites or re-queues.
fn patch_differs(row: &Value, patch: &Value) -> bool {
    if patch.get("pricePkn").is_some_and(|price| live::number(&row["price_pkn"]) != live::number(price)) {
        return true;
    }
    for (key, column, max) in [
        ("condition", "condition", 20),
        ("language", "language", 10),
        ("foilState", "foil_state", 40),
        ("location", "location", 64),
    ] {
        if patch.get(key).is_some_and(|value| live::field(row, column, max) != value.as_str().unwrap_or_default()) {
            return true;
        }
    }
    for (key, column) in
        [("reverse", "reverse"), ("firstEdition", "first_edition"), ("signed", "signed"), ("altered", "altered")]
    {
        if patch.get(key).is_some() && (row[column] == true) != (patch[key] == true) {
            return true;
        }
    }
    if patch.get("status").is_some_and(|status| live::field(row, "status", 20) != status.as_str().unwrap_or_default()) {
        return true;
    }
    false
}

/// Change one listing from a tool's item. Only present fields change, and
/// repeating the same update changes nothing. The write goes through the
/// marketplace's own update path, so validation, events and the CardTrader
/// sync stay identical to a seller editing by hand.
async fn update(state: &DomainState, grant: &Grant, body: &Value) -> Result<Value, ApiError> {
    only_pokoin(body)?;
    let id = text_field(body, &["listingId"], 80);
    let uuid = listing_uuid(&id)?;
    if !body["item"].is_object() {
        return Err(ApiError::bad_request("Send the fields to change in `item`."));
    }
    let mut patch = update_patch(&body["item"])?;
    let row = seller_listing_row(state, &grant.seller_uid, uuid).await?;
    activate_priced(&row, &mut patch);
    if !matches!(live::field(&row, "status", 20).as_str(), "active" | "paused" | "sold_out") {
        return Err(ApiError::conflict("This listing was removed on Pokoin.").with_code("listing_removed"));
    }
    // A manual price takes the listing out of its pricing group, unless the
    // item names that group (`item.pricingGroupId`); `pricingGroupId: null`
    // takes it out at any price, another group id moves it there. The move
    // is decided and applied in the write's transaction, under the row lock
    // (`pricer::apply_guard`; specs/tla/price-ownership).
    let uid = grant.seller_uid.as_str();
    let named = super::pricer::named_group(&body["item"]);
    if let Some(group) = named.as_deref().filter(|g| !g.is_empty()) {
        // An unknown group is refused before anything is written.
        super::pricer::BatchPricing::Group(group.to_string()).check(state, uid).await?;
    }
    // What the guard would do as the listing reads now: a call that changes
    // no field and moves no group writes nothing (a retry re-queues nothing).
    let current = pokoin_external::pricing_store::listing_groups(state.write_db(), uid, &[uuid])
        .await
        .map_err(super::pricer::from_external)?
        .into_iter()
        .next()
        .and_then(|(_, group)| group["id"].as_str().map(str::to_string));
    let manual = super::pricer::is_manual_price(live::number(&row["price_pkn"]), patch.get("pricePkn").map(live::number));
    let movement = super::pricer::group_move(current.as_deref(), named.as_deref(), manual);
    let differs = patch_differs(&row, &patch);
    let mut outcome = super::pricer::GroupOutcome::default();
    let row = if differs || movement != super::pricer::GroupMove::Keep {
        let guard = super::pricer::GroupGuard::Manual { named, may_join: true };
        outcome = super::listings::update_listing_guarded(state, &seller_claims(grant), &uuid.to_string(), &patch, &guard)
            .await?
            .1;
        // The marketplace update returns its public shape; read the raw row
        // back for the tool's listing shape.
        sqlx::query_scalar::<_, Value>("select to_jsonb(l) from public.marketplace_user_listings l where id = $1")
            .bind(uuid)
            .fetch_one(state.write_db())
            .await?
    } else {
        row
    };
    let sold = last_sold_minimums(state, std::slice::from_ref(&row)).await;
    let external = external_keys(state, grant.id, &[uuid]).await;
    let pricing = listing_pricing(state, uid, &[uuid]).await;
    Ok(json!({
        "confirmed": true,
        "listingId": id,
        "changed": differs || outcome.moved,
        // The group this update took the listing out of, else null.
        "leftPricingGroupId": outcome.left.map(|(id, _)| id),
        "listing": tool_listing(&row, &sold, &external, &pricing),
    }))
}

/// Take a listing off the market: Pokoin's own removed state (`inactive`,
/// quantity 0), the same write the seller UI's delete makes. Repeating the
/// call changes nothing.
async fn unlist(state: &DomainState, grant: &Grant, body: &Value) -> Result<Value, ApiError> {
    only_pokoin(body)?;
    let id = text_field(body, &["listingId"], 80);
    let uuid = listing_uuid(&id)?;
    let row = seller_listing_row(state, &grant.seller_uid, uuid).await?;
    if live::field(&row, "status", 20) == "inactive" {
        return Ok(json!({ "confirmed": true, "listingId": id, "changed": false }));
    }
    super::listings::update_listing(
        state,
        &seller_claims(grant),
        &uuid.to_string(),
        &json!({ "status": "inactive", "quantityAvailable": 0 }),
    )
    .await?;
    Ok(json!({ "confirmed": true, "listingId": id, "changed": true }))
}

/// A paid order as the flat sale lines an inventory tool records: the listing
/// it mapped (`externalId`) and the references it dedupes on.
pub fn sale_lines(order: &Value) -> Vec<Value> {
    let reference = live::first(order, &["code", "id"], 160);
    order["order_items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    json!({
                        "channel": "pokoin",
                        "externalId": item["listing_id"],
                        "quantity": item["quantity"],
                        "orderRef": reference,
                        "lineId": item["id"],
                        "occurredAt": order["paid_at"],
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The seller's event log after `cursor`. `orders_only` is the `sales` view:
/// each order event's `data` as an order, and the paid ones again as flat
/// `sales` lines.
async fn events(state: &DomainState, grant: &Grant, body: &Value, orders_only: bool) -> Result<Value, ApiError> {
    let cursor = match &body["cursor"] {
        Value::Number(n) => n.as_i64().unwrap_or(0),
        Value::String(text) => text.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    };
    let rows = sqlx::query(
        "select id, cause, body from public.seller_api_events where seller_uid = $1 and id > $2 \
         and ($3 = false or cause in ('order.create', 'order.destroy')) order by id limit 100",
    )
    .bind(&grant.seller_uid)
    .bind(cursor.max(0))
    .bind(orders_only)
    .fetch_all(state.write_db())
    .await
    .map_err(api::store_error)?;
    let mut next = cursor.max(0);
    let mut out = Vec::with_capacity(rows.len());
    let mut sales = Vec::new();
    for row in &rows {
        next = row.try_get::<i64, _>("id")?;
        let Ok(event) = serde_json::from_str::<Value>(&row.try_get::<String, _>("body")?) else {
            continue;
        };
        if orders_only {
            let mut order = event["data"].clone();
            let cancelled = row.try_get::<String, _>("cause")? == "order.destroy";
            order["cancelled"] = json!(cancelled);
            if !cancelled {
                sales.extend(sale_lines(&order));
            }
            out.push(order);
        } else {
            out.push(event);
        }
    }
    let mut page = json!({ "cursor": next.to_string(), "more": rows.len() == 100 });
    page[if orders_only { "orders" } else { "events" }] = json!(out);
    if orders_only {
        page["sales"] = json!(sales);
    }
    Ok(page)
}

async fn connector(state: &DomainState, headers: &HeaderMap, bytes: &Bytes, cardrails: bool) -> Result<Response, ApiError> {
    let grant = api::authenticate(state, headers).await?;
    if !api::connector_scope_ok(&grant.scope, cardrails) {
        if grant.scope == api::SCOPE_CHANNEL_TCGPLAYER {
            return Err(ApiError::forbidden("This token cannot change Pokoin stock.").with_code("channel_sync/wrong-scope"));
        }
        return Err(ApiError::forbidden("This token is not a Card Rails grant.").with_code("seller_api/wrong-scope"));
    }
    let body = parse_json_body(bytes)?;
    let out = match action_of(&body).as_str() {
        "connect" | "info" => connect(state, &grant).await?,
        "scan-settings" => scan_settings(state, &grant).await?,
        "pricing-groups" => pricing_groups(state, &grant).await?,
        "cm-undercut" => cm_undercut(state, &grant, &body).await?,
        "price-quote" => price_quote(state, &grant, &body).await?,
        "pricing-strategy-save" => pricing_strategy_write(state, &grant, &body, false).await?,
        "pricing-strategy-delete" => pricing_strategy_write(state, &grant, &body, true).await?,
        "locations" => json!({ "locations": locations(state, &grant.seller_uid).await? }),
        "webhook" => {
            let url = set_webhook(state, grant.id, &grant.seller_uid, &text_field(&body, &["url", "webhookUrl"], 600)).await?;
            json!({ "ok": true, "webhookUrl": url, "sharedSecret": grant.shared_secret()? })
        }
        "listings" => listings(state, &grant, &body).await?,
        "stock" => stock(state, &grant, &body).await?,
        "list" => list(state, &grant, &body).await?,
        "update" => update(state, &grant, &body).await?,
        "unlist" => unlist(state, &grant, &body).await?,
        "sold-prices" => sold_prices(state,&grant,&body).await?,
        "sales" => events(state, &grant, &body, true).await?,
        "events" => events(state, &grant, &body, false).await?,
        _ => return Err(ApiError::bad_request("Unknown action.").with_code("seller_api/unknown-action")),
    };
    Ok(private_json(out))
}

/// Every connector action (`connector` dispatches on these).
#[cfg(test)]
const ACTIONS: [&str; 18] = [
    "connect",
    "info",
    "scan-settings",
    "pricing-groups",
    "cm-undercut",
    "price-quote",
    "pricing-strategy-save",
    "pricing-strategy-delete",
    "locations",
    "webhook",
    "listings",
    "stock",
    "list",
    "update",
    "unlist",
    "sold-prices",
    "sales",
    "events",
];

/// The action a connector call names. Long enough for every action: at 20
/// characters `pricing-strategy-save` and `pricing-strategy-delete` were cut
/// and answered "Unknown action." (found by CardRails, 2026-11-05).
fn action_of(body: &Value) -> String {
    text_field(body, &["action"], 64)
}

/// `POST /api/cardrails/connector`
pub async fn cardrails_connector(State(state): State<DomainState>, headers: HeaderMap, bytes: Bytes) -> Result<Response, ApiError> {
    connector(&state, &headers, &bytes, true).await
}

/// `POST /api/seller-api/v1`
pub async fn seller_api_v1(State(state): State<DomainState>, headers: HeaderMap, bytes: Bytes) -> Result<Response, ApiError> {
    connector(&state, &headers, &bytes, false).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventory_keeps_prices_printing_and_flags_without_publishing_unpriced_stock() {
        let item=json!({"identity":{"publicId":"741592"},"quantity":1,"priceEurCents":19,
          "language":"IT","condition":"SP","printing":"Reverse Holo","firstEdition":true,
          "signed":true,"altered":true,"location":"box·3·41"});
        let body=listing_body(&item,"seller","IT").unwrap();
        assert_eq!(body["pricePkn"],38.0); assert_eq!(body["reverse"],true);
        assert_eq!(body["firstEdition"],true); assert_eq!(body["signed"],true);
        assert_eq!(body["altered"],true); assert_eq!(body["location"],"box·3·41");
        let mut item=item;item["priceEurCents"]=json!(0);assert!(listing_body(&item,"seller","IT").is_err());
        item["status"]=json!("paused");let body=listing_body(&item,"seller","IT").unwrap();
        assert_eq!(body["pricePkn"],0.0);assert_eq!(body["status"],"paused");assert_eq!(body["shippingAvailable"],false);
        item["priceEurCents"]=json!(-1);assert!(listing_body(&item,"seller","IT").is_err());
    }


    #[test]
    fn stock_patch_is_absolute_idempotent_and_revives_only_what_ran_out() {
        assert_eq!(stock_patch(3, "active", 3).unwrap(), None);
        assert_eq!(stock_patch(3, "active", 1).unwrap(), Some(json!({"quantityAvailable":1})));
        assert_eq!(stock_patch(3, "active", 0).unwrap(), Some(json!({"quantityAvailable":0})));
        assert_eq!(stock_patch(0, "sold_out", 2).unwrap(), Some(json!({"quantityAvailable":2,"status":"active"})));
        assert_eq!(stock_patch(0, "paused", 2).unwrap(), Some(json!({"quantityAvailable":2,"status":"active"})));
        // Paused by the seller with stock on it: the quantity moves, the pause stays.
        assert_eq!(stock_patch(4, "paused", 2).unwrap(), Some(json!({"quantityAvailable":2})));
        assert_eq!(stock_patch(0, "sold_out", 0).unwrap(), None);
        assert_eq!(stock_patch(1, "inactive", 1).unwrap_err().code.as_deref(), Some("listing_removed"));
    }

    #[test]
    fn blueprint_id_halves_the_card_id_from_either_json_shape() {
        assert_eq!(blueprint_id_of(&json!("798728")), Some(399364));
        assert_eq!(blueprint_id_of(&json!(633412)), Some(316706));
        assert_eq!(blueprint_id_of(&json!(null)), None);
        assert_eq!(blueprint_id_of(&json!("not-a-number")), None);
    }

    #[test]
    fn tool_listing_attaches_the_matching_last_sold_minimum_only() {
        let row = json!({
            "id": "l1", "card_id": "798728", "marketplace_game": "pokemon", "card_name": "Popplio",
            "set_name": "Pitch Black", "collector_number": "018/084", "condition": "NM", "language": "EN",
            "quantity_available": 1, "status": "active", "price_pkn": 38.0, "reverse": false,
            "first_edition": false, "foil_state": "standard", "location": "box·1", "updated_at": "2026-10-13T00:00:00Z",
        });
        let none: HashMap<String, String> = HashMap::new();
        // Exact facet match: picked up.
        let sold: HashMap<SoldVariantKey, i64> =
            HashMap::from([((399364, "NM".to_string(), "EN".to_string(), false, false), 1250)]);
        assert_eq!(tool_listing(&row, &sold, &none, &HashMap::new())["lastSoldMinEurCents"], 1250);
        // No row for this exact variant (e.g. only a reverse sold): omitted, not guessed.
        let other: HashMap<SoldVariantKey, i64> =
            HashMap::from([((399364, "NM".to_string(), "EN".to_string(), true, false), 1250)]);
        assert_eq!(tool_listing(&row, &other, &none, &HashMap::new())["lastSoldMinEurCents"], Value::Null);
        assert_eq!(tool_listing(&row, &HashMap::new(), &none, &HashMap::new())["lastSoldMinEurCents"], Value::Null);
    }

    #[test]
    fn tool_listing_names_the_external_key_and_the_flags() {
        let row = json!({
            "id": "l1", "card_id": "798728", "marketplace_game": "pokemon", "card_name": "Popplio",
            "set_name": "Pitch Black", "collector_number": "018/084", "condition": "NM", "language": "EN",
            "quantity_available": 1, "status": "active", "price_pkn": 38.0, "reverse": false,
            "first_edition": false, "signed": true, "altered": false,
            "foil_state": "standard", "location": "box·1", "updated_at": "2026-10-13T00:00:00Z",
        });
        let external: HashMap<String, String> = HashMap::from([("l1".to_string(), "cardrails:cr_9".to_string())]);
        let listing = tool_listing(&row, &HashMap::new(), &external, &HashMap::new());
        assert_eq!(listing["externalKey"], "cardrails:cr_9");
        assert_eq!(listing["signed"], true);
        assert_eq!(listing["altered"], false);
        // A row without the flag columns and without a key: booleans false, key null.
        let bare = json!({"id": "l2", "card_id": "1"});
        let listing = tool_listing(&bare, &HashMap::new(), &HashMap::new(), &HashMap::new());
        assert_eq!(listing["externalKey"], Value::Null);
        assert_eq!(listing["signed"], false);
        assert_eq!(listing["altered"], false);
    }

    #[test]
    fn tool_listing_says_which_group_prices_it() {
        let row = json!({"id": "l1", "card_id": "1", "price_pkn": 38.0});
        // In no group: every pricing field null, so the tool shows its own price.
        let listing = tool_listing(&row, &HashMap::new(), &HashMap::new(), &HashMap::new());
        assert_eq!(
            (listing["pricingGroupId"].clone(), listing["pricingGroupName"].clone(), listing["pricingStrategyId"].clone()),
            (Value::Null, Value::Null, Value::Null)
        );
        assert_eq!((listing["pricingStrategyName"].clone(), listing["pricingAutoDaily"].clone()), (Value::Null, json!(false)));
        let strategies = [json!({"id": "st_a", "name": "Undercut 5%"})];
        let group = json!({"id": "pg_1", "name": "Riftbound bulk", "strategyId": "st_a", "autoDaily": true});
        let pricing = HashMap::from([("l1".to_string(), pricing_view(&group, &strategies))]);
        let listing = tool_listing(&row, &HashMap::new(), &HashMap::new(), &pricing);
        assert_eq!(listing["pricingGroupId"], "pg_1");
        assert_eq!(listing["pricingGroupName"], "Riftbound bulk");
        assert_eq!(listing["pricingStrategyId"], "st_a");
        assert_eq!(listing["pricingStrategyName"], "Undercut 5%");
        assert_eq!(listing["pricingAutoDaily"], true);
        assert_eq!(listing["pricePkn"], 38.0, "the price is still the listing's own");
        // A deleted strategy: the group still prices nothing until it gets one.
        assert_eq!(pricing_view(&group, &[])["pricingStrategyName"], Value::Null);
    }

    #[test]
    fn update_takes_an_exact_pkn_price_over_euro_cents() {
        assert_eq!(update_patch(&json!({"pricePkn": 27})).unwrap()["pricePkn"], 27.0, "an odd PKN price stays exact");
        assert_eq!(update_patch(&json!({"pricePkn": 27, "priceEurCents": 13})).unwrap()["pricePkn"], 27.0, "pricePkn wins");
        assert_eq!(update_patch(&json!({"priceEurCents": 13})).unwrap()["pricePkn"], 26.0);
        assert_eq!(update_patch(&json!({"pricePkn": 0})).unwrap()["status"], "paused");
        assert!(update_patch(&json!({"pricePkn": -1})).is_err());
        assert!(update_patch(&json!({"pricePkn": "x"})).is_err());
    }

    #[test]
    fn a_listing_names_its_cardtrader_product_from_the_import_or_the_link() {
        let imported = json!({"id": "l1", "source_listing_id": "ct:456705610"});
        let links: HashMap<String, String> = HashMap::from([("l2".to_string(), "99".to_string())]);
        assert_eq!(
            listing_ct_product(&imported, &links).as_deref(),
            Some("456705610")
        );
        assert_eq!(
            listing_ct_product(&json!({"id": "l2", "source_listing_id": ""}), &links).as_deref(),
            Some("99")
        );
        assert_eq!(
            listing_ct_product(&json!({"id": "l3", "source_listing_id": "ct:abc"}), &links),
            None
        );
        assert_eq!(
            listing_ct_product(&json!({"id": "l3"}), &HashMap::new()),
            None
        );
        assert_eq!(
            item_ct_product(&json!({"ctProductId": 456705610})).as_deref(),
            Some("456705610")
        );
        assert_eq!(
            item_ct_product(&json!({"ctProductId": "456705610"})).as_deref(),
            Some("456705610")
        );
        assert_eq!(item_ct_product(&json!({"ctProductId": "0"})), None);
        assert_eq!(item_ct_product(&json!({"ctProductId": "12; drop"})), None);
        assert_eq!(item_ct_product(&json!({})), None);
        // `cardtraderProductId` is the alias; the canonical key wins when the
        // item carries both, and an empty one falls through to the alias.
        assert_eq!(
            item_ct_product(&json!({"cardtraderProductId": "777"})).as_deref(),
            Some("777")
        );
        assert_eq!(
            item_ct_product(&json!({"ctProductId":"888","cardtraderProductId":"777"})).as_deref(),
            Some("888")
        );
        assert_eq!(
            item_ct_product(&json!({"ctProductId":"","cardtraderProductId":"777"})).as_deref(),
            Some("777")
        );
        // Spaces are trimmed, and an id longer than 20 digits is not an id.
        assert_eq!(
            item_ct_product(&json!({"ctProductId": " 456705610 "})).as_deref(),
            Some("456705610")
        );
        assert_eq!(
            item_ct_product(&json!({"ctProductId":"123456789012345678901"})),
            None
        );
        let copy = json!({"identity":{"publicId":"806382"},"quantity":1,"priceEurCents":4793,"ctProductId":456705610});
        assert_eq!(
            listing_body(&copy, "s", "IT").unwrap()["sourceListingId"],
            "ct:456705610"
        );
        let scan = json!({"identity":{"publicId":"806382"},"quantity":1,"priceEurCents":4793});
        assert_eq!(
            listing_body(&scan, "s", "IT")
                .unwrap()
                .get("sourceListingId"),
            None
        );
    }

    #[test]
    fn update_patch_maps_present_fields_like_list_and_skips_absent_ones() {
        let full = json!({"priceEurCents":19,"condition":"sp","language":"it","printing":"Reverse Holo",
            "firstEdition":true,"signed":false,"altered":true,"location":"  box·3·41  "});
        let patch = update_patch(&full).unwrap();
        assert_eq!(patch["pricePkn"], 38.0);
        assert_eq!(patch["condition"], "SP");
        assert_eq!(patch["language"], "IT");
        assert_eq!(patch["reverse"], true);
        assert_eq!(patch["foilState"], "reverse");
        assert_eq!(patch["firstEdition"], true);
        assert_eq!(patch["signed"], false);
        assert_eq!(patch["altered"], true);
        assert_eq!(patch["location"], "box·3·41");
        // Absent fields are not in the patch at all.
        let only_price = update_patch(&json!({"priceEurCents":19})).unwrap();
        assert_eq!(only_price["pricePkn"], 38.0);
        assert!(only_price.get("condition").is_none() && only_price.get("status").is_none());
        // A printing alone moves reverse/foilState; first-edition printing sets the flag.
        let holo = update_patch(&json!({"printing":"Holo"})).unwrap();
        assert_eq!(holo["foilState"], "holo");
        assert_eq!(holo["reverse"], false);
        // A Card Rails "foil" (Riftbound, Magic) stays foil, never standard.
        assert_eq!(update_patch(&json!({"printing":"Foil"})).unwrap()["foilState"], "foil");
        let first = update_patch(&json!({"printing":"First Edition"})).unwrap();
        assert_eq!(first["firstEdition"], true);
        assert!(first.get("foilState").is_some());
        // null is as good as absent.
        let nulled = update_patch(&json!({"condition":null,"signed":true})).unwrap();
        assert!(nulled.get("condition").is_none());
        assert_eq!(nulled["signed"], true);
        // Locations cut at 64 characters, like `list`.
        let long = update_patch(&json!({"location":"x".repeat(80)})).unwrap();
        assert_eq!(long["location"], "x".repeat(64));
    }

    #[test]
    fn pricing_a_listing_paused_for_no_price_puts_it_on_sale() {
        // The 2026-10-20 Card Rails Vendetta rows: paused at 0, then priced.
        let unpriced = json!({"status": "paused", "price_pkn": "0", "quantity_available": 1});
        let mut patch = update_patch(&json!({"priceEurCents": 120})).unwrap();
        activate_priced(&unpriced, &mut patch);
        assert_eq!(patch, json!({"pricePkn": 240.0, "status": "active"}));
        assert!(patch_differs(&unpriced, &patch));
        // Repeating it on the row it produced changes nothing (idempotent).
        let live = json!({"status": "active", "price_pkn": "240", "quantity_available": 1});
        let mut again = update_patch(&json!({"priceEurCents": 120})).unwrap();
        activate_priced(&live, &mut again);
        assert!(!patch_differs(&live, &again));
        // The seller's own pause with a price on it is kept.
        let held = json!({"status": "paused", "price_pkn": "500", "quantity_available": 1});
        let mut patch = update_patch(&json!({"priceEurCents": 300})).unwrap();
        activate_priced(&held, &mut patch);
        assert_eq!(patch.get("status"), None);
        // Still unpriced, no stock, or another field only: stays paused.
        for (row, item) in [
            (&unpriced, json!({"priceEurCents": 0})),
            (&json!({"status": "paused", "price_pkn": 0, "quantity_available": 0}), json!({"priceEurCents": 120})),
            (&unpriced, json!({"condition": "NM"})),
        ] {
            let mut patch = update_patch(&item).unwrap();
            activate_priced(row, &mut patch);
            assert_ne!(patch.get("status"), Some(&json!("active")), "{item}");
        }
    }

    #[test]
    fn quotes_price_every_game_from_the_store_by_the_listing_facets() {
        let row = |game: &str, card_id: i64, language: &str, condition: &str, foil: bool, pkn: f64, basis: Basis| {
            (game.to_string(), FacetPrice {
                card_id, language: language.into(), condition: condition.into(), foil,
                first_edition: false, min_pkn: pkn, offers: 1, basis,
            })
        };
        let rows = vec![
            row("riftbound", 801106, "EN", "NM", false, 240.0, Basis::Zero),
            row("riftbound", 801106, "EN", "SP", false, 180.0, Basis::Zero),
            row("riftbound", 801106, "EN", "NM", true, 1200.0, Basis::Zero),
            row("pokemon", 633380, "IT", "NM", false, 64.0, Basis::Pro),
            row("pokemon", 633380, "IT", "NM", true, 590.0, Basis::Pro),
            row("pokemon", 42, "EN", "NM", false, 10.0, Basis::Pro),
            row("magic", 42, "EN", "NM", false, 20.0, Basis::Zero),
        ];
        let item = |card: i64, condition: &str, language: &str, printing: &str| {
            json!({"id": "i", "identity": {"publicId": card.to_string()}, "condition": condition,
                   "language": language, "printing": printing, "firstEdition": false})
        };
        // Card Rails sends no game: the card id names it.
        assert_eq!(facet_quote(&rows, "", &item(801106, "NM", "EN", "Standard"), None), Some(110), "€1.20 Zero ask nets €1.0975");
        assert_eq!(facet_quote(&rows, "", &item(801106, "MP", "EN", "Standard"), None), Some(82), "SP or better prices MP: €0.90 nets €0.8231");
        assert_eq!(facet_quote(&rows, "", &item(801106, "NM", "EN", "Foil"), None), Some(549));
        assert_eq!(facet_quote(&rows, "", &item(801106, "NM", "IT", "Standard"), None), None);
        assert_eq!(facet_quote(&rows, "", &item(633380, "NM", "IT", "Standard"), None), Some(30), "€0.32 pro ask, direct 5 %: min 1 c + VAT");
        assert_eq!(facet_quote(&rows, "", &item(633380, "NM", "IT", "Reverse Holo"), None), Some(277));
        assert_eq!(facet_quote(&rows, "", &item(633380, "NM", "IT", "Holo"), None), Some(30), "Pokémon holo is not a facet");
        assert_eq!(facet_quote(&rows, "", &item(633380, "SP", "IT", "Standard"), None), None, "pro floor is exact");
        // Two games hold the id: only the named game prices it.
        assert_eq!(facet_quote(&rows, "", &item(42, "NM", "EN", "Standard"), None), None);
        assert_eq!(facet_quote(&rows, "magic", &item(42, "NM", "EN", "Standard"), None), Some(9));
        assert_eq!(facet_quote(&rows, "", &item(7, "NM", "EN", "Standard"), None), None);
        let mut signed = item(801106, "NM", "EN", "Standard");
        signed["signed"] = json!(true);
        assert_eq!(facet_quote(&rows, "", &signed, None), None, "a signed copy has no CardTrader comp");
        // A direct seller nets 5 %: the €1.20 Zero ask nets €1.1268 for them.
        assert_eq!(facet_quote(&rows, "", &item(801106, "NM", "EN", "Standard"), Some(pokoin_external::ct_fees::Channel::Direct)), Some(113));
    }

    #[test]
    fn update_patch_pauses_unpriced_instead_of_sending_a_price() {
        let patch = update_patch(&json!({"priceEurCents":0})).unwrap();
        assert_eq!(patch["status"], "paused");
        assert!(patch.get("pricePkn").is_none());
        assert_eq!(update_patch(&json!({"priceEurCents":-1})).unwrap()["status"], "paused");
        assert!(update_patch(&json!({"priceEurCents":"oops"})).is_err());
        // A real price never flips the status by itself.
        let patch = update_patch(&json!({"priceEurCents":250})).unwrap();
        assert_eq!(patch["pricePkn"], 500.0);
        assert!(patch.get("status").is_none());
    }

    #[test]
    fn patch_differs_only_when_a_present_field_moves() {
        let row = json!({
            "price_pkn": 38.0, "condition": "NM", "language": "EN", "reverse": false,
            "first_edition": false, "signed": false, "altered": false,
            "foil_state": "standard", "location": "box·1", "status": "active",
        });
        assert!(!patch_differs(&row, &update_patch(&json!({"priceEurCents":19})).unwrap()));
        assert!(patch_differs(&row, &update_patch(&json!({"priceEurCents":20})).unwrap()));
        // Same condition, spelled loosely: the patch normalizes to what is stored.
        assert!(!patch_differs(&row, &update_patch(&json!({"condition":"nm"})).unwrap()));
        assert!(patch_differs(&row, &update_patch(&json!({"condition":"PL"})).unwrap()));
        assert!(!patch_differs(&row, &update_patch(&json!({"signed":false})).unwrap()));
        assert!(patch_differs(&row, &update_patch(&json!({"signed":true})).unwrap()));
        assert!(!patch_differs(&row, &json!({})));
        assert!(!patch_differs(&row, &json!({"status":"active"})));
        assert!(patch_differs(&row, &json!({"status":"paused"})));
    }

    #[test]
    fn listing_body_maps_a_card_rails_item() {
        let item = json!({"id":"cr_1","identity":{"game":"pokemon","name":"Espurr","setName":"BREAKpoint","number":"059/122","art":"https://cdn.pokoin.com/espurr.jpg","publicId":"220962"},"language":"en","condition":"nm","finish":"reverse","quantity":3,"price":12.5,"currency":"EUR","location":"BIN-07"});
        let body = listing_body(&item, "alice", "IT").unwrap();
        assert_eq!(body["cardId"], "220962");
        assert_eq!(body["cardName"], "Espurr");
        assert_eq!(body["setName"], "BREAKpoint");
        assert_eq!(body["collectorNumber"], "059/122");
        assert_eq!(body["cardImageUrl"], "https://cdn.pokoin.com/espurr.jpg");
        // 200 PKN per euro.
        assert_eq!(body["pricePkn"], 2500.0);
        assert_eq!(body["quantityAvailable"], 3);
        assert_eq!(body["condition"], "NM");
        assert_eq!(body["language"], "EN");
        assert_eq!(body["reverse"], true);
        assert_eq!(body["firstEdition"], false);
        assert_eq!(body["sellerCountry"], "IT");
        assert_eq!(body["location"], "BIN-07");
        assert_eq!(body["targets"], json!({"pokoin":true,"cardtrader":false}));
        assert_eq!(body["marketplaceGame"], "pokemon");
        let foil = listing_body(&json!({"identity": {"publicId": "801312"}, "pricePkn": 26, "quantity": 1, "finish": "foil"}), "s", "IT").unwrap();
        assert_eq!(foil["foilState"], "foil");
    }

    #[test]
    fn listing_body_refuses_unmapped_cards_and_foreign_currencies() {
        let unmapped = json!({"identity":{"name":"Espurr"},"quantity":1,"price":1});
        assert_eq!(listing_body(&unmapped, "a", "IT").unwrap_err().code.as_deref(), Some("card_unmapped"));
        let usd = json!({"identity":{"publicId":"1"},"quantity":1,"price":1,"currency":"USD"});
        assert_eq!(listing_body(&usd, "a", "IT").unwrap_err().code.as_deref(), Some("currency_unsupported"));
        let free = json!({"identity":{"publicId":"1"},"quantity":1,"price":0});
        assert!(listing_body(&free, "a", "IT").is_err());
        let pkn = json!({"identity":{"publicId":"1"},"quantity":1,"pricePkn":400,"currency":"USD"});
        assert_eq!(listing_body(&pkn, "a", "IT").unwrap()["pricePkn"], 400.0);
    }

    #[test]
    fn sale_lines_name_the_listing_and_the_dedupe_references() {
        let order = json!({"id":"o1","code":"o1","paid_at":"2026-10-11T00:00:00Z","order_items":[
            {"id":"o1:l1:0","listing_id":"l1","quantity":2},{"id":"o1:l2:1","listing_id":"l2","quantity":1}]});
        assert_eq!(sale_lines(&order), vec![
            json!({"channel":"pokoin","externalId":"l1","quantity":2,"orderRef":"o1","lineId":"o1:l1:0","occurredAt":"2026-10-11T00:00:00Z"}),
            json!({"channel":"pokoin","externalId":"l2","quantity":1,"orderRef":"o1","lineId":"o1:l2:1","occurredAt":"2026-10-11T00:00:00Z"}),
        ]);
        assert!(sale_lines(&json!({"id":"o1","state":"canceled"})).is_empty());
    }

    #[test]
    fn only_the_pokoin_channel_is_writable() {
        assert!(only_pokoin(&json!({})).is_ok());
        assert!(only_pokoin(&json!({"channel":"pokoin"})).is_ok());
        assert_eq!(only_pokoin(&json!({"channel":"cardmarket"})).unwrap_err().code.as_deref(), Some("cardmarket_unlinked"));
        assert!(only_pokoin(&json!({"channel":"ebay"})).is_err());
    }
}

/// Page size for `listings`: absent, null or non-numeric means the documented default of 200.
fn listings_limit(value: &Value) -> i64 {
    if value.is_null() { return 200; }
    let limit = live::number(value);
    if limit.is_finite() && limit > 0.0 { (limit as i64).clamp(1, 500) } else { 200 }
}

#[cfg(test)]
mod listings_limit_tests {
    use super::*;
    #[test]
    fn a_missing_limit_pages_two_hundred_listings() {
        assert_eq!(listings_limit(&Value::Null), 200);
        assert_eq!(listings_limit(&json!("x")), 200);
        assert_eq!(listings_limit(&json!(0)), 200);
        assert_eq!(listings_limit(&json!(50)), 50);
        assert_eq!(listings_limit(&json!(9999)), 500);
    }
}

#[cfg(test)]
mod pricing_tests {
    use super::*;
    use crate::handlers::pricer::BatchPricing;

    #[test]
    fn every_action_name_reaches_the_dispatch_whole() {
        for name in ACTIONS {
            assert_eq!(action_of(&json!({ "action": name })), name, "{name} must not be cut");
        }
        assert_eq!(action_of(&json!({"action": "pricing-strategy-save"})), "pricing-strategy-save");
        assert_eq!(action_of(&json!({"action": "pricing-strategy-delete"})), "pricing-strategy-delete");
        // Every dispatched name is listed (so the test above covers it).
        let source = include_str!("seller_api.rs");
        let dispatch = source.split("let out = match action_of(&body).as_str() {").nth(1).unwrap().split("_ => return Err").next().unwrap();
        for arm in dispatch.lines().filter_map(|line| line.trim().strip_prefix('"')) {
            for name in arm.split(" | ").map(|part| part.trim_matches(|c| c == '"' || c == ' ')) {
                let name = name.split('"').next().unwrap();
                assert!(ACTIONS.contains(&name), "{name} is dispatched but not in ACTIONS");
            }
        }
    }

    #[test]
    fn a_list_call_names_its_pricing_per_item_or_per_batch() {
        assert_eq!(list_pricing(&json!({"item": {}})), BatchPricing::None);
        assert_eq!(list_pricing(&json!({"item": {}, "pricingGroupId": "pg_batch"})), BatchPricing::Group("pg_batch".into()));
        assert_eq!(
            list_pricing(&json!({"item": {"pricingStrategyId": "st_row"}, "pricingGroupId": "pg_batch"})),
            BatchPricing::Strategy("st_row".into()),
            "the row's own choice wins over the batch default"
        );
    }

    #[test]
    fn scan_settings_carry_the_batch_pricing() {
        let mut defaults = pokoin_external::scan_connect::default_batch_defaults();
        assert_eq!(cardrails_settings(&defaults)["pricingGroupId"], Value::Null);
        defaults["pricingGroupId"] = json!(" pg_1 ");
        defaults["pricingStrategyId"] = json!("");
        let settings = cardrails_settings(&defaults);
        assert_eq!((settings["pricingGroupId"].clone(), settings["pricingStrategyId"].clone()), (json!("pg_1"), Value::Null));
    }

    #[test]
    fn a_quote_row_reads_like_a_listed_item() {
        let item = json!({"itemId": "q-uuid", "identity": {"publicId": "220962", "game": "Riftbound"},
                          "condition": "sp", "language": "it", "printing": "Reverse Holo", "firstEdition": true, "priceEurCents": 999});
        let row = quote_row(&item, 3).unwrap();
        assert_eq!((row["id"].clone(), row["card_id"].clone(), row["marketplace_game"].clone()), (json!("q3"), json!("220962"), json!("riftbound")));
        assert_eq!((row["condition"].clone(), row["language"].clone(), row["reverse"].clone(), row["first_edition"].clone()), (json!("SP"), json!("IT"), json!(true), json!(true)));
        assert_eq!(row["status"], "paused", "a quote never reads the tool's own price");
        assert!(quote_row(&json!({"itemId": "x", "identity": {}}), 0).is_none(), "no Pokoin card id: card_unmapped");
        assert_eq!(quote_row(&json!({"identity": {"publicId": "1"}, "game": "lorcana"}), 0).unwrap()["marketplace_game"], "lorcana");
    }

    #[test]
    fn a_quote_shows_the_ask_of_the_offer_the_toggles_picked() {
        let comp = json!({"ctMatchedGrossPkn": 28, "ctMatch": {"CLFE": {"grossPkn": 28, "pkn": 25.56}, "L": {"grossPkn": 18, "pkn": 16.38}}});
        let language_only = json!({"source": "cardtrader", "basis": "offers", "match": {"condition": false, "language": true, "finish": false, "firstEdition": false}});
        assert_eq!(quote_ask(&comp, &language_only), Some(18.0));
        assert_eq!(quote_ask(&comp, &json!({"source": "cardtrader"})), Some(28.0));
        assert_eq!(quote_ask(&json!({"ctMatchedGrossPkn": 28}), &json!({})), Some(28.0), "before ctMatch: the exact copy");
        assert_eq!(quote_ask(&comp, &json!({"basis": "sold"})), None);
        assert_eq!(quote_ask(&comp, &json!({"source": "pokoin"})), None);
    }

    #[test]
    fn the_pricing_picker_names_each_groups_strategy() {
        let strategies = [json!({"id": "st_a", "name": "Match CardTrader", "source": "cardtrader", "action": "match", "rounding": "integer", "minPkn": 1})];
        let groups = [
            json!({"id": "pg_1", "name": "Vintage", "strategyId": "st_a", "autoDaily": true, "listingCount": 12}),
            json!({"id": "pg_2", "name": "Orphan", "strategyId": "st_gone", "autoDaily": false, "listingCount": 0}),
        ];
        let view = pricing_groups_view(&groups, &strategies);
        assert_eq!(view["groups"][0]["strategyName"], "Match CardTrader");
        assert_eq!(view["groups"][0]["summary"], "CardTrader · all exact · net of CardTrader fees · match · whole PKN · min 1 PKN");
        assert_eq!(view["groups"][1]["strategyName"], Value::Null);
        assert_eq!(view["strategies"][0]["id"], "st_a");
    }
}

#[cfg(test)]
mod cm_undercut_tests {
    use super::*;
    use axum::http::StatusCode;

    /// The `sources.cardmarketoffers` block of a comp the offers feed answered.
    fn offers(private: Value, pro: Value) -> Value {
        json!({ "sources": { "cardmarketoffers": { "asOf": "2026-11-10", "private": private, "pro": pro } },
                "sourceStatus": { "cardmarketoffers": "available" } })
    }

    /// One scanned floor: EUR cents × 2 PKN, with the facet it was read at.
    fn entry(gross_pkn: f64) -> Value {
        json!({ "eur": gross_pkn / 200.0, "grossPkn": gross_pkn, "pkn": gross_pkn, "offers": 41,
                "countsComplete": false, "condition": "NM", "language": "IT", "finish": "Y", "firstEdition": "N" })
    }

    #[test]
    fn the_row_picker_is_exactly_one_of_items_group_or_listings() {
        let wrong = [
            json!({}),
            json!({"pricingGroupId": "  "}),
            json!({"items": [{}], "listings": true}),
            json!({"items": [{}], "pricingGroupId": "pg_1"}),
            json!({"pricingGroupId": "pg_1", "listings": true}),
            json!({"items": []}),
            json!({"items": vec![json!({}); 2_001]}),
            json!({"items": {}}),
        ];
        for body in wrong {
            assert_eq!(
                cm_mode(&body).unwrap_err().status,
                StatusCode::BAD_REQUEST,
                "{body}"
            );
        }
        assert_eq!(
            cm_mode(&json!({"items": vec![json!({}); 2_000]})).unwrap(),
            CmMode::Items,
            "2000 is the most a call may carry"
        );
        assert_eq!(
            cm_mode(&json!({"pricingGroupId": " pg_1 "})).unwrap(),
            CmMode::Group("pg_1".into())
        );
        assert_eq!(
            cm_mode(&json!({"listings": true})).unwrap(),
            CmMode::Listings
        );
        assert_eq!(
            cm_mode(&json!({"listings": false, "items": [{}]})).unwrap(),
            CmMode::Items,
            "only a true listings flag picks rows"
        );
    }

    #[test]
    fn items_page_by_offset_and_listings_by_cursor() {
        assert_eq!(cm_item_page(&json!({}), 2_000), (0, 200, Some(200)));
        assert_eq!(
            cm_item_page(&json!({"offset": 1_800}), 2_000),
            (1_800, 2_000, None)
        );
        assert_eq!(
            cm_item_page(&json!({"offset": 2_001}), 2_000),
            (2_000, 2_000, None),
            "past the end answers nothing"
        );
        assert_eq!(
            cm_item_page(&json!({"offset": 10, "limit": 5}), 12),
            (10, 12, None)
        );
        assert_eq!(cm_limit(&json!({})), 200);
        assert_eq!(cm_limit(&json!({"limit": 0})), 1);
        assert_eq!(cm_limit(&json!({"limit": -2})), 1);
        assert_eq!(cm_limit(&json!({"limit": 501})), 500);
        assert_eq!(
            cm_cursor(&[json!({"id": "l1"}), json!({"id": "l2"})], 2),
            json!("l2"),
            "a full page hands back its last id"
        );
        assert_eq!(
            cm_cursor(&[json!({"id": "l1"})], 2),
            Value::Null,
            "a short page is the end"
        );
        assert_eq!(cm_cursor(&[], 2), Value::Null);
    }

    #[test]
    fn a_side_is_one_cent_under_the_cheapest_offer_of_its_facet() {
        let side = cm_side(&entry(20.0));
        assert_eq!(
            (
                side["minEurCents"].clone(),
                side["undercutEurCents"].clone()
            ),
            (json!(10), json!(9))
        );
        assert_eq!(side["undercutPkn"], 18);
        assert_eq!(
            (side["offers"].clone(), side["countsComplete"].clone()),
            (json!(41), json!(false))
        );
        assert_eq!(
            side["facet"],
            json!({"condition": "NM", "language": "IT", "finish": "Y", "firstEdition": "N"})
        );
        assert_eq!(
            cm_side(&entry(2.0)),
            Value::Null,
            "a 1-cent minimum would undercut to 0"
        );
        assert_eq!(
            cm_side(&entry(0.0)),
            Value::Null,
            "an offer of nothing is no offer"
        );
        assert_eq!(
            cm_side(&Value::Null),
            Value::Null,
            "this key was never scanned"
        );
    }

    #[test]
    fn a_row_names_its_facets_and_each_status_explains_the_nulls() {
        let input = json!({"itemId": "r1", "cardId": "200", "condition": "nm", "language": "it",
                           "printing": "Reverse Holo", "firstEdition": false, "quantity": 3});
        let row = quote_row(&input, 0).unwrap();
        let priced = cm_response_row(
            &input,
            Some(&row),
            Some(&offers(
                json!({"CLFE": entry(20.0)}),
                json!({"CLFE": entry(40.0)}),
            )),
            Match::EXACT,
            false,
        );
        assert_eq!(priced["status"], "priced");
        assert_eq!(
            (priced["itemId"].clone(), priced["listingId"].clone()),
            (json!("r1"), Value::Null)
        );
        assert_eq!(
            (
                priced["game"].clone(),
                priced["condition"].clone(),
                priced["language"].clone()
            ),
            (json!("pokemon"), json!("NM"), json!("IT"))
        );
        assert_eq!(
            (priced["finish"].clone(), priced["firstEdition"].clone()),
            (json!("Y"), json!("N"))
        );
        assert_eq!(
            (priced["key"].clone(), priced["quantity"].clone()),
            (json!("CLFE"), json!(3))
        );
        assert_eq!(
            (
                priced["private"]["undercutEurCents"].clone(),
                priced["pro"]["undercutEurCents"].clone()
            ),
            (json!(9), json!(19))
        );
        let one_sided = cm_response_row(
            &input,
            Some(&row),
            Some(&offers(json!({"CLFE": entry(20.0)}), json!({}))),
            Match::EXACT,
            false,
        );
        assert_eq!(
            (one_sided["status"].clone(), one_sided["pro"].clone()),
            (json!("priced"), Value::Null),
            "one seller type is enough"
        );
        assert_eq!(
            cm_response_row(
                &input,
                Some(&row),
                Some(&offers(json!({}), json!({}))),
                Match::EXACT,
                false
            )["status"],
            "no_offers"
        );
        let mut unread = offers(json!({}), json!({}));
        unread["sourceStatus"]["cardmarketoffers"] = json!("unavailable");
        assert_eq!(
            cm_response_row(&input, Some(&row), Some(&unread), Match::EXACT, false)["status"],
            "unavailable"
        );
        assert_eq!(
            cm_response_row(&input, Some(&row), None, Match::EXACT, false)["status"],
            "card_unmapped",
            "no comp for the row"
        );
        let unmapped = json!({"itemId": "r2", "identity": {}});
        assert!(
            quote_row(&unmapped, 1).is_none(),
            "an item with no Pokoin card id has no row"
        );
        let answer = cm_response_row(&unmapped, None, None, Match::EXACT, false);
        assert_eq!(
            (answer["status"].clone(), answer["cardId"].clone()),
            (json!("card_unmapped"), Value::Null)
        );
    }

    #[test]
    fn a_one_of_a_kind_copy_reads_the_any_key_and_a_listing_its_own_quantity() {
        let input = json!({"itemId": "r3", "cardId": "201", "condition": "NM", "language": "EN", "signed": true});
        let row = quote_row(&input, 0).unwrap();
        let comp = offers(json!({"": entry(60.0)}), json!({}));
        let answer = cm_response_row(&input, Some(&row), Some(&comp), Match::EXACT, false);
        assert_eq!(
            (answer["key"].clone(), answer["status"].clone()),
            (json!(""), json!("priced")),
            "a signed copy is no scanned facet's copy"
        );
        assert_eq!(answer["private"]["undercutEurCents"], 29);
        let listing = json!({"id": "l1", "card_id": "202", "condition": "NM", "language": "EN", "quantity_available": 2});
        let answer = cm_response_row(&listing, Some(&listing), Some(&comp), Match::EXACT, true);
        assert_eq!(
            (
                answer["listingId"].clone(),
                answer["itemId"].clone(),
                answer["quantity"].clone()
            ),
            (json!("l1"), Value::Null, json!(2))
        );
        let unknown = json!({"id": "l2", "card_id": "203", "condition": "NM", "language": "EN"});
        assert_eq!(
            cm_response_row(&unknown, Some(&unknown), Some(&comp), Match::EXACT, true)["quantity"],
            1,
            "a missing quantity is one"
        );
    }

    #[test]
    fn the_totals_weight_each_side_by_the_rows_quantity_over_the_page() {
        let input = json!({"itemId": "r1", "cardId": "200", "condition": "NM", "language": "IT", "quantity": 3});
        let row = quote_row(&input, 0).unwrap();
        let priced = cm_response_row(
            &input,
            Some(&row),
            Some(&offers(
                json!({"CLFE": entry(20.0)}),
                json!({"CLFE": entry(40.0)}),
            )),
            Match::EXACT,
            false,
        );
        let missing = cm_response_row(
            &json!({"itemId": "r2", "identity": {}}),
            None,
            None,
            Match::EXACT,
            false,
        );
        let totals = cm_totals(&[priced, missing]);
        assert_eq!(
            totals["private"],
            json!({"eurCents": 27, "pkn": 54, "priced": 1, "missing": 1})
        );
        assert_eq!(
            totals["pro"],
            json!({"eurCents": 57, "pkn": 114, "priced": 1, "missing": 1})
        );
    }
}
