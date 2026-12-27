//! Durable native listing outbox, read-model invalidation and CardTrader writes.
use crate::listing_live::{field, first, json_number, number};
use crate::{error::ApiError, state::DomainState};
use pokoin_external::{
    cardtrader::{
        client::{self as ct_client, CardTraderClient},
        integration, link,
        push::{self as ct_push, PushOutcome},
        sync_core::{facet_key_of_row, parse_ct_product_id},
    },
    firebase::{FirestoreDoc, FirestoreRest, FirestoreStore},
};
use serde_json::{json, Value};
use sqlx::{Postgres, Row, Transaction};
use std::sync::atomic::{AtomicBool, Ordering};
pub const INSERT_SQL:&str="insert into public.marketplace_outbox (event_type, aggregate_id, payload, idempotency_key) values ($1, $2, $3::jsonb, $4) on conflict (idempotency_key) where processed_at is null and idempotency_key is not null do nothing returning id";
/// CLAIM_SQL's `attempts < 8`.
pub const MAX_ATTEMPTS: i32 = 8;
pub const CLAIM_SQL:&str="update public.marketplace_outbox as outbox set attempts = outbox.attempts + 1, available_at = now() + interval '30 seconds' where outbox.id = (select id from public.marketplace_outbox where processed_at is null and available_at <= now() and attempts < 8 order by id for update skip locked limit 1) returning id, event_type, aggregate_id, payload, attempts";
fn external_error(e: pokoin_external::ApiError) -> ApiError {
    ApiError::new(
        axum::http::StatusCode::from_u16(e.status).unwrap_or(axum::http::StatusCode::BAD_GATEWAY),
        e.message,
    )
}
pub fn targets(raw: &Value) -> Value {
    let pokoin = raw["pokoin"] != false && raw["pokoin"] != "false" && raw["pokoin"] != 0;
    let ct = raw["cardtrader"] == true || raw["cardtrader"] == "true" || raw["cardtrader"] == 1;
    if !pokoin && !ct {
        json!({"pokoin":true,"cardtrader":false})
    } else {
        json!({"pokoin":pokoin,"cardtrader":ct})
    }
}
pub fn blueprint(card: &str) -> Option<i64> {
    pokoin_external::cardtrader::push::blueprint(card)
}
pub fn product_body(listing: &Value) -> Result<Value, ApiError> {
    pokoin_external::cardtrader::push::product_body(listing).map_err(external_error)
}
pub async fn push_product(
    fs: &dyn FirestoreStore,
    ct: &CardTraderClient,
    uid: &str,
    listing: &Value,
) -> Result<Value, ApiError> {
    pokoin_external::cardtrader::push::push_product(fs, ct, uid, listing)
        .await
        .map_err(external_error)
}
pub async fn push_listing(
    state: &DomainState,
    uid: &str,
    listing: &Value,
    link: bool,
) -> Result<Value, ApiError> {
    let fs = FirestoreRest::from_env()
        .ok_or_else(|| ApiError::internal("Firebase Admin credentials are not configured."))?;
    let ct = CardTraderClient::new();
    let result = if link {
        pokoin_external::cardtrader::push::push_and_link(&fs, &ct, state.write_db(), uid, listing).await
    } else {
        pokoin_external::cardtrader::push::push_product_on(&fs, &ct, uid, listing, Some(state.write_db())).await
    };
    result.map_err(external_error)
}
pub async fn destroy_product(
    _state: &DomainState,
    uid: &str,
    source: &str,
    quantity: f64,
) -> Result<Value, ApiError> {
    let Some((prefix, id)) = source.split_once(':') else {
        return Ok(json!({"skipped":true,"reason":"not_linked"}));
    };
    if !["ct", "cardtrader"].contains(&prefix.to_lowercase().as_str())
        || id.is_empty()
        || !id.chars().all(|c| c.is_ascii_digit())
    {
        return Ok(json!({"skipped":true,"reason":"not_linked"}));
    }
    let fs = FirestoreRest::from_env()
        .ok_or_else(|| ApiError::internal("Firebase Admin credentials are not configured."))?;
    let doc = integration::read_integration_doc(&fs, uid)
        .await
        .map_err(external_error)?;
    if !doc.exists || doc.data["enabled"] != true {
        return Ok(json!({"skipped":true,"reason":"not_connected"}));
    }
    let token = integration::decrypt_integration_token(&fs, uid)
        .await
        .map_err(external_error)?;
    let ct = CardTraderClient::new();
    if quantity.is_finite() && quantity > 0.0 {
        let _ = ct.update_product(&token, id, json!({"quantity":0})).await;
    }
    destroy_result(id, ct.destroy_product(&token, id).await)
}

/// A product CardTrader no longer has (404) is destroyed; any other failure
/// is an error so the outbox retries it. Reporting it as done (Node did) left
/// a deactivated listing for sale on CardTrader for good: the reconcile finds
/// the inactive row by its source and leaves it alone
/// (specs/tla/listing-outbox bugs/ghost-destroy-failure.cfg).
pub fn destroy_result(id: &str, result: Result<Value, pokoin_external::ApiError>) -> Result<Value, ApiError> {
    let gone = format!("{}404", pokoin_external::cardtrader::client::HTTP_ERROR_PREFIX);
    match result {
        Ok(_) => Ok(json!({"ok":true,"productId":id})),
        Err(e) if e.code.as_deref() == Some(gone.as_str()) => Ok(json!({"ok":true,"productId":id,"alreadyGone":true})),
        Err(e) => Err(external_error(e)),
    }
}
pub fn mutation(existing: &Value, body: &Value, status: &str) -> &'static str {
    let qty = body.get("quantityAvailable");
    let next = qty
        .map(number)
        .unwrap_or_else(|| number(&existing["quantity_available"]));
    if status == "sold_out" || (qty.is_some() && next <= 0.0) {
        return "LISTING_SOLD";
    }
    if status == "inactive" {
        return "LISTING_DELETED";
    }
    if status == "paused" {
        return "LISTING_DEACTIVATED";
    }
    if !field(existing, "status", 20).is_empty()
        && existing["status"] != "active"
        && status == "active"
    {
        return "LISTING_REACTIVATED";
    }
    if body.get("pricePkn").is_some() && number(&body["pricePkn"]) != number(&existing["price_pkn"])
    {
        return "LISTING_PRICE_CHANGED";
    }
    if qty.is_some() && next != number(&existing["quantity_available"]) {
        return "LISTING_QUANTITY_CHANGED";
    }
    if body.get("shippingAvailable").is_some() {
        return "LISTING_SHIPPING_ELIGIBILITY_CHANGED";
    }
    "LISTING_UPDATED"
}
pub fn merchant_snapshot(row: &Value) -> Value {
    let mut v = json!({});
    for (dest, keys) in [
        ("id", vec!["id"]),
        ("cardId", vec!["cardId", "card_id"]),
        ("sellerUid", vec!["sellerUid", "seller_uid"]),
        ("sellerName", vec!["sellerName", "seller_name"]),
        ("sellerCountry", vec!["sellerCountry", "seller_country"]),
        ("condition", vec!["condition"]),
        ("language", vec!["language"]),
        ("status", vec!["status"]),
        ("cardName", vec!["cardName", "card_name"]),
        ("cardImageUrl", vec!["cardImageUrl", "card_image_url"]),
        ("setName", vec!["setName", "set_name"]),
        (
            "collectorNumber",
            vec!["collectorNumber", "collector_number"],
        ),
        ("canonicalPath", vec!["canonicalPath", "canonical_path"]),
        ("source", vec!["source"]),
    ] {
        v[dest] = json!(first(row, &keys, 800));
    }
    v["sellerCountry"] = json!(field(&v, "sellerCountry", 40).to_uppercase());
    if v["condition"] == "" {
        v["condition"] = json!("NM");
    }
    if v["status"] == "" {
        v["status"] = json!("active");
    }
    for (dest, keys) in [
        ("pricePkn", ["pricePkn", "price_pkn"]),
        (
            "quantityAvailable",
            ["quantityAvailable", "quantity_available"],
        ),
    ] {
        let n = number(
            row.get(keys[0])
                .or_else(|| row.get(keys[1]))
                .unwrap_or(&Value::Null),
        );
        v[dest] = json_number(if n.is_finite() { n } else { 0.0 });
    }
    for key in ["sealed", "graded"] {
        v[key] = json!(row[key] == true);
    }
    v["shippingAvailable"] =
        json!(row["shippingAvailable"] != false && row["shipping_available"] != false);
    v["reserveAvailable"] =
        json!(row["reserveAvailable"] == true || row["reserve_available"] == true);
    let meta = &row["source_metadata"];
    let gtin = first(meta, &["gtin", "ean", "upc"], 240);
    v["gtin"] = json!(if gtin.is_empty() {
        field(row, "gtin", 240)
    } else {
        gtin
    });
    v["productType"] = json!(first(row, &["productType", "product_type"], 240));
    if v["productType"] == "" {
        v["productType"] = json!(field(meta, "productType", 240));
    }
    v
}
pub fn event(row: &Value, extra: &Value, now: i64) -> Option<Value> {
    let id = field(row, "id", 80);
    if id.is_empty() {
        return None;
    }
    let stamp = first(row, &["updatedAt", "updated_at"], 120);
    let stamp = if stamp.is_empty() {
        now.to_string()
    } else {
        stamp
    };
    let game = first(extra, &["game"], 40);
    let game = if game.is_empty() {
        first(row, &["marketplaceGame", "marketplace_game", "game"], 40)
    } else {
        game
    };
    let game = if game.is_empty() {
        "pokemon".to_string()
    } else {
        game
    };
    let seller = first(extra, &["sellerUid"], 160);
    let seller = if seller.is_empty() {
        first(row, &["sellerUid", "seller_uid"], 160)
    } else {
        seller
    };
    let mutation = first(extra, &["mutation"], 80);
    let mutation = if mutation.is_empty() {
        "LISTING_UPDATED".to_string()
    } else {
        mutation
    };
    Some(
        json!({"type":"listing.changed","aggregateId":id,"idempotencyKey":format!("listing.changed:{id}:{stamp}"),"payload":{"cardId":first(row,&["cardId","card_id"],80),"game":game,"sellerUid":seller,"listingId":id,"quantityAvailable":row.get("quantityAvailable").or_else(||row.get("quantity_available")).cloned().unwrap_or(Value::Null),"status":field(row,"status",20),"mutation":mutation,"merchantListing":merchant_snapshot(row),"wantsCardtrader":extra["wantsCardtrader"]==true,"destroyCardtrader":extra["destroyCardtrader"]==true,"sourceListingId":if field(extra,"sourceListingId",160).is_empty(){first(row,&["sourceListingId","source_listing_id"],160)}else{field(extra,"sourceListingId",160)},"listing":extra.get("cardtraderListing").cloned().unwrap_or(Value::Null),"cardtraderEdit":extra.get("cardtraderEdit").cloned().unwrap_or(Value::Null),"steps":{}}}),
    )
}
fn is_missing_table(error: &sqlx::Error) -> bool {
    error.as_database_error().and_then(|e| e.code()).as_deref() == Some("42P01")
}
pub async fn enqueue(
    tx: &mut Transaction<'_, Postgres>,
    event: Option<Value>,
) -> Result<bool, ApiError> {
    let Some(event) = event else { return Ok(false) };
    sqlx::query("savepoint pokoin_outbox")
        .execute(&mut **tx)
        .await?;
    let inserted = sqlx::query_scalar::<_, i64>(INSERT_SQL)
        .bind(field(&event, "type", 80))
        .bind(field(&event, "aggregateId", 160))
        .bind(&event["payload"])
        .bind(field(&event, "idempotencyKey", 240))
        .fetch_optional(&mut **tx)
        .await;
    match inserted {
        Ok(id) => {
            if let Some(id) = id {
                sqlx::query("select pg_notify('pokoin_outbox', $1)")
                    .bind(id.to_string())
                    .execute(&mut **tx)
                    .await?;
            }
            Ok(true)
        }
        Err(e) => {
            sqlx::query("rollback to savepoint pokoin_outbox")
                .execute(&mut **tx)
                .await?;
            if is_missing_table(&e) {
                Ok(false)
            } else {
                Err(e.into())
            }
        }
    }
}
pub async fn refresh_price(state: &DomainState, card: &str) -> Result<(), ApiError> {
    if !card.trim().is_empty() {
        sqlx::query("select public.refresh_marketplace_blueprint_price_summary($1)")
            .bind(card)
            .execute(state.write_db())
            .await?;
    }
    Ok(())
}
pub fn cache_keys(game: &str, card: &str, seller: &str) -> (Vec<String>, String) {
    let game = if game.is_empty() { "pokemon" } else { game };
    let mut scopes = vec![format!("search:{game}"), format!("home:{game}")];
    if !card.is_empty() {
        scopes.push(format!("card:{game}:{card}"));
    }
    if !seller.is_empty() {
        scopes.push(format!("seller-shop:{seller}"));
    }
    let keys = scopes
        .into_iter()
        .map(|s| format!("pokoin:marketplace:v1:gen:{s}"))
        .collect();
    let home = if game == "pokemon" {
        "pokoin:marketplace:v1:home:react".into()
    } else {
        format!("pokoin:marketplace:v1:home:react:game:{game}")
    };
    (keys, home)
}
pub async fn invalidate(state: &DomainState, game: &str, card: &str, seller: &str) {
    if std::env::var("POKOIN_READ_CACHE").as_deref() == Ok("0") {
        return;
    }
    let Some(mut redis) = state.redis() else {
        return;
    };
    let (keys, home) = cache_keys(game, card, seller);
    for key in keys {
        let _ = redis::cmd("INCR")
            .arg(key)
            .query_async::<i64>(&mut redis)
            .await;
    }
    let _ = redis::cmd("DEL")
        .arg(home)
        .query_async::<i64>(&mut redis)
        .await;
}
/// How long the consumer waits for the read replica before bumping anyway.
pub const REPLICA_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Wait until the read replica has replayed the writer's current WAL position
/// (the event's commit and its price refresh). A generation bumped earlier
/// lets a reader re-cache the replica's old row under the new generation
/// (specs/tla/listing-outbox NoStaleCacheAfterSync). Gives up after
/// REPLICA_WAIT; a read pool that is the writer itself has nothing to wait for.
pub async fn await_replica(state: &DomainState) -> bool {
    let target = match sqlx::query_scalar::<_, String>("select pg_current_wal_lsn()::text")
        .fetch_one(state.write_db())
        .await
    {
        Ok(lsn) => lsn,
        Err(_) => return false,
    };
    let deadline = std::time::Instant::now() + REPLICA_WAIT;
    loop {
        match sqlx::query_scalar::<_, Option<bool>>("select pg_last_wal_replay_lsn() >= $1::pg_lsn")
            .bind(&target)
            .fetch_one(state.read_db())
            .await
        {
            Ok(Some(true)) | Ok(None) => return true,
            Ok(Some(false)) => {}
            Err(_) => return false,
        }
        if std::time::Instant::now() >= deadline {
            tracing::warn!(lsn = %target, "listing sync: replica still behind; bumping read generations anyway");
            return false;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// Copy `payload.game` onto a CardTrader listing that omitted its own game.
/// `listing_game` otherwise defaults to Pokémon and sends Pokémon properties
/// for a Magic / One Piece / … blueprint.
pub fn stamp_listing_game(listing: &Value, game: &str) -> Value {
    let mut listing = listing.clone();
    if !listing.is_object() {
        return listing;
    }
    let current = first(
        &listing,
        &["marketplace_game", "marketplaceGame", "game"],
        40,
    );
    if current.is_empty() {
        let game = game.trim();
        listing["marketplaceGame"] = json!(if game.is_empty() { "pokemon" } else { game });
    }
    listing
}

/// Does this event's own CardTrader push create the product? Pokémon only:
/// it is the one game whose properties are fixed (`push::product_body`).
pub fn outbox_pushes(_payload: &Value) -> bool {
    // Since 2026-10-21 none: a seller's identical copies are one CardTrader
    // product (cardtrader::group), and the seller reconcile (every 10
    // minutes) is the one path that creates or joins it.
    false
}

/// What the CardTrader step does once the push claim was attempted.
#[derive(Debug, PartialEq, Eq)]
pub enum PushPlan {
    /// The row had no source and is now `ct:pending:<event>`: create it.
    Push,
    /// Linked already. Its product is destroyed by whoever saw it off sale:
    /// the deactivation's own event, or the destroy event the link enqueued.
    AlreadyLinked,
    /// Another push of this listing is in doubt; the reconcile links it.
    InDoubt,
    /// The listing row is gone.
    Missing,
}

/// Decide from the claim result and the row's source as it is now.
pub fn push_plan(claimed: bool, current_source: Option<&str>) -> PushPlan {
    match (claimed, current_source) {
        (true, _) => PushPlan::Push,
        (false, None) => PushPlan::Missing,
        (false, Some(source)) if ct_push::is_pending_source(source) => PushPlan::InDoubt,
        (false, Some(_)) => PushPlan::AlreadyLinked,
    }
}

const LINK_PUSH_SQL: &str = "with written as (update public.marketplace_user_listings set source_listing_id = $2, updated_at = now() where id = $1 and source_listing_id = $3 returning *) select to_jsonb(written) as listing from written";

const CLAIM_PUSH_SQL: &str = "update public.marketplace_user_listings set source_listing_id = $2, updated_at = now() where id = $1 and source_listing_id = '' returning id";
const RELEASE_PUSH_SQL: &str = "update public.marketplace_user_listings set source_listing_id = '', updated_at = now() where id = $1 and source_listing_id = $2";

/// The CardTrader push of a listing.changed event, at most once per listing:
/// the row moves from no source to `ct:pending:<event>` before CardTrader is
/// called (two workers, a lease that expired under a slow worker, or a retry
/// after a crash all lose that compare-and-set), and the product is linked over
/// that claim only. A listing deactivated while its push was in flight gets a
/// destroy event (specs/tla/listing-outbox AtMostOncePush, NoGhostProduct).
fn card_of(payload: &Value) -> String {
    field(payload, "cardId", 80)
}

async fn push_cardtrader(state: &DomainState, event_id: i64, seller: &str, payload: &mut Value) -> Result<(), ApiError> {
    let Ok(listing_id) = uuid::Uuid::parse_str(&field(payload, "listingId", 80)) else {
        // No row to claim (never produced by the handlers): the old push.
        let listing = stamp_listing_game(&payload["listing"], &field(payload, "game", 40));
        let pushed = push_listing(state, seller, &listing, true).await?;
        payload["sourceListingId"] = json!(field(&pushed, "sourceListingId", 160));
        payload["steps"]["cardtrader"] = json!("pushed");
        return Ok(());
    };
    let pending = ct_push::pending_source(event_id);
    let claimed = sqlx::query_scalar::<_, uuid::Uuid>(CLAIM_PUSH_SQL)
        .bind(listing_id)
        .bind(&pending)
        .fetch_optional(state.write_db())
        .await?
        .is_some();
    let current = if claimed {
        None
    } else {
        sqlx::query_scalar::<_, String>("select source_listing_id from public.marketplace_user_listings where id = $1")
            .bind(listing_id)
            .fetch_optional(state.write_db())
            .await?
    };
    let plan = push_plan(claimed, current.as_deref());
    if plan != PushPlan::Push {
        payload["sourceListingId"] = json!(current.unwrap_or_default());
        payload["steps"]["cardtrader"] = json!(match plan {
            PushPlan::InDoubt => "push_in_doubt",
            PushPlan::Missing => "listing_missing",
            _ => "already_linked",
        });
        return Ok(());
    }
    let fs = FirestoreRest::from_env()
        .ok_or_else(|| ApiError::internal("Firebase Admin credentials are not configured."))?;
    let ct = CardTraderClient::new();
    let listing = stamp_listing_game(&payload["listing"], &field(payload, "game", 40));
    payload["listing"] = listing.clone();
    let editable = blueprint_editable_properties(state, &listing).await?;
    match ct_push::push_product_outcome_for(
        &fs,
        &ct,
        seller,
        &listing,
        Some(state.write_db()),
        editable.as_deref(),
    )
    .await
    {
        PushOutcome::Created(pushed) => {
            let source = field(&pushed, "sourceListingId", 160);
            // Link over our claim and, when the listing went off sale while
            // CardTrader created it (or the claim is gone), queue its destroy
            // in the same transaction: an event of its own, retried by the
            // outbox, so it outlives this worker and its lease.
            let mut tx = state.write_db().begin().await?;
            let linked: Option<Value> = sqlx::query_scalar(LINK_PUSH_SQL)
                .bind(listing_id)
                .bind(&source)
                .bind(&pending)
                .fetch_optional(&mut *tx)
                .await?;
            let off_sale = linked.as_ref().is_none_or(|row| ct_push::off_sale(&field(row, "status", 20)));
            // Repriced while CardTrader created it: an edit of a pending push
            // sends nothing, so queue the new price as an edit of the product
            // now (edit_cardtrader sends the ask that nets it).
            if let Some(row) = linked.as_ref().filter(|_| !off_sale) {
                let sent = number(&payload["listing"]["pricePkn"]);
                let now = number(&row["price_pkn"]);
                if sent.is_finite() && now.is_finite() && now > 0.0 && (sent - now).abs() >= 0.5 {
                    let product_id = source.trim_start_matches("ct:").to_string();
                    let reprice = event(
                        row,
                        &json!({"game": field(payload, "game", 40), "sellerUid": seller, "mutation": "LISTING_PRICE_CHANGED",
                                "sourceListingId": source, "cardtraderEdit": {"productId": product_id, "pricePkn": json_number(now)}}),
                        state.now_ms(),
                    );
                    enqueue(&mut tx, reprice).await?;
                }
            }
            if off_sale {
                let row = linked.clone().unwrap_or_else(|| json!({"id": listing_id.to_string(), "card_id": card_of(payload), "seller_uid": seller}));
                let destroy = event(
                    &row,
                    &json!({"game": field(payload, "game", 40), "sellerUid": seller, "mutation": "LISTING_DELETED",
                            "destroyCardtrader": true, "sourceListingId": source}),
                    state.now_ms(),
                );
                enqueue(&mut tx, destroy).await?;
            }
            tx.commit().await?;
            if let Some(row) = &linked {
                let qty = row["quantity_available"].as_i64().unwrap_or(0) as i32;
                ct_push::upsert_push_link(
                    state.write_db(),
                    seller,
                    &listing,
                    &pushed,
                    listing_id,
                    seller,
                    qty,
                )
                .await
                .map_err(external_error)?;
            }
            payload["sourceListingId"] = json!(source);
            payload["steps"]["cardtrader"] = json!(if off_sale { "pushed_destroy_queued" } else { "pushed" });
            Ok(())
        }
        PushOutcome::Rejected(error) => {
            // Nothing was created: free the claim so a retry pushes again.
            sqlx::query(RELEASE_PUSH_SQL)
                .bind(listing_id)
                .bind(&pending)
                .execute(state.write_db())
                .await?;
            Err(external_error(error))
        }
        // The product may exist: keep ct:pending:<event>. The reconcile links
        // it by user_data_field; a retry never pushes a second one.
        PushOutcome::InDoubt(error) => Err(external_error(error)),
    }
}

/// What a seller's edit of a CardTrader-linked listing changes on its product:
/// `{"productId", "pricePkn"?, "quantityDelta"?}`. `before` is the row as it
/// was under the update's row lock, `after` the row the update wrote. `None`
/// when nothing goes to CardTrader: not linked (or its push still pending),
/// the link itself changed, the listing went off sale (its destroy covers
/// that), or neither price nor quantity moved.
///
/// Quantity goes as the change, never the new total: CardTrader stock is the
/// seller's, and an absolute write would undo a CardTrader sale or restock
/// that Pokoin has not seen yet (docs/CARDTRADER_SELLER_SYNC.md).
pub fn cardtrader_edit(before: &Value, after: &Value) -> Option<Value> {
    let source = field(before, "source_listing_id", 160);
    let product = parse_ct_product_id(&source);
    if product.is_empty() || field(after, "source_listing_id", 160) != source {
        return None;
    }
    let qty = number(&after["quantity_available"]);
    if ct_push::off_sale(&field(after, "status", 20)) || !(qty > 0.0) {
        return None;
    }
    let mut edit = json!({ "productId": product });
    let price = number(&after["price_pkn"]);
    if price.is_finite() && price > 0.0 && price != number(&before["price_pkn"]) {
        edit["pricePkn"] = json_number(price);
    }
    let delta = qty - number(&before["quantity_available"]);
    if delta.is_finite() && delta != 0.0 {
        edit["quantityDelta"] = json!(delta as i64);
    }
    (edit.get("pricePkn").is_some() || edit.get("quantityDelta").is_some()).then_some(edit)
}

/// Did this edit change a facet CardTrader's product carries: condition,
/// language, the finish (foil_state or reverse), first edition, signed,
/// altered or graded? Compared by [`facet_key_of_row`], the same normalised
/// key the product is built with and a seller's copies are grouped by, so
/// `NM`→`nm` and an empty→default are no change. Two spellings of one
/// CardTrader value (`JP` and `JA`) do read as one: the write is a PUT of
/// absolute property values, so a repeated one changes nothing.
pub fn facets_changed(before: &Value, after: &Value) -> bool {
    facet_key_of_row(before) != facet_key_of_row(after)
}

/// The CardTrader product a facet edit has to be written to: `Some(product_id)`
/// when the listing is linked (its push not still pending), the link itself did
/// not change, the listing stays on sale, and a facet changed. Unlike a price
/// edit, a facet edit is never queued: it goes to CardTrader inside the save
/// (`handlers::listings::update_listing_guarded`), so the seller learns that
/// CardTrader cannot take it. A copy that shares its product with live siblings
/// is not one of these: `group_leave` takes it out of the group instead, and the
/// reconcile pushes it again with its new facets.
pub fn facets_to_push(before: &Value, after: &Value) -> Option<String> {
    let source = field(before, "source_listing_id", 160);
    let product = parse_ct_product_id(&source);
    if product.is_empty() || field(after, "source_listing_id", 160) != source {
        return None;
    }
    let qty = number(&after["quantity_available"]);
    if ct_push::off_sale(&field(after, "status", 20)) || !qty.is_finite() || qty <= 0.0 {
        return None;
    }
    facets_changed(before, after).then_some(product)
}

/// A listing that shares its CardTrader product with identical copies
/// (`siblings` other live members, pokoin_external::cardtrader::group) and
/// goes off sale, changes price or changes a facet leaves the group instead:
/// its copies come off the product (`quantityDelta`, an increment), the caller
/// clears its source, and the seller reconcile pushes it again into the group
/// of its new price and facets. The product stays for the other copies: never
/// deleted, never repriced or refaceted for one of them.
pub fn group_leave(before: &Value, after: &Value, siblings: i64) -> Option<Value> {
    let source = field(before, "source_listing_id", 160);
    let product = parse_ct_product_id(&source);
    if siblings <= 0 || product.is_empty() || field(after, "source_listing_id", 160) != source {
        return None;
    }
    let qty = number(&after["quantity_available"]);
    let off = ct_push::off_sale(&field(after, "status", 20)) || !(qty > 0.0);
    let price = number(&after["price_pkn"]);
    let repriced = price.is_finite() && price > 0.0 && (price - number(&before["price_pkn"])).abs() >= 0.005;
    if !off && !repriced && !facets_changed(before, after) {
        return None;
    }
    let mut edit = json!({ "productId": product, "leaveGroup": true });
    let held = number(&before["quantity_available"]);
    if held.is_finite() && held >= 1.0 {
        edit["quantityDelta"] = json!(-(held as i64));
    }
    Some(edit)
}

/// Live members of a product other than this listing (`$1` seller, `$2`
/// source, `$3` the listing). A paused listing is off sale, so it is not a live
/// member: only `active` rows count.
pub const SIBLINGS_SQL: &str = "select count(*)::bigint from public.marketplace_user_listings where seller_uid = $1 and source_listing_id = $2 and id <> $3 and status = 'active'";
/// The listing leaves its group: no product until the reconcile pushes it again.
pub const LEAVE_GROUP_SQL: &str = "update public.marketplace_user_listings set source_listing_id = '' where id = $1 and source_listing_id = $2";
/// The product's link row named the listing that left: it passes to the
/// oldest member still on the product (`$3` seller), or goes when none is.
pub const HAND_OVER_LINK_SQL: &str = "with next as (select id from public.marketplace_user_listings where seller_uid = $3 and source_listing_id = $2 and id <> $1 and status = 'active' order by created_at, id limit 1) \
     update public.marketplace_cardtrader_product_links set listing_id = (select id from next), updated_at = now() \
     where listing_id = $1 and 'ct:' || ct_product_id = $2 and exists (select 1 from next)";
pub const DROP_LEFT_LINK_SQL: &str = "delete from public.marketplace_cardtrader_product_links where listing_id = $1 and 'ct:' || ct_product_id = $2";

/// What one CardTrader write of an edit did.
#[derive(Debug)]
pub enum EditOutcome {
    Applied,
    /// CardTrader no longer has the product (404).
    Gone,
    /// Answered and refused (another 4xx, a rejected token): nothing changed.
    Refused(pokoin_external::ApiError),
    /// No answer, or a 5xx: it may have been applied.
    InDoubt(pokoin_external::ApiError),
}

impl EditOutcome {
    pub fn of(result: Result<Value, pokoin_external::ApiError>) -> Self {
        let gone = format!("{}404", ct_client::HTTP_ERROR_PREFIX);
        match result {
            Ok(_) => Self::Applied,
            Err(e) if e.code.as_deref() == Some(gone.as_str()) => Self::Gone,
            Err(e) if ct_client::write_in_doubt(&e) => Self::InDoubt(e),
            Err(e) => Self::Refused(e),
        }
    }

    /// The `steps` label; refusals and doubts are logged (no token, no body).
    fn settle(self, write: &str, seller: &str, product: &str) -> &'static str {
        let (label, error) = match &self {
            Self::Applied => return "updated",
            Self::Gone => return "gone",
            Self::Refused(e) => ("refused", e),
            Self::InDoubt(e) => ("in_doubt", e),
        };
        tracing::warn!(msg = "cardtrader_edit_not_applied", write, seller, product, outcome = label, error = %error.message);
        label
    }
}

/// Outbox step markers written to the event row as they happen, so a retry,
/// or a second worker whose lease expired, sees them even when the attempt
/// that wrote them failed afterwards.
#[async_trait::async_trait]
pub trait StepMarks: Send + Sync {
    /// Set `steps.<step>` only while it is unset. False: it was already set.
    async fn claim(&self, step: &str, value: &str) -> Result<bool, ApiError>;
    async fn mark(&self, step: &str, value: &str) -> Result<(), ApiError>;
    /// The seller's CardTrader channel, for the ask a price edit sends
    /// using Zero and Pokoin profile VAT. The outbox can also look up the tier.
    async fn channel(&self, integration_data: &Value) -> pokoin_external::ct_fees::Channel {
        pokoin_external::ct_fees::seller_channel(integration_data)
    }
}

const MARK_STEP_SQL: &str = "update public.marketplace_outbox set payload = jsonb_set(payload, '{steps}', coalesce(payload->'steps', '{}'::jsonb) || jsonb_build_object($2::text, $3::text)) where id = $1";
const CLAIM_STEP_SQL: &str = "update public.marketplace_outbox set payload = jsonb_set(payload, '{steps}', coalesce(payload->'steps', '{}'::jsonb) || jsonb_build_object($2::text, $3::text)) where id = $1 and coalesce(payload->'steps'->$2::text, 'null'::jsonb) = 'null'::jsonb returning id";

struct OutboxMarks<'a> {
    db: &'a sqlx::PgPool,
    id: i64,
}

#[async_trait::async_trait]
impl StepMarks for OutboxMarks<'_> {
    async fn claim(&self, step: &str, value: &str) -> Result<bool, ApiError> {
        let claimed = sqlx::query_scalar::<_, i64>(CLAIM_STEP_SQL)
            .bind(self.id)
            .bind(step)
            .bind(value)
            .fetch_optional(self.db)
            .await?;
        Ok(claimed.is_some())
    }
    async fn mark(&self, step: &str, value: &str) -> Result<(), ApiError> {
        sqlx::query(MARK_STEP_SQL).bind(self.id).bind(step).bind(value).execute(self.db).await?;
        Ok(())
    }
    async fn channel(&self, integration_data: &Value) -> pokoin_external::ct_fees::Channel {
        pokoin_external::ct_fees::resolve_seller_channel_pool(self.db, integration_data).await
    }
}

/// `steps.cardtraderQuantity` while its increment is out. An attempt that
/// finds it never sends again: the increment is not idempotent.
pub const SENDING: &str = "sending";

/// Send a seller's edit (`payload.cardtraderEdit`) to the linked CardTrader
/// product, when the seller chose `pokoin_to_ct` or `both`:
///
/// - price: `PUT /products/:id {"price"}`, the push's EUR conversion. It is
///   absolute, so a write in doubt is an error the outbox retries.
/// - quantity: `POST /products/:id/increment` with the change, the way a
///   Pokoin sale takes stock off. Claimed on the event row first; a write in
///   doubt is never sent again (`in_doubt`): sending it twice would add or
///   take stock the seller does not have. The reconcile then copies
///   CardTrader's quantity onto the listing.
///
/// A 404 (`gone`) or another refusal (`refused`) is final: retrying cannot
/// change CardTrader's answer, and the reconcile settles the listing.
pub async fn edit_cardtrader(
    fs: &dyn FirestoreStore,
    ct: &CardTraderClient,
    marks: &dyn StepMarks,
    seller: &str,
    payload: &mut Value,
) -> Result<(), ApiError> {
    let edit = payload["cardtraderEdit"].clone();
    let product = field(&edit, "productId", 80);
    let doc = integration::read_pricing_doc(fs, seller)
        .await
        .map_err(external_error)?;
    if let Some(reason) = link::edit_skip_reason(&doc) {
        payload["steps"]["cardtraderEdit"] = json!(reason);
        return Ok(());
    }
    let token = integration::token_from_doc(&doc).map_err(external_error)?;
    if edit.get("pricePkn").is_some() && payload["steps"]["cardtraderPrice"].is_null() {
        // The ask that nets the Pokoin price after this seller's commission.
        let channel = marks.channel(&doc.data).await;
        let label = match ct_push::price_body(number(&edit["pricePkn"]), channel) {
            None => "invalid_price",
            Some(body) => match EditOutcome::of(ct.update_product(&token, &product, body).await) {
                EditOutcome::InDoubt(e) => return Err(external_error(e)),
                outcome => outcome.settle("price", seller, &product),
            },
        };
        payload["steps"]["cardtraderPrice"] = json!(label);
    }
    let delta = edit["quantityDelta"].as_i64().unwrap_or(0);
    let sent = field(&payload["steps"], "cardtraderQuantity", 40);
    if delta != 0 && (sent.is_empty() || sent == SENDING) {
        let label = if sent == SENDING || !marks.claim("cardtraderQuantity", SENDING).await? {
            // An earlier attempt sent it and never learned the answer, or
            // another worker is sending it now.
            "in_doubt"
        } else {
            payload["steps"]["cardtraderQuantity"] = json!(SENDING);
            EditOutcome::of(ct.increment_product(&token, &product, delta).await).settle("quantity", seller, &product)
        };
        marks.mark("cardtraderQuantity", label).await?;
        payload["steps"]["cardtraderQuantity"] = json!(label);
    }
    payload["steps"]["cardtraderEdit"] = json!("done");
    Ok(())
}

/// What Pokoin tells the seller when CardTrader no longer has the product.
pub const GONE_FACETS: &str = "The CardTrader product no longer exists; the next sync relinks it.";

/// What the facet half of a save did.
///
/// A facet says what the CardTrader product *is*, so unlike a price it is not
/// queued: it is written inside the seller's request and CardTrader's answer
/// becomes that request's answer. [`push_saved_facets`] returns `Err` for the
/// two outcomes that mean Pokoin and CardTrader would disagree (a refusal, no
/// answer) and the caller's transaction rolls back; `Skipped` and `Gone` are
/// the cases where the Pokoin save is right on its own.
#[derive(Debug)]
pub enum FacetWrite {
    /// CardTrader's product carries the new facets now.
    Applied,
    /// CardTrader was never asked, for the reason [`link::edit_skip_reason`]
    /// gives: not connected, 1-Day Ready, or the seller chose import-only. The
    /// same skips the price and quantity sync takes.
    Skipped(&'static str),
    /// CardTrader has no such product: the row is saved and the next sync
    /// relinks it.
    Gone,
}

impl FacetWrite {
    /// The `cardtrader` key of the save's answer. `None` when CardTrader was
    /// skipped by the seller's own settings: their answer stays exactly what a
    /// price edit gives them today.
    pub fn answer(&self) -> Option<Value> {
        match self {
            Self::Applied => Some(json!({ "ok": true, "facets": "updated" })),
            Self::Gone => Some(json!({ "ok": false, "error": GONE_FACETS })),
            Self::Skipped(_) => None,
        }
    }
}

/// `meta` key of [`refused_error`]: the code the refused request carried
/// (`cardtrader_http_429`, `cardtrader_http_422`, `cardtrader_token_rejected`),
/// which the refusal message does not repeat.
pub const REFUSAL_CODE: &str = "cardtraderCode";

/// CardTrader answered and said no, so Pokoin changes nothing. The message
/// says so in the seller's words: they have to pick another value, retrying
/// this one would be refused again. The code of that answer rides along in
/// `meta`, so a caller can still tell a rate limit from a verdict.
fn refused_error(message: &str, code: Option<&str>) -> ApiError {
    let refusal = ApiError::conflict(format!(
        "CardTrader refused the change: {}. Nothing was changed.",
        message.trim_end_matches('.')
    ))
    .with_code("cardtrader_refused");
    match code {
        Some(code) => {
            let mut meta = json!({});
            meta[REFUSAL_CODE] = json!(code);
            refusal.with_meta(meta)
        }
        None => refusal,
    }
}

/// Ask CardTrader to rewrite one product's facets, and turn its answer into
/// what the seller's save answers (`docs/CARDTRADER_SELLER_SYNC.md`).
///
/// The caller read `doc` and [`link::edit_skip_reason`] left it undecided
/// whether Pokoin writes for this seller ([`push_saved_facets`]): nothing here
/// re-decides it, so a seller Pokoin never writes for is never asked and never
/// refused over a facet nobody is waiting on.
#[allow(clippy::result_large_err)]
pub async fn push_facets(
    ct: &CardTraderClient,
    seller: &str,
    product: &str,
    doc: &FirestoreDoc,
    body: &Value,
) -> Result<FacetWrite, ApiError> {
    let token = integration::token_from_doc(doc)
        .map_err(|error| refused_error(&error.message, error.code.as_deref()))?;
    match EditOutcome::of(ct.update_product(&token, product, body.clone()).await) {
        EditOutcome::Applied => Ok(FacetWrite::Applied),
        EditOutcome::Gone => {
            tracing::warn!(msg = "cardtrader_facet_product_gone", seller, product);
            Ok(FacetWrite::Gone)
        }
        EditOutcome::Refused(error) => {
            tracing::warn!(msg = "cardtrader_facet_refused", seller, product, error = %error.message);
            Err(refused_error(&error.message, error.code.as_deref()))
        }
        EditOutcome::InDoubt(error) => {
            tracing::warn!(msg = "cardtrader_facet_unreachable", seller, product, error = %error.message);
            Err(ApiError::new(
                axum::http::StatusCode::BAD_GATEWAY,
                "CardTrader did not answer, so nothing was changed. Try again.",
            )
            .with_code("cardtrader_unreachable"))
        }
    }
}

/// Whether Pokoin writes this seller's listings to CardTrader, decided from
/// their integration document before any facet mapping or request.
///
/// `Err` when the document cannot be read: whether this seller's edit goes to
/// CardTrader at all comes from it, so without it we cannot promise either
/// way and nothing is saved.
#[allow(clippy::result_large_err)]
async fn seller_writes_to_cardtrader(
    fs: &dyn FirestoreStore,
    seller: &str,
    product: &str,
) -> Result<FirestoreDoc, ApiError> {
    integration::read_integration_doc(fs, seller).await.map_err(|error| {
        tracing::warn!(msg = "cardtrader_facet_integration_unreadable", seller, product, error = %error.message);
        ApiError::unavailable(
            "Pokoin could not read your CardTrader connection, so nothing was changed. Try again.",
        )
        .with_code("cardtrader_integration_unreadable")
    })
}

/// A facet the mapping cannot express is refused before anything is sent: the
/// seller's own value is the problem, so 422 with the message the mapping gave
/// (`push::facet_body`).
fn facet_mapping_error(error: pokoin_external::ApiError) -> ApiError {
    let code = error
        .code
        .unwrap_or_else(|| "cardtrader_facet_unsupported".to_string());
    ApiError::new(axum::http::StatusCode::UNPROCESSABLE_ENTITY, error.message).with_code(code)
}

/// `editable_properties` of this row's blueprint, for a game other than
/// Pokémon, whose facet names and values come from its blueprint row
/// (`marketplace_<game>.cardtrader_blueprints`). `None` when there is nothing
/// to map with: Pokémon needs no row, and a satellite catalog that is not
/// mounted here or has no such blueprint leaves [`push_saved_facets`] undecided —
/// `facet_body` refuses then, exactly as a create does
/// (`push::product_body_for_game`).
#[allow(clippy::result_large_err)]
async fn blueprint_editable_properties(
    state: &DomainState,
    row: &Value,
) -> Result<Option<Vec<Value>>, ApiError> {
    let game = ct_push::listing_game(row);
    if game == "pokemon" {
        return Ok(None);
    }
    let Some(sql) = link::blueprint_properties_sql(&game) else {
        return Ok(None);
    };
    let Some(blueprint) = ct_push::blueprint(&field(row, "card_id", 80)) else {
        return Ok(None);
    };
    let Some(pools) = state.game_pools(&game).await else {
        return Ok(None);
    };
    let found = sqlx::query(&sql)
        .bind(vec![blueprint])
        .fetch_optional(&pools.read)
        .await?;
    let Some(found) = found else { return Ok(None) };
    let properties: Option<Value> = found.try_get("editable_properties")?;
    Ok(properties.and_then(|value| value.as_array().cloned()))
}

/// The facet half of a listing save, for a listing that stands alone on its
/// product (`siblings == 0`, so no [`group_leave`] took it out of a shared
/// one): map the row's facets onto a product body and write it to CardTrader
/// while the row lock is still held and before the transaction commits.
///
/// `Ok(None)` is every edit that changed no facet of a linked, on-sale
/// listing: the price and quantity still follow through the outbox, which
/// never carries properties.
///
/// The seller's own settings come first: a facet Pokoin is never going to send
/// is never mapped, so a value CardTrader does not carry cannot refuse a seller
/// it is not connected as ([`link::edit_skip_reason`]).
#[allow(clippy::result_large_err)]
pub async fn push_saved_facets(
    state: &DomainState,
    seller: &str,
    before: &Value,
    row: &Value,
) -> Result<Option<FacetWrite>, ApiError> {
    let Some(product) = facets_to_push(before, row) else {
        return Ok(None);
    };
    let (fs, ct) = state.cardtrader_access()?;
    let doc = seller_writes_to_cardtrader(fs.as_ref(), seller, &product).await?;
    if let Some(reason) = link::edit_skip_reason(&doc) {
        return Ok(Some(FacetWrite::Skipped(reason)));
    }
    let editable = blueprint_editable_properties(state, row).await?;
    let body =
        ct_push::facet_body(before, row, editable.as_deref()).map_err(facet_mapping_error)?;
    push_facets(&ct, seller, &product, &doc, &body)
        .await
        .map(Some)
}

pub async fn apply_event(state: &DomainState, event_id: i64, payload: &mut Value) -> Result<(), ApiError> {
    let card = field(payload, "cardId", 80);
    let game = field(payload, "game", 40);
    let seller = field(payload, "sellerUid", 160);
    if payload["steps"]["price"] != true && !card.is_empty() {
        refresh_price(state, &card).await?;
        payload["steps"]["price"] = json!(true);
    }
    // The outbox consumer only bumps card/search; the request already bumped
    // home and seller-shop generations when it committed the mutation.
    if std::env::var("POKOIN_READ_CACHE").as_deref() != Ok("0") {
        if let Some(mut redis) = state.redis() {
            await_replica(state).await;
            let game = if game.is_empty() { "pokemon" } else { &game };
            for scope in [format!("card:{game}:{card}"), format!("search:{game}")] {
                let _ = redis::cmd("INCR")
                    .arg(format!("pokoin:marketplace:v1:gen:{scope}"))
                    .query_async::<i64>(&mut redis)
                    .await;
            }
        }
    }
    pokoin_api_common::live::publish_listing(
        Some(&card),
        payload["listingId"].as_str(),
        Some(&seller),
        payload["quantityAvailable"].as_f64(),
        payload["status"].as_str(),
    );
    payload["steps"]["publishedAt"] = json!(state.now_ms());
    // Seller API event log and webhook queue. One insert here; delivery is
    // the seller_api worker, so a slow receiver never holds this outbox.
    if payload["steps"]["sellerApi"] != true {
        crate::seller_api::log_listing_event(state, event_id, payload).await?;
        payload["steps"]["sellerApi"] = json!(true);
    }
    // TCGplayer (and later channels). Missing tables mean the feature is off;
    // any other database error retries with the outbox. The step flag keeps a
    // retry of this same event from enqueueing twice.
    if payload["steps"]["tcgplayer"] != true {
        match crate::channel_sync::enqueue_for_event(state, payload).await {
            Err(error) if error.code.as_deref() == Some("channel_sync_disabled") => {}
            Err(error) => return Err(error),
            Ok(()) => payload["steps"]["tcgplayer"] = json!(true),
        }
    }
    // The seller's stored shop book is rebuilt behind this, not by a visitor.
    crate::handlers::seller_book::kick_seller(state, &seller);
    if payload["wantsCardtrader"] == true && payload["steps"]["cardtrader"].is_null() {
        if !outbox_pushes(payload) {
            // The seller reconcile lists every game (link.rs push_unlisted):
            // one create path, which groups identical copies into one product.
            payload["steps"]["cardtrader"] = json!("reconcile_push");
        } else if field(payload, "sourceListingId", 160).is_empty() {
            push_cardtrader(state, event_id, &seller, payload).await?;
        } else {
            payload["steps"]["cardtrader"] = json!("already_linked");
        }
    }
    // A listing taken off sale loses its product below instead.
    if payload["cardtraderEdit"].is_object()
        && payload["steps"]["cardtraderEdit"].is_null()
        && payload["destroyCardtrader"] != true
    {
        let fs = FirestoreRest::from_env()
            .ok_or_else(|| ApiError::internal("Firebase Admin credentials are not configured."))?;
        let marks = OutboxMarks { db: state.write_db(), id: event_id };
        edit_cardtrader(&fs, &CardTraderClient::new(), &marks, &seller, payload).await?;
    }
    if payload["destroyCardtrader"] == true
        && !field(payload, "sourceListingId", 160).is_empty()
        && payload["steps"]["destroyed"] != true
    {
        let _ = destroy_product(
            state,
            &seller,
            &field(payload, "sourceListingId", 160),
            number(&payload["quantityAvailable"]),
        )
        .await?;
        payload["steps"]["destroyed"] = json!(true);
    }
    Ok(())
}
static DRAINING: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
struct DrainGuard;
impl Drop for DrainGuard {
    fn drop(&mut self) {
        DRAINING.store(false, Ordering::Release);
    }
}
pub async fn drain_once(state: &DomainState) -> Result<bool, ApiError> {
    if DRAINING.swap(true, Ordering::AcqRel) {
        return Ok(false);
    }
    let _guard = DrainGuard;
    let row = sqlx::query(CLAIM_SQL)
        .fetch_optional(state.write_db())
        .await?;
    let Some(row) = row else { return Ok(false) };
    let id: i64 = row.try_get("id")?;
    let attempts: i32 = row.try_get("attempts").unwrap_or(0);
    let mut payload: Value = row.try_get("payload")?;
    let result = if row.try_get::<String, _>("event_type")? == "listing.changed" {
        apply_event(state, id, &mut payload).await
    } else {
        Ok(())
    };
    match result {
        Ok(()) => {
            sqlx::query("update public.marketplace_outbox set processed_at = now(), last_error = null, payload = coalesce($2::jsonb, payload) where id = $1").bind(id).bind(payload).execute(state.write_db()).await?;
            Ok(true)
        }
        Err(e) => {
            if attempts >= MAX_ATTEMPTS {
                // CLAIM_SQL never picks it again (Node logged the same line).
                tracing::warn!(msg = "pokoin_sync_dead_letter", id, attempts, error = %e.message);
            }
            // Keep the steps this attempt finished: steps are marked only after
            // they took effect, and writing the claimed payload back would
            // erase a marker written mid-attempt (`steps.cardtraderQuantity`),
            // letting the retry send a CardTrader increment twice.
            sqlx::query("update public.marketplace_outbox set last_error = $2, payload = coalesce($3::jsonb, payload) where id = $1").bind(id).bind(e.message.chars().take(500).collect::<String>()).bind(&payload).execute(state.write_db()).await?;
            Ok(false)
        }
    }
}
pub fn kick(state: &DomainState) {
    if std::env::var("POKOIN_LISTING_SYNC_WORKER").as_deref() == Ok("0") {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(e) = drain_once(&state).await {
            tracing::warn!(error=%e,"listing sync failed");
        }
    });
}
pub fn start(state: &DomainState) {
    if cfg!(test)
        || std::env::var("POKOIN_LISTING_SYNC_WORKER").as_deref() == Ok("0")
        || std::env::var("NODE_TEST_CONTEXT").is_ok()
        || std::env::var("POKOIN_SYNC_CONSUMER").as_deref() == Ok("0")
        || STARTED.swap(true, Ordering::AcqRel)
    {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(250));
        loop {
            interval.tick().await;
            let _ = drain_once(&state).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listing_deleted_event_keeps_the_row_game_when_extra_omits_it() {
        let row = json!({
            "id": "11111111-1111-1111-1111-111111111111",
            "card_id": "801678",
            "marketplace_game": "magic",
            "seller_uid": "seller-1",
            "status": "inactive",
            "quantity_available": 1,
            "updated_at": "2026-12-20T00:00:00Z",
        });
        let event = event(
            &row,
            &json!({"sellerUid": "seller-1", "mutation": "LISTING_DELETED", "destroyCardtrader": true}),
            1,
        )
        .expect("event");
        assert_eq!(event["payload"]["game"], "magic");
        assert_eq!(event["payload"]["mutation"], "LISTING_DELETED");
    }

    #[test]
    fn listing_created_event_keeps_magic_on_the_cardtrader_listing() {
        let row = json!({
            "id": "11111111-1111-1111-1111-111111111111",
            "card_id": "801678",
            "marketplace_game": "magic",
            "seller_uid": "seller-1",
            "status": "active",
            "quantity_available": 1,
        });
        let listing = json!({"id": row["id"], "cardId": "801678", "marketplaceGame": "magic"});
        let event = event(
            &row,
            &json!({
                "game": "magic",
                "sellerUid": "seller-1",
                "mutation": "LISTING_CREATED",
                "wantsCardtrader": true,
                "cardtraderListing": listing,
            }),
            1,
        )
        .expect("event");
        assert_eq!(event["payload"]["game"], "magic");
        assert_eq!(event["payload"]["listing"]["marketplaceGame"], "magic");
    }

    #[test]
    fn stamp_listing_game_fills_a_missing_game_from_the_payload() {
        let listing = json!({"cardId": "801678", "pricePkn": 8176});
        let stamped = stamp_listing_game(&listing, "magic");
        assert_eq!(stamped["marketplaceGame"], "magic");
        assert_eq!(ct_push::listing_game(&stamped), "magic");
        let already = stamp_listing_game(&json!({"marketplaceGame": "one_piece"}), "magic");
        assert_eq!(already["marketplaceGame"], "one_piece");
    }
}

#[cfg(test)]
mod off_sale_tests {
    use super::{cardtrader_edit, facets_to_push, group_leave};
    use serde_json::{json, Value};

    /// A linked listing, then the same listing paused: still linked to the
    /// same product, same copies, same price — only the status moved.
    fn linked_pair(after_status: &str) -> (Value, Value) {
        let before = json!({
            "source_listing_id": "ct:123456",
            "status": "active",
            "quantity_available": 3,
            "price_pkn": 400,
            "card_id": "220962",
            "condition": "NM",
            "language": "EN",
        });
        let mut after = before.clone();
        after["status"] = json!(after_status);
        (before, after)
    }

    /// Pausing is off sale: no CardTrader edit, no facet push, and the copy
    /// leaves its group (its copies come off the product) when it shares one.
    #[test]
    fn pausing_a_linked_listing_is_off_sale() {
        let (before, after) = linked_pair("paused");
        assert_eq!(cardtrader_edit(&before, &after), None);
        assert_eq!(facets_to_push(&before, &after), None);
    }

    /// A paused copy that shares its product leaves the group: `quantityDelta`
    /// is its held copies, negative, so the product keeps the live siblings.
    #[test]
    fn pausing_a_shared_listing_leaves_the_group() {
        let (before, after) = linked_pair("paused");
        let leave = group_leave(&before, &after, 2).expect("a paused copy leaves the group");
        assert_eq!(leave["productId"], json!("123456"));
        assert_eq!(leave["leaveGroup"], json!(true));
        assert_eq!(leave["quantityDelta"], json!(-3));
    }

    /// A paused copy standing alone on its product has no siblings to hand the
    /// product to, so it does not leave a group — the caller destroys it.
    #[test]
    fn pausing_a_standalone_listing_does_not_leave_a_group() {
        let (before, after) = linked_pair("paused");
        assert_eq!(group_leave(&before, &after, 0), None);
    }
}
