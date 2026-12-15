//! CardTrader webhook — native port of `_cardtrader_webhook_core.js` and
//! `cardtrader-webhook.js`. Raw-body HMAC-SHA256 verification, cause
//! filtering, Firestore idempotency claims, writer-pool decrements,
//! cancellation restore, and the 1-Day Ready channel.

use serde_json::{json, Value};

use crate::cardtrader::integration as ct_integration;
use crate::cardtrader::sync_core::{public_card_id_from_blueprint, sale_items_by_product};
use crate::db::DbPools;
use crate::error::{clean_text, clean_text_value, i64_field, ApiError, ApiResult};
use crate::firebase::FirestoreStore;

pub const EVENTS_COLLECTION: &str = "cardtrader_webhook_events";
pub const SALES_COLLECTION: &str = "marketplace_sales";

pub fn event_doc_id(uid: &str, order_id: &str, order_item_id: &str) -> String {
    format!("{}_{}_{}", clean_text(Some(uid), 80), clean_text(Some(order_id), 40), clean_text(Some(order_item_id), 40))
}

/// JS `??`: an explicit JSON null falls through to the next key.
fn present(value: Option<&Value>) -> Option<&Value> {
    value.filter(|v| !v.is_null())
}

/// `itemProductId`: the first non-null id, as text. CardTrader sends product
/// ids as JSON numbers; reading them with `as_str()` returned "" so no webhook
/// sale ever found its `ct:<id>` listing (the 2026-10-09 bug class).
pub fn item_product_id(item: &Value) -> String {
    let product = item.get("product").filter(|v| v.is_object());
    clean_text(
        present(item.get("product_id"))
            .or_else(|| present(item.get("productId")))
            .or_else(|| present(item.get("seller_product_id")))
            .or_else(|| present(item.get("sellerProductId")))
            .or_else(|| present(product.and_then(|p| p.get("id"))))
            .or_else(|| present(product.and_then(|p| p.get("product_id"))))
            .or_else(|| present(product.and_then(|p| p.get("productId"))))
            .and_then(crate::error::scalar_text)
            .as_deref(),
        80,
    )
}

pub fn item_user_data_field(item: &Value) -> String {
    let product = item.get("product").filter(|v| v.is_object());
    clean_text(
        item.get("user_data_field")
            .or_else(|| item.get("userDataField"))
            .or_else(|| product.and_then(|p| p.get("user_data_field")))
            .or_else(|| product.and_then(|p| p.get("userDataField")))
            .and_then(Value::as_str),
        160,
    )
}

pub fn order_item_id(item: &Value) -> String {
    let direct = clean_text(
        item.get("id")
            .or_else(|| item.get("order_item_id"))
            .or_else(|| item.get("orderItemId"))
            .and_then(crate::error::scalar_text).as_deref(),
        80,
    );
    if !direct.is_empty() {
        return direct;
    }
    item_product_id(item)
}

/// Direct sales decrement at paid; CardTrader Zero decrements at hub_pending.
pub fn should_decrement_stock(order: &Value, item: &Value) -> bool {
    let state = clean_text(order.get("state").and_then(Value::as_str), 40).to_lowercase();
    let via_zero = order.get("via_cardtrader_zero") == Some(&Value::Bool(true));
    if via_zero && state == "hub_pending" {
        let hub_order = item
            .get("hub_pending_order_id")
            .or_else(|| item.get("hubPendingOrderId"))
            .cloned()
            .unwrap_or(Value::Null);
        if hub_order.is_null() || hub_order == json!("") {
            return true;
        }
        return clean_text_value(&hub_order, 40) == clean_text_value(order.get("id").unwrap_or(&Value::Null), 40);
    }
    !via_zero && state == "paid"
}

pub fn is_cancelled_order(order: &Value) -> bool {
    let state = clean_text(order.get("state").and_then(Value::as_str), 40).to_lowercase();
    matches!(state.as_str(), "canceled" | "cancelled" | "request_for_cancel_accepted")
}

const FIND_LINKED_BY_ID_SQL: &str = r#"
  select id, card_id, quantity_available, status, source_listing_id, seller_uid
  from public.marketplace_user_listings
  where id = $1::uuid and seller_uid = $2
  limit 1
"#;

const FIND_LINKED_BY_SOURCE_SQL: &str = r#"
  select id, card_id, quantity_available, status, source_listing_id, seller_uid
  from public.marketplace_user_listings
  where seller_uid = $1
    and source_listing_id = $2
    and status in ('active', 'paused')
  order by updated_at desc
  limit 1
"#;

const FIND_LINKED_BY_PRODUCT_SQL: &str = r#"
  select l.id, l.card_id, l.quantity_available, l.status, l.source_listing_id, l.seller_uid
  from public.marketplace_cardtrader_product_links link
  join public.marketplace_user_listings l on l.id = link.listing_id
  where link.seller_uid = $1
    and link.ct_product_id = $2
    and l.status in ('active', 'paused')
  limit 1
"#;

/// `findLinkedListing` — pokoin: uuid in user_data_field, then ct: source id,
/// then the product-links table.
pub async fn find_linked_listing(db: &DbPools, seller_uid: &str, item: &Value) -> ApiResult<Option<Value>> {
    let listing_id = crate::cardtrader::sync_core::parse_pokoin_listing_id(&item_user_data_field(item));
    let product_id = item_product_id(item);
    let source_id = crate::cardtrader::sync_core::ct_source_listing_id(&product_id);
    let mut named = None;
    if !listing_id.is_empty() {
        let rows = db
            .query("pokemon", FIND_LINKED_BY_ID_SQL, &[json!(listing_id), json!(seller_uid)])
            .await?;
        if let Some(row) = rows.first() {
            // The product's primary may have left its group since (repriced):
            // then the copies still on the product answer the sale.
            let still_member = product_id.is_empty()
                || clean_text_value(row.get("source_listing_id").unwrap_or(&Value::Null), 160) == source_id;
            if still_member {
                return Ok(Some(row.clone()));
            }
            named = Some(row.clone());
        }
    }
    if product_id.is_empty() {
        return Ok(named);
    }
    let rows = db
        .query("pokemon", FIND_LINKED_BY_SOURCE_SQL, &[json!(seller_uid), json!(source_id)])
        .await?;
    if let Some(row) = rows.first() {
        return Ok(Some(row.clone()));
    }
    if named.is_some() {
        return Ok(named);
    }
    match db
        .query("pokemon", FIND_LINKED_BY_PRODUCT_SQL, &[json!(seller_uid), json!(product_id)])
        .await
    {
        Ok(rows) => Ok(rows.first().cloned()),
        // Optional table on non-pokemon game DBs.
        Err(error) if error.is_table_missing() => Ok(None),
        Err(error) => Err(error),
    }
}

const DECREMENT_SQL: &str = r#"
  update public.marketplace_user_listings
  set
    quantity_available = quantity_available - $2,
    status = case when quantity_available - $2 <= 0 then 'sold_out' else status end,
    updated_at = now()
  where id = $1::uuid
    and seller_uid = $3
    and status in ('active', 'paused')
    and quantity_available >= $2
  returning id, card_id, quantity_available, status, seller_uid
"#;

/// `decrementPokoinListing` — guarded writer-pool decrement.
pub async fn decrement_pokoin_listing(db: &DbPools, listing: &Value, quantity: i64) -> ApiResult<Option<Value>> {
    let qty = quantity.max(1);
    let rows = db
        .write(
            "pokemon",
            DECREMENT_SQL,
            &[
                json!(clean_text_value(listing.get("id").unwrap_or(&Value::Null), 80)),
                json!(qty),
                json!(clean_text_value(
                    listing.get("seller_uid").unwrap_or(&Value::Null),
                    160
                )),
            ],
        )
        .await?;
    Ok(rows.first().cloned())
}

/// Take `quantity` copies for one CardTrader order item. A listing that
/// shares its product with identical copies (cardtrader::group) takes them
/// from the group, the listing first: one statement, nothing written unless
/// the group holds them all. Each row carries the copies it gave (`taken`).
pub async fn take_copies(db: &DbPools, seller_uid: &str, listing: &Value, quantity: i64) -> ApiResult<Vec<Value>> {
    let source = clean_text_value(listing.get("source_listing_id").unwrap_or(&Value::Null), 160);
    let id = clean_text_value(listing.get("id").unwrap_or(&Value::Null), 80);
    if crate::cardtrader::sync_core::parse_ct_product_id(&source).is_empty() {
        let mut rows: Vec<Value> = decrement_pokoin_listing(db, listing, quantity).await?.into_iter().collect();
        for row in &mut rows {
            row["taken"] = json!(quantity.max(1));
        }
        return Ok(rows);
    }
    let mut rows = db
        .write("pokemon", crate::cardtrader::group::GROUP_DECREMENT_SQL, &[json!(id), json!(quantity.max(1)), json!(seller_uid), json!(source)])
        .await?;
    // The listing the order names first, as the sale and the history show it.
    rows.sort_by_key(|row| clean_text_value(row.get("id").unwrap_or(&Value::Null), 80) != id);
    Ok(rows)
}

/// `[{listingId, quantity}]` for the event doc: what a cancellation restores.
pub fn allocations(taken: &[Value]) -> Value {
    Value::Array(
        taken
            .iter()
            .map(|row| json!({ "listingId": row["id"], "quantity": row.get("taken").and_then(Value::as_i64).unwrap_or(1) }))
            .collect(),
    )
}

/// `claimWebhookEvent` — Firestore create() = idempotency claim.
pub async fn claim_webhook_event(firestore: &dyn FirestoreStore, uid: &str, order_id: &str, order_item_id: &str, cause: &str) -> ApiResult<bool> {
    let id = event_doc_id(uid, order_id, order_item_id);
    let fields = json!({
        "uid": uid,
        "orderId": order_id,
        "orderItemId": order_item_id,
        "cause": clean_text(Some(cause), 40),
        "createdAt": crate::time_util::iso_from_ms(crate::time_util::now_ms()),
    });
    match firestore.create_doc(EVENTS_COLLECTION, &id, fields).await {
        Ok(()) => Ok(true),
        Err(error) if error.status == 409 => Ok(false),
        Err(error) => Err(error),
    }
}

pub async fn release_webhook_event(firestore: &dyn FirestoreStore, id: &str) {
    let _ = firestore.delete_doc(EVENTS_COLLECTION, id).await;
}

/// `recordCardTraderSale` — public-safe sold-history row.
pub async fn record_cardtrader_sale(
    firestore: &dyn FirestoreStore,
    seller_uid: &str,
    order: &Value,
    item: &Value,
    listing: &Value,
    channel: &str,
) -> ApiResult<()> {
    let listing_id = clean_text_value(listing.get("id").unwrap_or(&Value::Null), 160);
    let card_id = clean_text_value(listing.get("card_id").unwrap_or(&Value::Null), 120);
    let quantity = i64_field(item, &["quantity", "qty"]).unwrap_or(1).max(1);
    let seller_price = item.get("seller_price").cloned().unwrap_or(Value::Null);
    let cents = match &seller_price {
        Value::Object(map) => map.get("cents").and_then(Value::as_i64),
        Value::Number(number) => number.as_f64().map(|f| f.round() as i64),
        _ => None,
    };
    let currency = match &seller_price {
        Value::Object(map) => clean_text(map.get("currency").and_then(Value::as_str), 8).to_uppercase(),
        _ => "EUR".to_string(),
    };
    let doc_id = format!(
        "ct_{}__{}",
        clean_text_value(order.get("id").unwrap_or(&Value::Null), 40),
        order_item_id(item)
    )
    .replace('/', "_");
    let now = crate::time_util::iso_from_ms(crate::time_util::now_ms());
    firestore
        .merge_doc(
            SALES_COLLECTION,
            &doc_id,
            json!({
                "sellerUid": seller_uid,
                "orderId": clean_text_value(order.get("id").unwrap_or(&Value::Null), 160),
                "orderCode": clean_text_value(order.get("code").unwrap_or(&Value::Null), 80),
                "listingId": listing_id,
                "cardId": card_id,
                "cardName": clean_text(item.get("name").and_then(Value::as_str), 240),
                "quantity": quantity,
                "unitPriceCents": cents,
                "currency": if currency.is_empty() { "EUR".to_string() } else { currency },
                "source": "cardtrader",
                "channel": channel,
                "voided": false,
                "soldAt": now.clone(),
                "updatedAt": now,
            }),
        )
        .await
}

/// `restoreCancelledItem` — restock once per order item.
pub async fn restore_cancelled_item(
    firestore: &dyn FirestoreStore,
    db: &DbPools,
    uid: &str,
    order: &Value,
    item: &Value,
) -> ApiResult<Value> {
    let current_item_id = order_item_id(item);
    let doc_id = event_doc_id(
        uid,
        &clean_text_value(order.get("id").unwrap_or(&Value::Null), 40),
        &current_item_id,
    );
    // Transaction predicate: exists, not yet restored, has a listingId.
    fn predicate(data: &Value) -> bool {
        !data.get("restoredAt").is_some_and(|v| !v.is_null())
            && data.get("listingId").map(|v| !v.is_null()).unwrap_or(false)
    }
    let restored = firestore
        .merge_doc_if(
            EVENTS_COLLECTION,
            &doc_id,
            &predicate as &(dyn Fn(&Value) -> bool + Send + Sync),
            json!({
                "restoredAt": crate::time_util::iso_from_ms(crate::time_util::now_ms()),
                "cancelledState": clean_text(order.get("state").and_then(Value::as_str), 40),
            }),
        )
        .await?;
    if !restored {
        return Ok(json!({ "orderItemId": current_item_id, "skipped": true, "reason": "nothing_to_restore" }));
    }
    let doc = firestore.get_doc(EVENTS_COLLECTION, &doc_id).await?;
    let data = doc.data;
    let qty = i64_field(&data, &["quantity"])
        .or_else(|| i64_field(item, &["quantity"]))
        .unwrap_or(1)
        .max(1);
    let listing_id = clean_text_value(data.get("listingId").unwrap_or(&Value::Null), 80);
    // A group sale restores each copy it took; an older event, its one listing.
    let restock: Vec<(String, i64)> = match data.get("allocations").and_then(Value::as_array) {
        Some(rows) if !rows.is_empty() => rows
            .iter()
            .map(|row| {
                (
                    clean_text_value(row.get("listingId").unwrap_or(&Value::Null), 80),
                    i64_field(row, &["quantity"]).unwrap_or(1).max(1),
                )
            })
            .collect(),
        _ => vec![(listing_id.clone(), qty)],
    };
    for (restock_id, restock_qty) in restock {
        db.write(
            "pokemon",
            r#"
      update public.marketplace_user_listings
      set
        quantity_available = quantity_available + $2,
        status = case when status = 'sold_out' then 'active' else status end,
        updated_at = now()
      where id = $1::uuid and seller_uid = $3
    "#,
            &[json!(restock_id), json!(restock_qty), json!(uid)],
        )
        .await?;
    }
    let sale_doc = format!("ct_{}__{}", clean_text_value(order.get("id").unwrap_or(&Value::Null), 40), current_item_id).replace('/', "_");
    let _ = firestore
        .merge_doc(
            SALES_COLLECTION,
            &sale_doc,
            json!({ "voided": true, "voidReason": "cardtrader_order_cancelled", "updatedAt": crate::time_util::iso_from_ms(crate::time_util::now_ms()) }),
        )
        .await;
    Ok(json!({ "orderItemId": current_item_id, "ok": true, "restored": qty, "listingId": listing_id }))
}

/// `handleOrderPayload` — the webhook body loop.
pub async fn handle_order_payload(
    firestore: &dyn FirestoreStore,
    db: &DbPools,
    uid: &str,
    cause: &str,
    order: &Value,
) -> ApiResult<Vec<Value>> {
    let items = order.get("order_items").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut results = Vec::new();

    if is_cancelled_order(order) {
        for item in &items {
            results.push(restore_cancelled_item(firestore, db, uid, order, item).await?);
        }
        return Ok(results);
    }

    for item in &items {
        let current_item_id = order_item_id(item);
        if !should_decrement_stock(order, item) {
            results.push(json!({ "orderItemId": current_item_id, "skipped": true, "reason": "not_sale_state" }));
            continue;
        }
        if current_item_id.is_empty() {
            results.push(json!({ "orderItemId": "", "skipped": true, "reason": "missing_order_item_id" }));
            continue;
        }
        let order_id = clean_text_value(order.get("id").unwrap_or(&Value::Null), 40);
        // Resolve before claiming: a not-yet-linked item must stay retryable.
        let listing = find_linked_listing(db, uid, item).await?;
        let Some(listing) = listing else {
            // 1-Day Ready stock is never a Pokoin listing — record the sale
            // tagged 1dr and leave Pokoin stock put.
            let integration = ct_integration::read_integration_doc(firestore, uid).await?;
            if ct_integration::is_one_day_ready_integration(&integration) {
                let claimed = claim_webhook_event(firestore, uid, &order_id, &current_item_id, cause).await?;
                if !claimed {
                    results.push(json!({ "orderItemId": current_item_id, "skipped": true, "reason": "already_processed" }));
                    continue;
                }
                let product_id = item_product_id(item);
                let card_id = item
                    .get("blueprint_id")
                    .or_else(|| item.get("blueprintId"))
                    .and_then(crate::error::scalar_text)
                    .and_then(|id| public_card_id_from_blueprint(&id))
                    .unwrap_or_default();
                let _ = firestore
                    .merge_doc(
                        EVENTS_COLLECTION,
                        &event_doc_id(uid, &order_id, &current_item_id),
                        json!({
                            "quantity": i64_field(item, &["quantity"]).unwrap_or(1).max(1),
                            "productId": product_id,
                            "channel": "1dr",
                        }),
                    )
                    .await;
                let _ = record_cardtrader_sale(
                    firestore,
                    uid,
                    order,
                    item,
                    &json!({ "id": if product_id.is_empty() { Value::Null } else { json!(format!("ct:{product_id}")) }, "card_id": card_id }),
                    "1dr",
                )
                .await;
                results.push(json!({ "orderItemId": current_item_id, "ok": true, "channel": "1dr", "productId": product_id }));
                continue;
            }
            results.push(json!({ "orderItemId": current_item_id, "skipped": true, "reason": "no_linked_listing" }));
            continue;
        };

        let claimed = claim_webhook_event(firestore, uid, &order_id, &current_item_id, cause).await?;
        if !claimed {
            results.push(json!({ "orderItemId": current_item_id, "skipped": true, "reason": "already_processed" }));
            continue;
        }
        let qty = i64_field(item, &["quantity"]).unwrap_or(1).max(1);
        let taken = take_copies(db, uid, &listing, qty).await?;
        let updated = taken.first().cloned();
        let Some(updated) = updated else {
            let claim_id = event_doc_id(uid, &order_id, &current_item_id);
            release_webhook_event(firestore, &claim_id).await;
            results.push(json!({ "orderItemId": current_item_id, "ok": false, "reason": "decrement_failed", "listingId": listing["id"] }));
            continue;
        };
        let _ = firestore
            .merge_doc(
                EVENTS_COLLECTION,
                &event_doc_id(uid, &order_id, &current_item_id),
                json!({
                    "listingId": updated["id"],
                    "quantity": qty,
                    "productId": item_product_id(item),
                    "allocations": allocations(&taken),
                }),
            )
            .await;
        let _ = record_cardtrader_sale(firestore, uid, order, item, &updated, "").await;
        // refresh_marketplace_blueprint_price_summary is DELETE+INSERT, so it
        // must run on the writer pool; best-effort so CardTrader never
        // redelivers into a double decrement.
        let _ = db
            .write("pokemon", "select public.refresh_marketplace_blueprint_price_summary($1)", &[updated["card_id"].clone()])
            .await;
        results.push(json!({
            "orderItemId": current_item_id,
            "ok": true,
            "listingId": updated["id"],
            "allocations": allocations(&taken),
            "quantity": qty,
            "remaining": updated["quantity_available"],
            "status": updated["status"],
        }));
    }
    Ok(results)
}

/// A retryable miss (no linked listing yet, decrement refused) must start the
/// complete-export fallback sync, as Node's webhook did.
pub fn wants_fallback_sync(out: &Value) -> bool {
    out.get("retrySync") == Some(&Value::Bool(true))
}

/// The HTTP-level webhook logic (route calls this after pulling the raw body).
pub async fn handle_webhook(
    firestore: &dyn FirestoreStore,
    db: &DbPools,
    uid: &str,
    raw_body: &[u8],
    signature_header: &str,
    body_json: Option<&Value>,
) -> ApiResult<Value> {
    let uid = clean_text(Some(uid), 160);
    if uid.is_empty() {
        return Err(ApiError::bad_request("Missing seller uid."));
    }
    let shared_secret = ct_integration::decrypt_integration_shared_secret(firestore, &uid).await?;
    if !crate::crypto::verify_webhook_signature(raw_body, signature_header, &shared_secret) {
        tracing::warn!(uid, body_bytes = raw_body.len(), "cardtrader-webhook rejected: invalid_signature");
        return Err(ApiError::new(401, "Invalid webhook signature."));
    }
    let payload: Value = match body_json {
        Some(value) if value.is_object() => value.clone(),
        _ => {
            if raw_body.is_empty() {
                json!({})
            } else {
                serde_json::from_slice(raw_body).unwrap_or(json!({}))
            }
        }
    };
    let cause = clean_text(payload.get("cause").and_then(Value::as_str), 40).to_lowercase();
    if !matches!(cause.as_str(), "order.create" | "order.update" | "order.destroy") {
        return Ok(json!({ "ok": true, "skipped": true, "reason": "ignored_cause" }));
    }
    let mut data = payload.get("data").cloned().unwrap_or(json!({}));
    if !data.is_object() {
        data = json!({});
    }
    // A destroyed order never completed: same as a cancellation (restock once).
    let order = if cause == "order.destroy" {
        let mut order = data;
        order["state"] = json!("canceled");
        order
    } else {
        data
    };
    if clean_text(order.get("order_as").and_then(Value::as_str), 20).to_lowercase() == "buyer" {
        return Ok(json!({ "ok": true, "skipped": true, "reason": "buyer_order" }));
    }
    let results = handle_order_payload(firestore, db, &uid, &cause, &order).await?;
    // Retryable misses trigger the complete-export fallback sync.
    if results.iter().any(|row| row.get("reason").and_then(Value::as_str) == Some("no_linked_listing")
        || row.get("reason").and_then(Value::as_str) == Some("decrement_failed"))
    {
        // Enqueue is best-effort; caller owns the job queue.
        return Ok(json!({ "ok": true, "results": results, "retrySync": true }));
    }
    Ok(json!({ "ok": true, "results": results }))
}

/// `saleItemsByProduct` re-export for the reconcile path.
pub fn sales_map(orders: &[Value]) -> std::collections::HashMap<String, Vec<(Value, Value)>> {
    sale_items_by_product(orders)
}
