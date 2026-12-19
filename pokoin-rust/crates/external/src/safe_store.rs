//! Trade Safe persistence (`public.marketplace_safe_items`).
//!
//! Separate from `marketplace_user_listings` (for sale) and Firestore
//! `user_card_collections` (personal keeper binder), built specifically for
//! live peer-to-peer trading and side-by-side card valuation.

#![allow(clippy::result_large_err)]
use serde_json::{json, Value};
use sqlx::{PgPool, Row};

use crate::db::DbPools;
use crate::error::{ApiError, ApiResult};
use crate::scan_connect as rules;

const SAFE_COLUMNS: &str = "
  id::text as id,
  owner_uid,
  card_id,
  blueprint_id,
  marketplace_game,
  card_name,
  set_name,
  collector_number,
  card_image_url,
  condition,
  language,
  foil_state,
  reverse,
  first_edition,
  signed,
  altered,
  graded,
  grading_company,
  grade,
  certification_id,
  quantity,
  trade_value_pkn::float8 as trade_value_pkn,
  notes,
  source,
  source_scan_batch_id::text as source_scan_batch_id,
  source_scan_item_id::text as source_scan_item_id,
  created_at,
  updated_at
";

async fn writer(db: &DbPools) -> ApiResult<PgPool> {
    db.writer()
        .map_err(|_| ApiError::unavailable("Safe storage is unavailable."))
}

fn clean_condition(value: &str, fallback: &str) -> String {
    match value.trim().to_ascii_uppercase().as_str() {
        "NM" | "NEAR MINT" => "NM".into(),
        "SP" | "SLIGHTLY PLAYED" => "SP".into(),
        "MP" | "MODERATELY PLAYED" => "MP".into(),
        "PL" | "PLAYED" => "PL".into(),
        "PO" | "POOR" => "Poor".into(),
        _ => fallback.into(),
    }
}

fn clean_language(value: &str, fallback: &str) -> String {
    let raw = value.trim().to_ascii_uppercase();
    if raw.len() >= 2 && raw.len() <= 5 && raw.chars().all(|c| c.is_ascii_alphabetic()) {
        raw
    } else {
        fallback.into()
    }
}

fn clean_foil_state(value: &str, fallback: &str) -> String {
    match value.trim().to_ascii_lowercase().as_str() {
        "standard" | "normal" | "nonfoil" | "" => "standard".into(),
        "reverse" | "reverse_holo" => "reverse".into(),
        "holo" | "foil" => "holo".into(),
        "pokeball" | "masterball" | "etched" | "stamped" => value.trim().to_ascii_lowercase(),
        _ => fallback.into(),
    }
}

fn clean_opt_text(value: Option<&Value>, max: usize) -> Option<String> {
    let raw = value.and_then(Value::as_str).unwrap_or("").trim();
    if raw.is_empty() {
        None
    } else {
        Some(rules::clean_scan_text(raw, max))
    }
}

fn clean_trade_value(value: Option<&Value>) -> Option<f64> {
    let v = value?;
    if v.is_null() {
        return None;
    }
    let n = v
        .as_f64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))?;
    if n.is_finite() && n >= 0.0 {
        Some((n * 100.0).round() / 100.0)
    } else {
        None
    }
}

fn clean_game(value: Option<&Value>) -> String {
    let raw = value
        .and_then(Value::as_str)
        .unwrap_or("pokemon")
        .trim()
        .to_ascii_lowercase()
        .replace('-', "_");
    if raw.is_empty() {
        "pokemon".to_string()
    } else {
        rules::clean_scan_text(&raw, 40)
    }
}

fn row_to_json(row: &sqlx::postgres::PgRow) -> Value {
    let created_at: Option<time::OffsetDateTime> = row.try_get("created_at").ok();
    let updated_at: Option<time::OffsetDateTime> = row.try_get("updated_at").ok();
    let iso = |dt: Option<time::OffsetDateTime>| {
        dt.and_then(|d| {
            d.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
    };
    json!({
        "id": row.try_get::<String, _>("id").unwrap_or_default(),
        "ownerUid": row.try_get::<String, _>("owner_uid").unwrap_or_default(),
        "cardId": row.try_get::<String, _>("card_id").unwrap_or_default(),
        "blueprintId": row.try_get::<String, _>("blueprint_id").unwrap_or_default(),
        "marketplaceGame": row.try_get::<String, _>("marketplace_game").unwrap_or_else(|_| "pokemon".into()),
        "game": row.try_get::<String, _>("marketplace_game").unwrap_or_else(|_| "pokemon".into()),
        "cardName": row.try_get::<String, _>("card_name").unwrap_or_default(),
        "setName": row.try_get::<String, _>("set_name").unwrap_or_default(),
        "collectorNumber": row.try_get::<String, _>("collector_number").unwrap_or_default(),
        "cardImageUrl": row.try_get::<String, _>("card_image_url").unwrap_or_default(),
        "imageUrl": row.try_get::<String, _>("card_image_url").unwrap_or_default(),
        "condition": row.try_get::<String, _>("condition").unwrap_or_else(|_| "NM".into()),
        "language": row.try_get::<String, _>("language").unwrap_or_else(|_| "EN".into()),
        "foilState": row.try_get::<String, _>("foil_state").unwrap_or_else(|_| "standard".into()),
        "reverse": row.try_get::<bool, _>("reverse").unwrap_or(false),
        "firstEdition": row.try_get::<bool, _>("first_edition").unwrap_or(false),
        "signed": row.try_get::<bool, _>("signed").unwrap_or(false),
        "altered": row.try_get::<bool, _>("altered").unwrap_or(false),
        "graded": row.try_get::<bool, _>("graded").unwrap_or(false),
        "gradingCompany": row.try_get::<Option<String>, _>("grading_company").ok().flatten(),
        "grade": row.try_get::<Option<String>, _>("grade").ok().flatten(),
        "certificationId": row.try_get::<Option<String>, _>("certification_id").ok().flatten(),
        "quantity": row.try_get::<i32, _>("quantity").unwrap_or(1),
        "tradeValuePkn": row.try_get::<Option<f64>, _>("trade_value_pkn").ok().flatten(),
        "notes": row.try_get::<String, _>("notes").unwrap_or_default(),
        "source": row.try_get::<String, _>("source").unwrap_or_else(|_| "manual".into()),
        "sourceScanBatchId": row.try_get::<Option<String>, _>("source_scan_batch_id").ok().flatten(),
        "sourceScanItemId": row.try_get::<Option<String>, _>("source_scan_item_id").ok().flatten(),
        "createdAt": iso(created_at),
        "updatedAt": iso(updated_at),
    })
}

fn summarize(items: &[Value]) -> Value {
    let total_cards: i64 = items
        .iter()
        .map(|row| {
            row.get("quantity")
                .and_then(Value::as_i64)
                .unwrap_or(0)
                .max(0)
        })
        .sum();
    json!({
        "rows": items.len(),
        "totalCards": total_cards,
    })
}

pub async fn list_items(db: &DbPools, owner_uid: &str) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let rows = sqlx::query(&format!(
        "select {SAFE_COLUMNS} from public.marketplace_safe_items where owner_uid = $1 order by updated_at desc, created_at desc limit 5000"
    ))
    .bind(owner_uid)
    .fetch_all(&pool)
    .await?;
    let items: Vec<Value> = rows.iter().map(row_to_json).collect();
    let summary = summarize(&items);
    Ok(json!({ "ok": true, "items": items, "summary": summary }))
}

pub async fn add_item(db: &DbPools, owner_uid: &str, body: &Value) -> ApiResult<Value> {
    let card_id = rules::clean_card_id(
        body.get("cardId")
            .or_else(|| body.get("card_id"))
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    if card_id.is_empty() {
        return Err(ApiError::bad_request("cardId is required."));
    }
    let blueprint_id = rules::clean_scan_text(
        body.get("blueprintId")
            .or_else(|| body.get("blueprint_id"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        40,
    );
    let game = clean_game(body.get("marketplaceGame").or_else(|| body.get("game")));
    let card_name = rules::clean_scan_text(
        body.get("cardName")
            .or_else(|| body.get("name"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        180,
    );
    let set_name = rules::clean_scan_text(
        body.get("setName").and_then(Value::as_str).unwrap_or(""),
        140,
    );
    let collector_number = rules::clean_scan_text(
        body.get("collectorNumber")
            .and_then(Value::as_str)
            .unwrap_or(""),
        40,
    );
    let card_image_url = rules::clean_scan_text(
        body.get("cardImageUrl")
            .or_else(|| body.get("imageUrl"))
            .and_then(Value::as_str)
            .unwrap_or(""),
        400,
    );
    let condition = clean_condition(
        body.get("condition")
            .and_then(Value::as_str)
            .unwrap_or("NM"),
        "NM",
    );
    let language = clean_language(
        body.get("language").and_then(Value::as_str).unwrap_or("EN"),
        "EN",
    );
    let foil_state = clean_foil_state(
        body.get("foilState")
            .and_then(Value::as_str)
            .unwrap_or("standard"),
        "standard",
    );
    let reverse = foil_state == "reverse" || body.get("reverse") == Some(&Value::Bool(true));
    let first_edition = body.get("firstEdition") == Some(&Value::Bool(true));
    let signed = body.get("signed") == Some(&Value::Bool(true));
    let altered = body.get("altered") == Some(&Value::Bool(true));
    let graded = body.get("graded") == Some(&Value::Bool(true));
    let grading_company = clean_opt_text(body.get("gradingCompany"), 40);
    let grade = clean_opt_text(body.get("grade"), 24);
    let certification_id = clean_opt_text(body.get("certificationId"), 64);
    let quantity = body
        .get("quantity")
        .and_then(Value::as_i64)
        .unwrap_or(1)
        .clamp(1, 999) as i32;
    let trade_value_pkn = clean_trade_value(body.get("tradeValuePkn"));
    let notes =
        rules::clean_scan_text(body.get("notes").and_then(Value::as_str).unwrap_or(""), 240);
    let source = rules::clean_scan_text(
        body.get("source")
            .and_then(Value::as_str)
            .unwrap_or("manual"),
        40,
    );

    let pool = writer(db).await?;
    let row = sqlx::query(&format!(
        "insert into public.marketplace_safe_items (
           owner_uid, card_id, blueprint_id, marketplace_game, card_name, set_name,
           collector_number, card_image_url, condition, language, foil_state, reverse,
           first_edition, signed, altered, graded, grading_company, grade, certification_id,
           quantity, trade_value_pkn, notes, source
         ) values (
           $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23
         ) returning {SAFE_COLUMNS}"
    ))
    .bind(owner_uid)
    .bind(&card_id)
    .bind(&blueprint_id)
    .bind(&game)
    .bind(&card_name)
    .bind(&set_name)
    .bind(&collector_number)
    .bind(&card_image_url)
    .bind(&condition)
    .bind(&language)
    .bind(&foil_state)
    .bind(reverse)
    .bind(first_edition)
    .bind(signed)
    .bind(altered)
    .bind(graded)
    .bind(&grading_company)
    .bind(&grade)
    .bind(&certification_id)
    .bind(quantity)
    .bind(trade_value_pkn)
    .bind(&notes)
    .bind(&source)
    .fetch_one(&pool)
    .await?;

    Ok(json!({ "ok": true, "item": row_to_json(&row) }))
}

pub async fn update_item(db: &DbPools, owner_uid: &str, body: &Value) -> ApiResult<Value> {
    let item_id = body
        .get("itemId")
        .or_else(|| body.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !rules::is_uuid(item_id) {
        return Err(ApiError::bad_request("Valid itemId is required."));
    }
    let pool = writer(db).await?;
    let existing = sqlx::query(&format!(
        "select {SAFE_COLUMNS} from public.marketplace_safe_items where id = $1::uuid and owner_uid = $2"
    ))
    .bind(item_id)
    .bind(owner_uid)
    .fetch_optional(&pool)
    .await?;
    let Some(existing) = existing else {
        return Err(ApiError::not_found("Safe item not found."));
    };
    let cur = row_to_json(&existing);

    let condition = match body.get("condition").and_then(Value::as_str) {
        Some(v) => clean_condition(v, cur["condition"].as_str().unwrap_or("NM")),
        None => cur["condition"].as_str().unwrap_or("NM").to_string(),
    };
    let language = match body.get("language").and_then(Value::as_str) {
        Some(v) => clean_language(v, cur["language"].as_str().unwrap_or("EN")),
        None => cur["language"].as_str().unwrap_or("EN").to_string(),
    };
    let foil_state = match body.get("foilState").and_then(Value::as_str) {
        Some(v) => clean_foil_state(v, cur["foilState"].as_str().unwrap_or("standard")),
        None => cur["foilState"].as_str().unwrap_or("standard").to_string(),
    };
    let reverse = foil_state == "reverse";
    let quantity = match body.get("quantity").and_then(Value::as_i64) {
        Some(q) => q.clamp(1, 999) as i32,
        None => cur["quantity"].as_i64().unwrap_or(1) as i32,
    };
    let trade_value_pkn = if body.get("tradeValuePkn").is_some() {
        clean_trade_value(body.get("tradeValuePkn"))
    } else {
        cur["tradeValuePkn"].as_f64()
    };
    let notes = match body.get("notes").and_then(Value::as_str) {
        Some(v) => rules::clean_scan_text(v, 240),
        None => cur["notes"].as_str().unwrap_or("").to_string(),
    };

    let updated = sqlx::query(&format!(
        "update public.marketplace_safe_items
            set condition = $3,
                language = $4,
                foil_state = $5,
                reverse = $6,
                quantity = $7,
                trade_value_pkn = $8,
                notes = $9,
                updated_at = now()
          where id = $1::uuid and owner_uid = $2
          returning {SAFE_COLUMNS}"
    ))
    .bind(item_id)
    .bind(owner_uid)
    .bind(&condition)
    .bind(&language)
    .bind(&foil_state)
    .bind(reverse)
    .bind(quantity)
    .bind(trade_value_pkn)
    .bind(&notes)
    .fetch_one(&pool)
    .await?;

    Ok(json!({ "ok": true, "item": row_to_json(&updated) }))
}

pub async fn remove_item(db: &DbPools, owner_uid: &str, body: &Value) -> ApiResult<Value> {
    let item_id = body
        .get("itemId")
        .or_else(|| body.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !rules::is_uuid(item_id) {
        return Err(ApiError::bad_request("Valid itemId is required."));
    }
    let remove_all = body.get("all") == Some(&Value::Bool(true));
    let qty = body
        .get("quantity")
        .and_then(Value::as_i64)
        .unwrap_or(1)
        .max(1) as i32;

    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let existing = sqlx::query(
        "select quantity from public.marketplace_safe_items where id = $1::uuid and owner_uid = $2 for update",
    )
    .bind(item_id)
    .bind(owner_uid)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(existing) = existing else {
        return Err(ApiError::not_found("Safe item not found."));
    };
    let current_qty: i32 = existing.try_get("quantity").unwrap_or(1);
    let remaining = if remove_all || qty >= current_qty {
        sqlx::query(
            "delete from public.marketplace_safe_items where id = $1::uuid and owner_uid = $2",
        )
        .bind(item_id)
        .bind(owner_uid)
        .execute(&mut *tx)
        .await?;
        0
    } else {
        let next = current_qty - qty;
        sqlx::query(
            "update public.marketplace_safe_items set quantity = $3, updated_at = now() where id = $1::uuid and owner_uid = $2",
        )
        .bind(item_id)
        .bind(owner_uid)
        .bind(next)
        .execute(&mut *tx)
        .await?;
        next
    };
    tx.commit().await?;
    Ok(json!({ "ok": true, "itemId": item_id, "remainingQuantity": remaining }))
}

pub async fn complete_trade(db: &DbPools, owner_uid: &str, body: &Value) -> ApiResult<Value> {
    let given = body
        .get("given")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let received = body
        .get("received")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if given.is_empty() && received.is_empty() {
        return Err(ApiError::bad_request("Trade needs at least one card."));
    }

    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let mut given_removed = 0i64;
    for entry in &given {
        let item_id = entry
            .get("id")
            .or_else(|| entry.get("itemId"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !rules::is_uuid(item_id) {
            continue;
        }
        let qty = entry
            .get("quantity")
            .and_then(Value::as_i64)
            .unwrap_or(1)
            .max(1) as i32;
        let existing = sqlx::query(
            "select quantity from public.marketplace_safe_items where id = $1::uuid and owner_uid = $2 for update",
        )
        .bind(item_id)
        .bind(owner_uid)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(row) = existing {
            let cur: i32 = row.try_get("quantity").unwrap_or(1);
            let taken = cur.min(qty);
            if qty >= cur {
                sqlx::query(
                    "delete from public.marketplace_safe_items where id = $1::uuid and owner_uid = $2",
                )
                .bind(item_id)
                .bind(owner_uid)
                .execute(&mut *tx)
                .await?;
            } else {
                sqlx::query(
                    "update public.marketplace_safe_items set quantity = $3, updated_at = now() where id = $1::uuid and owner_uid = $2",
                )
                .bind(item_id)
                .bind(owner_uid)
                .bind(cur - qty)
                .execute(&mut *tx)
                .await?;
            }
            given_removed += i64::from(taken);
        }
    }

    let mut received_added = 0i64;
    for entry in &received {
        let card_id = rules::clean_card_id(
            entry
                .get("cardId")
                .or_else(|| entry.get("card_id"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if card_id.is_empty() {
            continue;
        }
        let quantity = entry
            .get("quantity")
            .and_then(Value::as_i64)
            .unwrap_or(1)
            .clamp(1, 999) as i32;
        let game = clean_game(entry.get("marketplaceGame").or_else(|| entry.get("game")));
        let condition = clean_condition(
            entry
                .get("condition")
                .and_then(Value::as_str)
                .unwrap_or("NM"),
            "NM",
        );
        let language = clean_language(
            entry
                .get("language")
                .and_then(Value::as_str)
                .unwrap_or("EN"),
            "EN",
        );
        let foil_state = clean_foil_state(
            entry
                .get("foilState")
                .and_then(Value::as_str)
                .unwrap_or("standard"),
            "standard",
        );
        let reverse = foil_state == "reverse";
        let card_name = rules::clean_scan_text(
            entry.get("cardName").and_then(Value::as_str).unwrap_or(""),
            180,
        );
        let set_name = rules::clean_scan_text(
            entry.get("setName").and_then(Value::as_str).unwrap_or(""),
            140,
        );
        let collector_number = rules::clean_scan_text(
            entry
                .get("collectorNumber")
                .and_then(Value::as_str)
                .unwrap_or(""),
            40,
        );
        let card_image_url = rules::clean_scan_text(
            entry
                .get("cardImageUrl")
                .or_else(|| entry.get("imageUrl"))
                .and_then(Value::as_str)
                .unwrap_or(""),
            400,
        );
        let trade_value_pkn = clean_trade_value(entry.get("tradeValuePkn"));
        let notes = rules::clean_scan_text(
            entry.get("notes").and_then(Value::as_str).unwrap_or(""),
            240,
        );
        sqlx::query(
            "insert into public.marketplace_safe_items (
               owner_uid, card_id, marketplace_game, card_name, set_name,
               collector_number, card_image_url, condition, language, foil_state,
               reverse, quantity, trade_value_pkn, notes, source
             ) values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,'live_trade')",
        )
        .bind(owner_uid)
        .bind(&card_id)
        .bind(&game)
        .bind(&card_name)
        .bind(&set_name)
        .bind(&collector_number)
        .bind(&card_image_url)
        .bind(&condition)
        .bind(&language)
        .bind(&foil_state)
        .bind(reverse)
        .bind(quantity)
        .bind(trade_value_pkn)
        .bind(&notes)
        .execute(&mut *tx)
        .await?;
        received_added += i64::from(quantity);
    }

    let rows = sqlx::query(&format!(
        "select {SAFE_COLUMNS} from public.marketplace_safe_items where owner_uid = $1 order by updated_at desc, created_at desc limit 5000"
    ))
    .bind(owner_uid)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let items: Vec<Value> = rows.iter().map(row_to_json).collect();
    let summary = summarize(&items);
    Ok(json!({
        "ok": true,
        "givenRemoved": given_removed,
        "receivedAdded": received_added,
        "items": items,
        "summary": summary,
    }))
}
