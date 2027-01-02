//! Seller API: grant management for the signed-in seller, and the connector
//! an inventory tool calls with its grant.
//!
//! `GET|POST /api/seller-api-grants` — Firebase sign-in. List, create, revoke,
//! set a webhook URL, send a test webhook, remove what one token created.
//!
//! `POST /api/cardrails/connector` and `POST /api/seller-api/v1` — `Bearer
//! pkn_…`. One body `{ action, … }`: `connect`, `locations`, `webhook`,
//! `listings`, `stock`, `list`, `update`, `unlist`, `sales`, `events`. The
//! Card Rails path only accepts a `cardrails:stock` grant; the generic path
//! accepts any grant.
use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};
use sqlx::PgPool;
use sqlx::Row;

use super::{bool_field, parse_json_body, private_json, text_field};
use crate::domain::money::PKN_PER_EUR_CENT;
use crate::error::ApiError;
use crate::listing_live as live;
use crate::seller_api::{self as api, Grant};
use crate::state::{AuthedUser, DomainState};
use pokoin_external::facet_store::{self, Basis, FacetPrice};
use pokoin_external::price_check::{condition_key, Match, PriceItem};

const GRANT_COLUMNS: &str = "id, client, label, scope, token_prefix, webhook_url, created_at, \
    last_used_at, batch_delivery, expires_at";

/// Listings this token created and that are still on the shelf: rows of the
/// seller's own default source with no external listing id, bound to the grant
/// by a `created` key (166). A `matched` key pointed at a copy that was already
/// there, so revoking the token must not remove it.
const CREATED_LISTINGS_SQL: &str = "(select count(*)::bigint from public.seller_api_listing_keys k \
   join public.marketplace_user_listings l on l.id = k.listing_id \
  where k.grant_id = g.id and k.binding = 'created' \
    and l.source = 'pokoin_user_listing' and coalesce(l.source_listing_id, '') = '' \
    and l.status in ('active', 'paused'))";

/// The same rows, taken off the shelf. Softly: Pokoin keeps the history, and an
/// import (`cardtrader_seller_import`), a Scan Desk batch, or a copy CardTrader
/// knows (`ct:` id) never matches this predicate.
const UNLIST_CREATED_SQL: &str = "update public.marketplace_user_listings \
    set status = 'inactive', quantity_available = 0, updated_at = now() \
  where seller_uid = $1 and source = 'pokoin_user_listing' and coalesce(source_listing_id, '') = '' \
    and status in ('active', 'paused') \
    and exists (select 1 from public.seller_api_listing_keys k \
                 where k.grant_id = $2 and k.listing_id = marketplace_user_listings.id and k.binding = 'created')";

fn grant_json(row: &sqlx::postgres::PgRow) -> Result<Value, sqlx::Error> {
    let stamp = |column: &str| -> Value {
        row.try_get::<Option<chrono::DateTime<chrono::Utc>>, _>(column)
            .ok()
            .flatten()
            .map(|at| json!(at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)))
            .unwrap_or(Value::Null)
    };
    let scope = row.try_get::<String, _>("scope")?;
    Ok(json!({
        "id": row.try_get::<uuid::Uuid, _>("id")?.to_string(),
        "client": row.try_get::<String, _>("client")?,
        "label": row.try_get::<String, _>("label")?,
        "scope": scope,
        "tokenPrefix": row.try_get::<String, _>("token_prefix")?,
        "webhookUrl": row.try_get::<String, _>("webhook_url")?,
        "createdAt": stamp("created_at"),
        "lastUsedAt": stamp("last_used_at"),
        "createdListingCount": row.try_get::<Option<i64>, _>("created_listings").ok().flatten().unwrap_or(0),
        // What the push worker sends to this grant: 100 events a batch when set (2.3).
        "batchDelivery": row.try_get::<bool, _>("batch_delivery").unwrap_or(false),
        // A tool's own two words, and the day it stops: a person revokes it here, so they are the
        // ones who have to be able to tell a token that ended from one that was never used.
        "access": match api::tool_access(&scope) {
            Some(access) => json!(access),
            None => Value::Null,
        },
        "expiresAt": stamp("expires_at"),
    }))
}

async fn list_grants(state: &DomainState, uid: &str) -> Result<Vec<Value>, ApiError> {
    let rows = sqlx::query(&format!(
        "select {GRANT_COLUMNS}, {CREATED_LISTINGS_SQL} as created_listings \
         from public.seller_api_grants g where g.seller_uid = $1 and g.revoked_at is null order by g.created_at"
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
    // Batching is the tool's choice and it is asked for: absent, `false`, or a value
    // that is neither, all leave the grant on the single-event push it had before.
    let batch = bool_field(body, "batch").unwrap_or(false);
    // The limit and the insert are one statement: two tabs cannot both pass it.
    Ok(api::issue_grant(state, uid, &client, &label, batch)
        .await?
        .public_json())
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

/// Remove from the shelf only what this token created (`UNLIST_CREATED_SQL`).
/// An active or a revoked token both answer: revoking it and then clearing the
/// copies it left behind is the normal order.
async fn unlist_created(state: &DomainState, uid: &str, body: &Value) -> Result<Value, ApiError> {
    let id = grant_id(body)?;
    let mut tx = state.write_db().begin().await.map_err(api::store_error)?;
    let owned = sqlx::query_scalar::<_, i64>(
        "select count(*)::bigint from public.seller_api_grants where id = $1 and seller_uid = $2",
    )
    .bind(id)
    .bind(uid)
    .fetch_one(&mut *tx)
    .await
    .map_err(api::store_error)?;
    if owned == 0 {
        return Err(ApiError::not_found("Token not found."));
    }
    // The cards first, while the rows still describe themselves: the write drops
    // them from the market, and each card's caches must be dropped by game and
    // card id.
    let rows = sqlx::query(
        "select distinct l.marketplace_game as game, l.card_id as card_id from public.marketplace_user_listings l \
          where l.seller_uid = $1 and l.source = 'pokoin_user_listing' and coalesce(l.source_listing_id, '') = '' \
            and l.status in ('active', 'paused') \
            and exists (select 1 from public.seller_api_listing_keys k \
                         where k.grant_id = $2 and k.listing_id = l.id and k.binding = 'created')",
    )
    .bind(uid)
    .bind(id)
    .fetch_all(&mut *tx)
    .await
    .map_err(api::store_error)?;
    let unlisted = sqlx::query(UNLIST_CREATED_SQL)
        .bind(uid)
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(api::store_error)?
        .rows_affected();
    tx.commit().await.map_err(api::store_error)?;
    // The seller's own book stamps itself on `updated_at`, so it is stale
    // already; the market and search caches need each card dropped.
    for row in &rows {
        let card = row.try_get::<Option<String>, _>("card_id").ok().flatten().unwrap_or_default();
        if card.is_empty() {
            continue;
        }
        let game = row
            .try_get::<Option<String>, _>("game")
            .ok()
            .flatten()
            .unwrap_or_default();
        crate::listing_sync::invalidate(
            state,
            if game.is_empty() { "pokemon" } else { &game },
            &card,
            uid,
        )
        .await;
    }
    Ok(json!({ "ok": true, "unlisted": unlisted }))
}

/// The webhook URL of a grant and whether it is pushed in batches (2.3). Both answers
/// report what the grant now has set, so a tool that asks once knows how it will be sent:
/// the URL it stored and `batchDelivery`. `batch` arrives only when the tool wants to
/// change it — absent, it is `None` and the grant keeps the choice it was created with.
#[allow(clippy::result_large_err)]
async fn set_webhook(
    state: &DomainState,
    grant: uuid::Uuid,
    uid: &str,
    raw: &str,
    batch: Option<bool>,
) -> Result<(String, bool), ApiError> {
    let url = api::clean_webhook_url(raw)?;
    let row = sqlx::query(
        "update public.seller_api_grants set webhook_url = $3, \
         batch_delivery = coalesce($4, batch_delivery) \
         where id = $1 and seller_uid = $2 and revoked_at is null \
         returning batch_delivery",
    )
    .bind(grant)
    .bind(uid)
    .bind(&url)
    .bind(batch)
    .fetch_optional(state.write_db())
    .await
    .map_err(api::store_error)?
    .ok_or_else(|| ApiError::not_found("Token not found."))?;
    let batch = row
        .try_get::<bool, _>("batch_delivery")
        .map_err(api::store_error)?;
    Ok((url, batch))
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
        return Err(ApiError::conflict("Set a webhook URL on this token first.")
            .with_code("webhook_url_missing"));
    }
    Ok(json!({ "ok": true, "eventId": event_id }))
}

/// `POST /api/seller-api-grants` — `{ action: create | revoke | webhook | test |
/// unlist-created }`
pub async fn seller_api_grants_post(
    State(state): State<DomainState>,
    AuthedUser(claims): AuthedUser,
    bytes: Bytes,
) -> Result<Response, ApiError> {
    let body = parse_json_body(&bytes)?;
    let out = match text_field(&body, &["action"], 20).as_str() {
        "create" => create_grant(&state, &claims.uid, &body).await?,
        "revoke" => revoke_grant(&state, &claims.uid, &body).await?,
        "unlist-created" => unlist_created(&state, &claims.uid, &body).await?,
        "webhook" => {
            let (url, batch) = set_webhook(
                &state,
                grant_id(&body)?,
                &claims.uid,
                &text_field(&body, &["url", "webhookUrl"], 600),
                bool_field(&body, "batch"),
            )
            .await?;
            json!({ "ok": true, "webhookUrl": url, "batchDelivery": batch })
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
/// listings carry. Also what a tool is told whose code was answered for this account.
pub async fn seller_profile(state: &DomainState, uid: &str) -> (String, String) {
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
    let mut out = json!({
        "ok": true,
        "scope": grant.scope,
        "client": grant.client,
        "accountRef": grant.seller_uid,
        "accountName": if name.is_empty() { "Pokoin seller".to_string() } else { name },
        // Pokoin has no Cardmarket account link; a tool must not write there.
        "cardmarketLinked": false,
        "locations": locations(state, &grant.seller_uid).await?,
    });
    match api::tool_access(&grant.scope) {
        // A tool registers no webhook and signs nothing, so it gets neither of those two, and gets
        // instead the two things it cannot read anywhere else: what it may do, and its last day.
        Some(access) => {
            out["access"] = json!(access);
            out["expiresAt"] = grant
                .expires_at
                .map(|at| json!(at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)))
                .unwrap_or(Value::Null);
        }
        None => {
            out["webhookUrl"] = json!(grant.webhook_url);
            out["sharedSecret"] = json!(grant.shared_secret()?);
        }
    }
    Ok(out)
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

/// The characters `ct_product_digits` strips: exactly the six the event trigger's `btrim` is given
/// (`ev_space` in `scripts/sql/182_seller_batch_delivery.sql`). `char::is_ascii_whitespace` is five
/// of them and knows no vertical tab, and `str::trim` is every Unicode space, so neither one is the
/// list: a product id padded with a no-break space would name a product on the listing and none in
/// its event, which is a difference between the two sides of the same value.
fn ct_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}')
}

/// A CardTrader product id as digits, or `None`.
fn ct_product_digits(raw: &str) -> Option<String> {
    let id = raw.trim_matches(ct_space);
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

/// A change number as the contract sends it: the digits of a whole number in a JSON
/// string. `bigint` does not survive a JavaScript reader, and a float reader loses every
/// digit above 2^53, so 4.1's `fp` and every `revision` travel as text (4.1, 6.1).
fn revision_text(value: &Value) -> Value {
    value
        .as_i64()
        .map(|revision| json!(revision.to_string()))
        .unwrap_or(Value::Null)
}

/// 6.1's number off a write: what the writing statement's own `returning` left on the row.
/// `None` when no row was written, which the reply answers with no `revision`.
fn revision_of(revision: Option<i64>) -> Value {
    revision
        .map(|revision| json!(revision.to_string()))
        .unwrap_or(Value::Null)
}

/// 6.2's `ifRevision`: the change number the tool believes the row stands at, so the write
/// replaces that version and no other. Absent, the write is what it always was. A JSON number
/// or its text, of 1 or more; a fraction, a boolean, `0`, a negative and text that is no
/// number are all 400 — a test that silently compares nothing is worse than a refused call.
#[allow(clippy::result_large_err)]
fn if_revision(body: &Value) -> Result<Option<i64>, ApiError> {
    if body["ifRevision"].is_null() {
        return Ok(None);
    }
    half_whole(&body["ifRevision"])
        .filter(|revision| *revision > 0)
        .map(Some)
        .ok_or_else(|| ApiError::bad_request("ifRevision must be a whole number of 1 or more."))
}

/// 6.2's answer: the row does not stand where the tool named, so nothing was written, no event
/// was made and no queue row was left. `listing` is the row as it now stands, in the read shape,
/// off the row the write itself read — the enrichments a `listings` read adds (sold minimums,
/// pricing group, external key) would mean calling the price store to answer a refused write.
fn revision_conflict(row: &Value) -> ApiError {
    ApiError::conflict("This listing changed after the revision named by ifRevision.")
        .with_code("revision_conflict")
        .with_meta(json!({ "listing": tool_listing(row, &HashMap::new(), &HashMap::new(), &HashMap::new()) }))
}

/// 6.2's answer off the write's own report: the row had moved between the read and the lock the
/// write takes, so it is read back whole. The number the refusal carries is the row's, never the
/// one that was named. A row that is gone by then answers 404, as it does everywhere else: a
/// deleted listing is not a version the tool can rebase onto. A read that failed is the error it
/// is, never an empty row dressed up as a refusal.
#[allow(clippy::result_large_err)]
async fn revision_clash(
    state: &DomainState,
    grant: &Grant,
    uuid: uuid::Uuid,
) -> Result<ApiError, ApiError> {
    let row = sqlx::query_scalar::<_, Value>(
        "select to_jsonb(l) from public.marketplace_user_listings l where l.id = $1 and l.seller_uid = $2",
    )
    .bind(uuid)
    .bind(&grant.seller_uid)
    .fetch_optional(state.write_db())
    .await
    .map_err(api::store_error)?;
    Ok(match row {
        Some(row) => revision_conflict(&row),
        None => ApiError::not_found("Listing not found for this seller."),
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
        // 6.1: the number this row stands at, so a tool always holds a base.
        "revision": revision_text(&row["revision"]),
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

/// Ids one `listings` read may name (4.4): a bucket's contents, read back as whole rows.
const LISTINGS_MAX_IDS: usize = 200;

/// One id of `ids`: the 36-character hyphenated uuid, upper or lower case. `Uuid::parse_str` takes more
/// than that — `{…}` braces, a `urn:uuid:` prefix, the 32-character hyphenless form, space padding — and
/// every answer is the canonical lower-case text, so a tool that sent one of those forms would find its
/// id in neither `listings` nor `missing` nor `hidden` and read its listing as gone (4.4).
fn asked_id(text: &str) -> Option<uuid::Uuid> {
    let shaped = text.len() == 36
        && text
            .bytes()
            .all(|byte| byte == b'-' || byte.is_ascii_hexdigit());
    if !shaped {
        return None;
    }
    uuid::Uuid::parse_str(text).ok()
}

/// The ids a `listings` call asked for. Absent, the read pages as it always has and answers
/// no `missing`: an id list is what makes the answer a comparison. More than
/// [`LISTINGS_MAX_IDS`], an entry that is no uuid and a value that is no list are all 400.
/// A repeated id is asked once: it is one listing, and it comes back once.
#[allow(clippy::result_large_err)]
fn asked_ids(body: &Value) -> Result<Option<Vec<uuid::Uuid>>, ApiError> {
    let bad = |why: &str| ApiError::bad_request(why.to_string());
    match &body["ids"] {
        Value::Null => Ok(None),
        Value::Array(items) => {
            if items.len() > LISTINGS_MAX_IDS {
                return Err(bad("Ask for at most 200 listing ids in one call."));
            }
            let mut ids = Vec::with_capacity(items.len());
            for item in items {
                let id = item.as_str().and_then(asked_id).ok_or_else(|| {
                    bad("Every id of `ids` must be a listing uuid, as `listings` answered it.")
                })?;
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            Ok(Some(ids))
        }
        _ => Err(bad("`ids` is a list of listing ids.")),
    }
}

/// The seller's live and sold-out listings, keyset-paged by id; with `ids`, exactly the
/// listings of that list (4.4).
async fn listings(state: &DomainState, grant: &Grant, body: &Value) -> Result<Value, ApiError> {
    let asked = asked_ids(body)?;
    let (rows, next, mut out) = match &asked {
        None => {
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
            let next = if rows.len() as i64 == limit {
                rows.last().map(|row| row["id"].clone())
            } else {
                None
            };
            (rows, next, json!({}))
        }
        Some(ids) => {
            // No status filter here: 4.4 sorts the rows it cannot see from the ones it
            // hides, and only the seller's own rows come out of this query at all.
            let rows: Vec<Value> = sqlx::query_scalar(
                "select to_jsonb(l) from public.marketplace_user_listings l \
                  where seller_uid = $1 and l.id = any($2::uuid[]) order by l.id",
            )
            .bind(&grant.seller_uid)
            .bind(ids)
            .fetch_all(state.write_db())
            .await?;
            (rows, None, json!({}))
        }
    };
    // 4.4's one split, made before any enrichment read: a row of this seller is shown by this
    // call or hidden by it, never both, and `missing` is only ever an id no row answers.
    let held: Vec<String> = rows.iter().map(|row| live::field(row, "id", 80)).collect();
    let hide = asked.is_some() && !bool_field(body, "includeInactive").unwrap_or(false);
    let (rows, hidden) = split_hidden(rows, hide);
    let ids: Vec<uuid::Uuid> =
        rows.iter().filter_map(|row| uuid::Uuid::parse_str(&live::field(row, "id", 80)).ok()).collect();
    let external = external_keys(state, grant.id, &ids).await;
    let links = ct_product_links(state, &grant.seller_uid, &ids).await;
    let sold = last_sold_minimums(state, &rows).await;
    let pricing = listing_pricing(state, &grant.seller_uid, &ids).await;
    let entries = rows
        .iter()
        .map(|row| {
            let mut listing = tool_listing(row, &sold, &external, &pricing);
            listing["ctProductId"] = listing_ct_product(row, &links)
                .map(Value::String)
                .unwrap_or(Value::Null);
            listing
        })
        .collect::<Vec<_>>();
    out["listings"] = json!(entries);
    out["cursor"] = next.unwrap_or(Value::Null);
    if let Some(asked) = asked {
        out["missing"] = json!(asked
            .iter()
            .map(|id| id.to_string())
            .filter(|id| !held.contains(id))
            .collect::<Vec<_>>());
        out["hidden"] = json!(hidden);
    }
    Ok(out)
}

/// The rows a listing read shows, and the ids it hides: the seller's own `inactive` listings, when
/// the call did not ask for them (`includeInactive`, 4.4). Only the read with `ids` hides anything:
/// the paged one filters on `status` in its own statement.
fn split_hidden(rows: Vec<Value>, hide_inactive: bool) -> (Vec<Value>, Vec<String>) {
    if !hide_inactive {
        return (rows, Vec::new());
    }
    let hidden = rows
        .iter()
        .filter(|row| live::field(row, "status", 20) == "inactive")
        .map(|row| live::field(row, "id", 80))
        .collect();
    let shown = rows
        .into_iter()
        .filter(|row| live::field(row, "status", 20) != "inactive")
        .collect();
    (shown, hidden)
}

/// The bucket width a `reconcile` answers with when the call names none: 8, so 256 buckets
/// (4.1). One value per cycle on both sides, 1 to 16.
const BUCKET_BITS_DEFAULT: i64 = 8;
/// Members one bucket read answers. A low `bucketBits` can put a seller's whole shelf in one
/// bucket, so the read cuts it and says so; the repair asks again with a wider `bucketBits`.
const BUCKET_MEMBER_LIMIT: i64 = 5_000;

/// 4.1's first form, in **one statement**: the digest of every listing of the seller and the
/// position the log had been read to, so both halves of the answer are measured against one
/// snapshot. A listing row with no status filter (2.6: a sold-out or inactive copy stays in),
/// the bucket from the leading hex characters of the id text, the term from `md5` of the id
/// and its revision, `fp` the xor of the terms as signed 64-bit text, and only the buckets that
/// hold a listing. `horizon` is the highest finished position of this seller's log, the pair of
/// zeros when it holds none.
const RECONCILE_SQL: &str = "with listed as ( \
       select l.id::text as id, l.revision::text as revision \
         from public.marketplace_user_listings l where l.seller_uid = $1 \
     ), digest as ( \
       select (substring(('x' || substr(id, 1, 4))::bit(16) from 1 for $2::int))::int as bucket, \
              bit_xor(('x' || left(md5(id || ':' || revision), 16))::bit(64)::bigint) as fp, \
              count(*)::bigint as n \
         from listed group by 1 \
     ), ahead as ( \
       select transaction, id from public.seller_api_events \
        where seller_uid = $1 and transaction < pg_snapshot_xmin(pg_current_snapshot()) \
        order by transaction desc, id desc limit 1 \
     ) \
     select jsonb_build_object( \
              'buckets', coalesce((select jsonb_agg(jsonb_build_object( \
                                      'b', digest.bucket, 'n', digest.n, 'fp', digest.fp::text) \
                                order by digest.bucket) from digest), '[]'::jsonb), \
              'total', coalesce((select sum(digest.n) from digest), 0)::bigint, \
              'horizon', coalesce((select jsonb_build_array(ahead.transaction::text, ahead.id::text) \
                                   from ahead), jsonb_build_array('0', '0')) \
            ) as reconcile";

/// `bucketBits`: a whole number of 1 to 16, sent as a JSON number or as its text, 8 when the
/// call names none. Anything else — a fraction, a boolean, a text that is no number, 0, 17 —
/// changes the buckets on both sides of a comparison, so it is refused rather than guessed.
#[allow(clippy::result_large_err)]
fn bucket_bits(body: &Value) -> Result<i64, ApiError> {
    if body["bucketBits"].is_null() {
        return Ok(BUCKET_BITS_DEFAULT);
    }
    let bits = half_whole(&body["bucketBits"])
        .filter(|bits| (1..=16).contains(bits))
        .ok_or_else(|| ApiError::bad_request("bucketBits must be a whole number of 1 to 16."))?;
    Ok(bits)
}

/// 4.1: the comparison, and the contents of one bucket. The first form is the whole digest;
/// the second names a bucket's listings, which a tool cannot ask for by id because a copy it
/// never heard of has no id in its hands.
#[allow(clippy::result_large_err)]
async fn reconcile(state: &DomainState, grant: &Grant, body: &Value) -> Result<Value, ApiError> {
    let bits = bucket_bits(body)?;
    let db = state.write_db();
    if body["bucket"].is_null() {
        let mut out = sqlx::query(RECONCILE_SQL)
            .bind(&grant.seller_uid)
            .bind(bits as i32)
            .fetch_one(db)
            .await?
            .try_get::<Value, _>("reconcile")?;
        // The width this answer was cut at, so a cycle that compares against it records the
        // same number it compared with.
        out["bucketBits"] = json!(bits);
        return Ok(out);
    }
    let buckets = 1i64 << bits;
    let bucket = half_whole(&body["bucket"])
        .filter(|bucket| *bucket < buckets)
        .ok_or_else(|| {
            ApiError::bad_request(format!(
                "bucket must be a whole number below {buckets} at this bucketBits."
            ))
        })?;
    // Id order, one past the cut, so `more` is known without a second read (3.3's page rule).
    let rows = sqlx::query_as::<_, (String, i64)>(
        "select l.id::text, l.revision from public.marketplace_user_listings l \
          where l.seller_uid = $1 \
            and (substring(('x' || substr(l.id::text, 1, 4))::bit(16) from 1 for $2::int))::int = $3::int \
          order by l.id limit $4",
    )
    .bind(&grant.seller_uid)
    .bind(bits as i32)
    .bind(bucket as i32)
    .bind(BUCKET_MEMBER_LIMIT + 1)
    .fetch_all(db)
    .await?;
    let members = rows
        .iter()
        .take(BUCKET_MEMBER_LIMIT as usize)
        .map(|(id, revision)| json!({ "listingId": id, "revision": revision.to_string() }))
        .collect::<Vec<_>>();
    Ok(json!({
        "bucket": bucket,
        "bucketBits": bits,
        "members": members,
        "more": rows.len() as i64 > BUCKET_MEMBER_LIMIT,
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
    let if_revision = if_revision(body)?;
    let id = text_field(body, &["listingId"], 80);
    let uuid = uuid::Uuid::parse_str(&id).map_err(|_| ApiError::bad_request("Listing id invalid."))?;
    let target = live::number(&body["targetQuantity"]);
    if !target.is_finite() || target.fract() != 0.0 || !(0.0..=99.0).contains(&target) {
        return Err(ApiError::bad_request("targetQuantity must be between 0 and 99."));
    }
    // The whole row, not the three fields the count needs: 6.2's refusal is answered with the
    // listing as it stands, and 6.1's number is one of its columns.
    let row = sqlx::query_scalar::<_, Value>(
        "select to_jsonb(l) from public.marketplace_user_listings l where l.id = $1 and l.seller_uid = $2",
    )
    .bind(uuid)
    .bind(&grant.seller_uid)
    .fetch_optional(state.write_db())
    .await?
    .ok_or_else(|| ApiError::not_found("Listing not found for this seller."))?;
    let current = row["quantity_available"].as_i64().unwrap_or(0);
    let status = live::field(&row, "status", 20);
    // 6.2: the named version is tested before the row is written and before anything else.
    if if_revision.is_some() && row["revision"].as_i64() != if_revision {
        return Err(revision_conflict(&row));
    }
    let Some(mut patch) = stock_patch(current, &status, target as i64)? else {
        return Ok(json!({
            "confirmed": true, "listingId": id, "quantity": current, "status": status,
            "changed": false, "revision": revision_text(&row["revision"]),
        }));
    };
    if live::number(&row["price_pkn"]) <= 0.0 && patch["status"] == "active" {
        patch["status"] = json!("paused");
    }
    let written = super::listings::update_listing_written(
        state,
        &seller_claims(grant),
        &uuid.to_string(),
        &patch,
        &super::pricer::GroupGuard::None,
        if_revision,
    )
    .await?;
    if written.conflict {
        return Err(revision_clash(state, grant, uuid).await?);
    }
    let listing = written.listing;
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
        "revision": revision_of(written.revision),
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
        "condition": condition_key(&live::field(item, "condition", 20)),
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
        game: (!game.trim().is_empty()).then(|| game.to_string()),
    }
}

/// The CardTrader reference price of one quote item from the price store, in
/// EUR cents: the cheapest professional (Pokémon) or CardTrader Zero (other
/// games) copy of its facets, never below the lowest automatic price. The item's
/// game when it names one; otherwise the only game the store has that card id in
/// (CardTrader blueprint ids are unique across games), never a guess between two.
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
        .map(|pkn| pokoin_external::pricing::lowest_auto_price_cents(pkn / PKN_PER_EUR_CENT as f64))
}

/// The grant's seller's own CardTrader channel (Zero or direct), when they
/// connected CardTrader: their quotes net their own commission.
async fn grant_channel(state: &DomainState, grant: &Grant) -> Option<pokoin_external::ct_fees::Channel> {
    let fs = pokoin_external::firebase::FirestoreRest::from_env()?;
    let doc = pokoin_external::cardtrader::integration::read_pricing_doc(&fs, &grant.seller_uid)
        .await
        .ok()?;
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
      // Every CardTrader figure is what a seller nets there, after CardTrader's
      // commission, and never below the lowest automatic price (two cents).
      let net_cents=|cents:i64|pokoin_external::ct_fees::rule().net_cents(cents as f64,pokoin_external::ct_fees::Channel::Direct).map(pokoin_external::pricing::lowest_auto_price_cents);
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

/// The number a listing row stands at, for a reply that names a listing this call did not write
/// (6.1): a `list` that adopts a shelf listing, so the tool holds a base for it too.
async fn row_revision(state: &DomainState, id: uuid::Uuid) -> Option<i64> {
    sqlx::query_scalar::<_, i64>(
        "select revision from public.marketplace_user_listings where id = $1",
    )
    .bind(id)
    .fetch_optional(state.write_db())
    .await
    .ok()
    .flatten()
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
    // The key's listing and the number that row stands at: a replayed call answers the same
    // listing, and a tool needs the version it holds to write against it (6.1).
    let bound = || async {
        sqlx::query_as::<_, (Option<uuid::Uuid>, Option<i64>)>(
            "select k.listing_id, l.revision from public.seller_api_listing_keys k \
               left join public.marketplace_user_listings l on l.id = k.listing_id \
              where k.grant_id = $1 and k.idempotency_key = $2",
        )
        .bind(grant.id)
        .bind(&key)
        .fetch_optional(db)
        .await
        .map_err(api::store_error)
    };
    let existing = |id: uuid::Uuid, revision: Option<i64>| json!({ "confirmed": true, "listingId": id.to_string(), "stockMode": "absolute", "created": false, "revision": revision_of(revision) });
    if let Some((Some(id), revision)) = bound().await? {
        return Ok(existing(id, revision));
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
                "insert into public.seller_api_listing_keys (grant_id, idempotency_key, listing_id, binding) \
                 values ($1, $2, $3, 'matched') \
                 on conflict (grant_id, idempotency_key) do update set listing_id = excluded.listing_id, binding = 'matched' \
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
                None => bound().await?.and_then(|(id, _)| id).unwrap_or(id),
            };
            // The product is now known to be this shelf row: link it, so later
            // calls match it even when the import row changes hands. The key
            // above already records the match, so a failed link only warns.
            if let Err(error) = sqlx::query(
                "insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, listing_id, origin) \
                 values ($1, $2, $3, 'match') on conflict do nothing",
            )
            .bind(&grant.seller_uid)
            .bind(&product)
            .bind(id)
            .execute(db)
            .await
            {
                tracing::warn!(%error, product = %product, "seller api: ct product match not linked");
            }
            let mut answer = existing(id, row_revision(state, id).await);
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
    let written = match created {
        Ok(written) => written,
        // Another attempt with this key bound its row first: that listing.
        Err(error) if error.code.as_deref() == Some("list_key_bound") => {
            return match bound().await? {
                Some((Some(id), revision)) => Ok(existing(id, revision)),
                _ => Err(error),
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
    let listing = written.listing;
    let id = uuid::Uuid::parse_str(&live::field(&listing, "id", 80))
        .map_err(|_| ApiError::internal("Pokoin did not confirm the listing."))?;
    let mut out = json!({
        "confirmed": true,
        "listingId": id.to_string(),
        "stockMode": "absolute",
        "created": true,
        "quantity": listing["quantityAvailable"],
        "revision": revision_of(written.revision),
    });
    // The listing exists and the key is bound: pricing never undoes that.
    if pricing != super::pricer::BatchPricing::None {
        let priced = price_listed_item(state, &grant.seller_uid, &pricing, id, unpriced).await;
        if let Some(object) = out.as_object_mut() {
            object.extend(priced.as_object().cloned().unwrap_or_default());
            // Priced by the seller's account default, not the item or the call.
            // `revision` came with the pricing when it wrote a row, and the create's number
            // stands when it wrote none (6.1): no second read of a row this call can move.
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
    let keyed = id.to_string();
    let result = if unpriced {
        // The run hands over the change number of every listing it wrote, off the statement that
        // wrote it (6.1): this call takes its own from that map, so the version it hands over names
        // a row it saw, never a number read back after some other writer moved the row. The plan's
        // JSON carries no number: it would hold one entry per listing of the whole shelf.
        pricing
            .price_new_listings(state, uid, &ids)
            .await
            .map(|(plan, mut revisions)| {
                (
                    plan["applied"].as_u64().unwrap_or(0) > 0,
                    revisions.remove(&keyed),
                )
            })
    } else if let BatchPricing::Group(group) = pricing {
        pokoin_external::pricing_store::add_members(state.write_db(), uid, group, &ids)
            .await
            .map(|_| (false, None))
            .map_err(super::pricer::from_external)
    } else {
        Ok((false, None))
    };
    match result {
        Ok((priced, revision)) => {
            out["priced"] = json!(priced);
            // No key when the pricing wrote no row: then the create's number stands.
            if let Some(revision) = revision {
                out["revision"] = json!(revision.to_string());
            }
        }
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
        let condition = condition_key(&live::field(item, "condition", 20));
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
    let if_revision = if_revision(body)?;
    let id = text_field(body, &["listingId"], 80);
    let uuid = listing_uuid(&id)?;
    if !body["item"].is_object() {
        return Err(ApiError::bad_request("Send the fields to change in `item`."));
    }
    let mut patch = update_patch(&body["item"])?;
    let row = seller_listing_row(state, &grant.seller_uid, uuid).await?;
    // 6.2 before the group is checked and before the price store is asked: a version that does
    // not hold writes nothing, and gets as far as no other service.
    if if_revision.is_some() && row["revision"].as_i64() != if_revision {
        return Err(revision_conflict(&row));
    }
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
        let written = super::listings::update_listing_written(
            state,
            &seller_claims(grant),
            &uuid.to_string(),
            &patch,
            &guard,
            if_revision,
        )
        .await?;
        if written.conflict {
            return Err(revision_clash(state, grant, uuid).await?);
        }
        outcome = written.group;
        // The row this write committed answers, and with it the number beside it: a row read after the
        // commit is a row some other write may have moved on, whose pair never existed (6.1, 6.2).
        written.row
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
        "revision": revision_text(&row["revision"]),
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
        return Ok(json!({
            "confirmed": true, "listingId": id, "changed": false,
            "revision": revision_text(&row["revision"]),
        }));
    }
    let written = super::listings::update_listing_written(
        state,
        &seller_claims(grant),
        &uuid.to_string(),
        &json!({ "status": "inactive", "quantityAvailable": 0 }),
        &super::pricer::GroupGuard::None,
        None,
    )
    .await?;
    Ok(json!({
        "confirmed": true, "listingId": id, "changed": true,
        "revision": revision_of(written.revision),
    }))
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

/// One place in the event log: the transaction that wrote a row and the row's id
/// inside it. Both halves travel to the tool as text and neither is ever read here —
/// a cursor only has to come back unchanged, and only the database can order two
/// positions or say whether one is finished.
struct Position {
    transaction: String,
    id: i64,
}

impl Position {
    /// Before every row the log can hold: what no cursor, `0` and the pair of zeros
    /// all mean.
    fn start() -> Self {
        Position {
            transaction: "0".to_string(),
            id: 0,
        }
    }

    fn is_start(&self) -> bool {
        self.transaction == "0" && self.id == 0
    }

    /// A transaction as the log prints it is digits that fit the unsigned 64-bit number
    /// `xid8` is; anything else is a cursor no read of this endpoint wrote. The width is
    /// checked here too, so a number too wide to be a transaction of any server is a `400`
    /// rather than an error out of the database, which is the only other place that could
    /// say what it means.
    fn known(&self) -> bool {
        !self.transaction.is_empty()
            && self.transaction.bytes().all(|byte| byte.is_ascii_digit())
            && self.transaction.parse::<u64>().is_ok()
    }

    fn json(&self) -> Value {
        json!([self.transaction.clone(), self.id.to_string()])
    }
}

/// Rows per `events` and `sales` read: 100 by default, at most 500.
fn events_limit(body: &Value) -> i64 {
    body["limit"].as_i64().unwrap_or(100).clamp(1, 500)
}

/// Where a read was asked to start.
enum Cursor {
    /// The pair, or the beginning.
    At(Position),
    /// A whole-number cursor, in the form this endpoint answered with before the
    /// pair existed: the id of the last row the tool read.
    Id(i64),
}

/// The transaction half of a cursor: digits, sent as text or as a number. An object, a
/// boolean or a null is no half of anything — read as the beginning it is not, it would
/// hand a tool the whole log from the front and move its cursor under it, so it is refused
/// like any other cursor this endpoint never wrote.
fn half_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.trim().to_string()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// The id half of a cursor: a whole number of 0 or more, sent as a JSON number or as its
/// text. A negative number, a fraction, or a value that is no number at all is not a cursor.
fn half_whole(value: &Value) -> Option<i64> {
    let number = match value {
        Value::Number(_) => value.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }?;
    (number >= 0).then_some(number)
}

/// The cursor of a request. `["<transaction>","<id>"]` is the pair, and nothing else of that
/// shape is a pair: two parts, the first digits that fit an `xid8`, the second a whole number
/// of 0 or more. A bare whole number, as a JSON number or as text, is the old id form; no
/// cursor, `0`, `""` or text that is no number starts at the beginning, as it did before. An
/// object, a boolean, or a pair whose half is either is refused: only these three shapes ever
/// stand for a position, and a value read as the beginning would move a tool's cursor without
/// its asking.
#[allow(clippy::result_large_err)]
fn read_cursor(body: &Value) -> Result<Cursor, ApiError> {
    let bad = || {
        ApiError::bad_request(
            "The cursor is [\"<transaction>\",\"<id>\"], or the id of the last event read.",
        )
    };
    Ok(match &body["cursor"] {
        Value::Array(parts) if parts.len() == 2 => {
            let Some(id) = half_whole(&parts[1]) else {
                return Err(bad());
            };
            let Some(mut transaction) = half_text(&parts[0]) else {
                return Err(bad());
            };
            if transaction.is_empty() {
                transaction = "0".to_string();
            }
            let position = Position { transaction, id };
            if position.known() {
                Cursor::At(position)
            } else {
                return Err(bad());
            }
        }
        Value::Array(_) => return Err(bad()),
        Value::Number(number) => Cursor::Id(number.as_i64().unwrap_or(0)),
        Value::String(text) => Cursor::Id(text.trim().parse::<i64>().unwrap_or(0)),
        Value::Null => Cursor::At(Position::start()),
        _ => return Err(bad()),
    })
}

/// The position a read starts from. An old id cursor is resolved through the row it
/// names, so it keeps working on a log ordered by the pair. A row the retention has
/// taken is the beginning, and while the log still holds a row above it `truncated` says
/// so: nothing stands below the oldest row, so starting over loses nothing that is still
/// there. Once the whole of a seller's log is pruned there is no oldest row left to stand
/// below, and the read answers empty with `truncated` false — a tool away past the
/// retention window reads `listings` in full whichever way an answer flags it. The lookup
/// runs inside the seller's own log, which is the only log this read pages.
#[allow(clippy::result_large_err)]
async fn start_position(
    db: &PgPool,
    seller_uid: &str,
    cursor: Cursor,
) -> Result<Position, ApiError> {
    let id = match cursor {
        Cursor::At(position) => return Ok(position),
        Cursor::Id(id) => id,
    };
    if id <= 0 {
        return Ok(Position::start());
    }
    let transaction = api::event_position(db, seller_uid, id)
        .await
        .map_err(api::read_store_error)?;
    Ok(match transaction {
        Some(transaction) => Position { transaction, id },
        None => Position::start(),
    })
}

/// A page of the log in the shape the answer reports it: the events, the `sales` lines of
/// the orders among them, the position the page ends at, and whether a body could not be
/// read. The cursor it starts from is what the position says when the page is empty: a read
/// that was handed nothing has learned nothing new.
///
/// A row whose body fails to parse is skipped past (3.3): the cursor moves over it, the row
/// is not emitted, the read logs the position it could not read, and the answer says
/// `truncated`. Held at such a row the reader would be given the same row for ever and never
/// see what stands behind it.
fn shape_page(
    rows: Vec<api::EventRow>,
    limit: i64,
    from: Position,
    orders_only: bool,
    seller_uid: &str,
) -> (Vec<Value>, Vec<Value>, Position, bool) {
    let mut out = Vec::with_capacity(rows.len());
    let mut sales = Vec::new();
    let mut position = from;
    let mut unreadable = false;
    for row in rows
        .into_iter()
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
    {
        // The cursor passes every row the page read, a row it cannot parse included. Held at such a
        // row a reader would be handed the same row on every read and never see what stands behind
        // it; passed, it is one row the answer reports as not delivered, which is what `truncated`
        // says.
        position = Position {
            transaction: row.transaction,
            id: row.id,
        };
        let Ok(event) = serde_json::from_str::<Value>(&row.body) else {
            unreadable = true;
            tracing::error!(
                msg = "seller_event_unreadable",
                seller_uid = %seller_uid,
                event_pk = position.id,
                transaction = %position.transaction,
                "seller api: an event log row is unreadable"
            );
            continue;
        };
        if orders_only {
            let mut order = event["data"].clone();
            let cancelled = row.cause == "order.destroy";
            order["cancelled"] = json!(cancelled);
            if !cancelled {
                sales.extend(sale_lines(&order));
            }
            out.push(order);
        } else {
            out.push(event);
        }
    }
    (out, sales, position, unreadable)
}

/// The seller's event log after `cursor`. `orders_only` is the `sales` view:
/// each order event's `data` as an order, and the paid ones again as flat
/// `sales` lines.
///
/// The page is read by the pair of positions, not by id. One global sequence
/// numbers the rows, it is drawn when the row is inserted and not when its writer
/// commits, and it skips over every other seller's events, so a bare id can neither
/// order two changes nor prove that a reader saw all of them: a long import that
/// draws its ids over minutes commits after a small edit whose id sits above the
/// whole block, and a reader told to continue from that id is never brought back to
/// the import. The transaction half says
/// which write came first, and the horizon test on it holds back a row whose
/// transaction has not finished. Held-back rows sort after every row that is
/// returned, so the cursor may pass what came back without stranding anything, and
/// the `id` inside one transaction — the insert order of one writer — breaks the tie
/// of a statement that logged several events.
#[allow(clippy::result_large_err)]
async fn events(
    state: &DomainState,
    grant: &Grant,
    body: &Value,
    orders_only: bool,
) -> Result<Value, ApiError> {
    let db = state.write_db();
    let limit = events_limit(body);
    let cursor = start_position(db, &grant.seller_uid, read_cursor(body)?).await?;
    let at_start = cursor.is_start();
    let (rows, mut more) = api::event_page(
        db,
        &grant.seller_uid,
        &cursor.transaction,
        cursor.id,
        orders_only,
        limit,
    )
    .await
    .map_err(api::read_store_error)?;
    let (from, from_id) = (cursor.transaction.clone(), cursor.id);
    let (mut out, mut sales, mut position, unreadable) =
        shape_page(rows, limit, cursor, orders_only, &grant.seller_uid);
    // The page first, then the end of what the log still reaches. The retention can take rows
    // between the two reads, and a row it took is a row this read was not given and cannot get
    // again: asked in this order that says `truncated: true`, which is the safe answer. Asked the
    // other way the same case can answer `false` beside a page that is missing it.
    let horizon = api::event_horizon(db, &grant.seller_uid, &from, from_id, orders_only)
        .await
        .map_err(api::read_store_error)?;
    let oldest = horizon
        .oldest
        .map(|(transaction, id)| Position { transaction, id });
    let held_events = oldest.is_some();
    // A cursor of another cluster stands outside this log rather than behind it: nothing this read
    // hands over is a row it lost, and left alone it sorts above every row here, so the same empty
    // answer with the same cursor would be given for as long as the tool held onto it. It is sent to
    // the beginning of this log instead, which is the read `truncated` asks for, and `more` says rows
    // of this log stand ahead of that beginning.
    if horizon.foreign {
        position = Position::start();
        more = held_events;
        out.clear();
        sales.clear();
    }
    // The read is an acceptance for this grant (2.4, 3.3): what it asked from is what the
    // tool holds, so a delivery that no push ever reached stops waiting for one. Measured
    // from the cursor it asked with and not from the one this answer hands back — the rows
    // of this page are promised by the next read, the same read that hands them over. A
    // first read (2.4's beginning) accepts nothing, and a cursor of another cluster is no
    // promise about rows this log never held.
    if !at_start && !horizon.foreign {
        api::accept_read(db, grant.id, &from, from_id, orders_only)
            .await
            .map_err(api::read_store_error)?;
    }
    let mut page = json!({
        "cursor": position.json(),
        "more": more,
        "oldest": oldest.map(|row| row.json()).unwrap_or(Value::Null),
        "truncated": horizon.truncated || unreadable,
        "eventsBeforeGrant": at_start && held_events,
    });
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
    let action = action_of(&body);
    // A tool token is asked for one of two things, and gets exactly that: an action that is in no
    // list below is not for tools at all, which is also the answer of one added later.
    if let Some(access) = api::tool_access(&grant.scope) {
        if !tool_allows(access, &action) {
            return Err(ApiError::forbidden("This token was not given that right.")
                .with_code("seller_api/wrong-scope"));
        }
        if TOOL_SELL_ACTIONS.contains(&action.as_str()) {
            if let Err(refused) = api::take_write(state, grant.id).await {
                return Ok(match refused {
                    api::Writes::OverTheDay(wait) => over_the_day(wait),
                    api::Writes::Unchecked => count_unchecked(),
                });
            }
        }
    }
    let out = match action.as_str() {
        "connect" | "info" => connect(state, &grant).await?,
        "scan-settings" => scan_settings(state, &grant).await?,
        "pricing-groups" => pricing_groups(state, &grant).await?,
        "cm-undercut" => cm_undercut(state, &grant, &body).await?,
        "price-quote" => price_quote(state, &grant, &body).await?,
        "pricing-strategy-save" => pricing_strategy_write(state, &grant, &body, false).await?,
        "pricing-strategy-delete" => pricing_strategy_write(state, &grant, &body, true).await?,
        "locations" => json!({ "locations": locations(state, &grant.seller_uid).await? }),
        "webhook" => {
            let (url, batch) = set_webhook(
                state,
                grant.id,
                &grant.seller_uid,
                &text_field(&body, &["url", "webhookUrl"], 600),
                bool_field(&body, "batch"),
            )
            .await?;
            json!({
                "ok": true,
                "webhookUrl": url,
                "sharedSecret": grant.shared_secret()?,
                "batchDelivery": batch,
            })
        }
        "listings" => listings(state, &grant, &body).await?,
        "reconcile" => reconcile(state, &grant, &body).await?,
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
pub const ACTIONS: [&str; 19] = [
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
    "reconcile",
    "stock",
    "list",
    "update",
    "unlist",
    "sold-prices",
    "sales",
    "events",
];

/// What a tool that was connected for reading may ask for.
pub const TOOL_READ_ACTIONS: [&str; 10] = [
    "connect",
    "info",
    "pricing-groups",
    "price-quote",
    "locations",
    "listings",
    "reconcile",
    "sold-prices",
    "sales",
    "events",
];

/// What only a tool that may sell gets, and each of which is counted against its day of writes.
pub const TOOL_SELL_ACTIONS: [&str; 4] = ["stock", "list", "update", "unlist"];

/// Connector actions that are never a tool's, whatever it asked for: these change Pokoin's own
/// pricing, point a webhook at a host, or read another service's account.
pub const TOOL_NONE_ACTIONS: [&str; 5] = [
    "scan-settings",
    "cm-undercut",
    "pricing-strategy-save",
    "pricing-strategy-delete",
    "webhook",
];

fn tool_allows(access: &str, action: &str) -> bool {
    TOOL_READ_ACTIONS.contains(&action) || (access == "sell" && TOOL_SELL_ACTIONS.contains(&action))
}

/// A tool that spent its day of writes: 429, and `Retry-After` until midnight UTC, when the count
/// starts again. The body is the one every refusal here carries.
fn over_the_day(wait_seconds: i64) -> Response {
    let mut response = (
        StatusCode::TOO_MANY_REQUESTS,
        axum::Json(json!({
            "error": "This token made its writes for today.",
            "code": "seller_api/daily-limit",
            "retryAfterSeconds": wait_seconds,
        })),
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::RETRY_AFTER, HeaderValue::from(wait_seconds.max(1)));
    response
}

/// A day's count the store could not take. The limit holds when it cannot be checked, so the write is
/// refused for a moment rather than run uncounted, and the moment is short because a store is asked to
/// answer again rather than a day to come round.
fn count_unchecked() -> Response {
    let mut response = (
        StatusCode::SERVICE_UNAVAILABLE,
        axum::Json(json!({
            "error": "Pokoin could not check this token's writes for today.",
            "code": "seller_api/try-again",
            "retryAfterSeconds": api::WRITE_COUNT_RETRY,
        })),
    )
        .into_response();
    response.headers_mut().insert(
        header::RETRY_AFTER,
        HeaderValue::from(api::WRITE_COUNT_RETRY),
    );
    response
}

/// The contract and the dispatch are one list: an action that works but is nowhere written is an
/// action no tool finds. The pricing actions are written in the pricer contract, so both pages
/// together are what an action has to be named in.
#[cfg(test)]
#[test]
fn every_action_is_documented() {
    let named = [
        include_str!("../../../../../docs/SELLER_API.md"),
        include_str!("../../../../../docs/pricer-cardrails-contract.md"),
    ]
    .join("\n");
    for action in ACTIONS {
        assert!(
            named.contains(&format!("`{action}`")),
            "`{action}` is dispatched but no contract page names it"
        );
    }
}

/// An action a tool can reach is decided in exactly one of the three lists, and every action the
/// dispatch has is in one of them. A fourth list added beside these, or an action left unnamed, is a
/// right nobody chose: `tool_allows` reads the same three, so this test is the gate on what a token
/// that was asked for reading ends up able to do.
#[test]
fn every_action_is_named_for_tools_once() {
    for action in ACTIONS {
        let groups = [
            TOOL_READ_ACTIONS.contains(&action),
            TOOL_SELL_ACTIONS.contains(&action),
            TOOL_NONE_ACTIONS.contains(&action),
        ]
        .iter()
        .filter(|named| **named)
        .count();
        assert_eq!(
            groups, 1,
            "`{action}` is named by {groups} of the three tool lists"
        );
    }
    for list in [
        TOOL_READ_ACTIONS.as_slice(),
        TOOL_SELL_ACTIONS.as_slice(),
        TOOL_NONE_ACTIONS.as_slice(),
    ] {
        for action in list {
            assert!(
                ACTIONS.contains(action),
                "`{action}` is listed for tools but never dispatched"
            );
        }
    }
}

/// What each of the two access levels reaches, and no more: the sell list rides on top of the read
/// one, and everything else is a `403 seller_api/wrong-scope`.
#[test]
fn a_tool_token_covers_its_access_and_nothing_more() {
    for action in ACTIONS {
        assert_eq!(
            tool_allows("read", action),
            TOOL_READ_ACTIONS.contains(&action),
            "`{action}` for a token that may only read"
        );
        assert_eq!(
            tool_allows("sell", action),
            TOOL_READ_ACTIONS.contains(&action) || TOOL_SELL_ACTIONS.contains(&action),
            "`{action}` for a token that may sell"
        );
    }
    // A name that is not an action at all is not allowed either.
    assert!(!tool_allows("sell", "everything"));
}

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

/// Page size for `listings`: absent, null or non-numeric means the documented default of 200.
fn listings_limit(value: &Value) -> i64 {
    if value.is_null() { return 200; }
    let limit = live::number(value);
    if limit.is_finite() && limit > 0.0 { (limit as i64).clamp(1, 500) } else { 200 }
}

#[cfg(test)]
mod ct_product_tests {
    use super::ct_product_digits;

    /// The six characters of the trigger's `btrim` come off either end, and a product id padded with
    /// one of them is the same product here and in its event.
    #[test]
    fn the_spaces_the_trigger_strips_are_stripped_here_too() {
        for c in [' ', '\t', '\n', '\r', '\u{b}', '\u{c}'] {
            let padded = format!("{c}123456{c}");
            assert_eq!(
                ct_product_digits(&padded).as_deref(),
                Some("123456"),
                "U+{:04X} is one of the six",
                c as u32
            );
        }
    }

    /// A no-break space and an em space are whitespace to Rust and not characters the trigger
    /// strips, so they are not stripped here either: the value is no product id on either side of
    /// the pair, which is agreement.
    #[test]
    fn a_space_the_trigger_leaves_is_left_here() {
        for c in ['\u{a0}', '\u{2003}'] {
            let padded = format!("{c}123456{c}");
            assert_eq!(
                ct_product_digits(&padded),
                None,
                "U+{:04X} is not one of the six",
                c as u32
            );
        }
    }
}
