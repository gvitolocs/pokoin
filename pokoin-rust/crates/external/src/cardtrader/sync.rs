//! CardTrader seller inventory reconcile — native port of
//! `_cardtrader_inventory_sync.js`. COMPLETE exports only; the destructive
//! gate, vanished-product sale evidence, checkout holds, and the
//! one-day-ready asset mode are preserved exactly.

#![allow(clippy::result_large_err)]

use std::collections::{HashMap, HashSet};

use futures_util::future::BoxFuture;
use serde_json::{json, Value};

use crate::cardtrader::client::CardTraderClient;
use crate::cardtrader::decisions::{
    DecisionRecord, MismatchKind, PendingPromptCandidate, SyncDecision,
};
use crate::cardtrader::integration as ct_integration;
use crate::cardtrader::sync_core::*;
use crate::db::{bound_query, rows_to_json, DbPools};
use crate::error::{clean_text, clean_text_value, i64_field, ApiError, ApiResult, ValueExt};
use crate::firebase::FirestoreStore;

/// The columns the planner reads ([`ListingRow`]), nothing more: the reconcile
/// holds every listing of the seller for the whole run. A paused listing is off
/// sale, so it is not live CardTrader inventory: leaving it out lets its product
/// resolve as an import, where [`reconcile_linked_listings`] catches the off-sale
/// row and cleans up the ghost. `sold_out` stays — a sold copy is settled by the
/// sale accounting, not a ghost.
const LOAD_SELLER_LISTINGS_SQL: &str = r#"
      select id, card_id, quantity_available, status, source_listing_id, created_at
      from public.marketplace_user_listings
      where seller_uid = $1
        and status in ('active', 'sold_out')
"#;

const LOAD_PRODUCT_LINKS_SQL: &str = r#"
        select ct_product_id, missing_from_ct
        from public.marketplace_cardtrader_product_links
        where seller_uid = $1
"#;

const UPSERT_PRODUCT_LINK_SQL: &str = r#"
        insert into public.marketplace_cardtrader_product_links (
          seller_uid, ct_product_id, listing_id, blueprint_id,
          last_ct_quantity, last_seen_at, origin, missing_from_ct, updated_at
        )
        values ($1, $2, $3::uuid, $4, $5, now(), $6, $7, now())
        on conflict (seller_uid, ct_product_id) do update set
          listing_id = excluded.listing_id,
          blueprint_id = excluded.blueprint_id,
          last_ct_quantity = excluded.last_ct_quantity,
          last_seen_at = case
            when excluded.missing_from_ct then marketplace_cardtrader_product_links.last_seen_at
            else now()
          end,
          origin = excluded.origin,
          missing_from_ct = excluded.missing_from_ct,
          updated_at = now()
"#;

/// Before a link row names a listing: drop another product's row that still
/// names it although the listing has moved off that product (a copy that left
/// its group, a consolidated duplicate). The `listing_id` index is unique, so
/// such a stale row made the upsert fail and abort the reconcile.
pub const FREE_STALE_LINK_SQL: &str = r#"
        delete from public.marketplace_cardtrader_product_links as link
        where link.listing_id = $3::uuid
          and not (link.seller_uid = $1 and link.ct_product_id = $2)
          and not exists (
            select 1 from public.marketplace_user_listings as listing
            where listing.id = link.listing_id and listing.source_listing_id = 'ct:' || link.ct_product_id
          )
"#;

const RECORD_SELLER_SYNC_SQL: &str = r#"
        insert into public.marketplace_cardtrader_seller_sync (
          seller_uid, last_sync_at, last_sync_ok, last_sync_incomplete,
          last_sync_error, last_sync_summary, last_complete_export_at,
          last_export_product_count, updated_at
        )
        values ($1, now(), $2, $3, $4, $5::jsonb,
                case when $6 then now() else null end, $7, now())
        on conflict (seller_uid) do update set
          last_sync_at = now(),
          last_sync_ok = excluded.last_sync_ok,
          last_sync_incomplete = excluded.last_sync_incomplete,
          last_sync_error = excluded.last_sync_error,
          last_sync_summary = excluded.last_sync_summary,
          last_complete_export_at = case
            when $6 then now()
            else marketplace_cardtrader_seller_sync.last_complete_export_at
          end,
          last_export_product_count = case
            when $6 then excluded.last_export_product_count
            else marketplace_cardtrader_seller_sync.last_export_product_count
          end,
          updated_at = now()
"#;

const READ_SELLER_SYNC_SQL: &str = r#"
        select last_sync_at, last_sync_ok, last_sync_incomplete, last_sync_error,
               last_sync_summary, last_complete_export_at, last_export_product_count
        from public.marketplace_cardtrader_seller_sync
        where seller_uid = $1
        limit 1
"#;

const CARD_METADATA_MANY_SQL: &str = r#"
          select
            card_id::text as card_id,
            coalesce(nullif(name, ''), '') as card_name,
            coalesce(nullif(set_name, ''), nullif(expansion_name, ''), $2) as set_name,
            coalesce(nullif(card_number, ''), '') as collector_number,
            coalesce(nullif(cdn_image_url, ''), nullif(preview_image_url, ''), nullif(image_url, ''), '') as card_image_url
          from public.marketplace_search_candidates
          where card_id::text = any($1::text[])
"#;

const OPEN_CONSOLIDATIONS_SQL: &str = r#"
      select kept_product_id from public.marketplace_cardtrader_consolidations
      where seller_uid = $1 and closed_at is null
"#;

const GROUP_WRITTEN_AFTER_SQL: &str = r#"
      select exists (
        select 1 from public.marketplace_user_listings
        where seller_uid = $1 and source_listing_id = $2 and updated_at > $3::timestamptz
      ) as fresh
"#;

/// Whether an active listing still sells from this product (`$1` seller,
/// `$2` the `ct:<product_id>` source): a ghost's product is never destroyed
/// while an active sibling holds copies on it.
const HAS_ACTIVE_SIBLING_SQL: &str = r#"
      select exists (
        select 1 from public.marketplace_user_listings
        where seller_uid = $1 and source_listing_id = $2 and status = 'active' and quantity_available > 0
      ) as has_sibling
"#;

/// The off-sale Pokoin listing behind a CT product (`ct:<id>`), if any: an
/// inactive/paused/sold-out row. The planner never sees it (it loads only
/// active/sold_out), so a product whose only listing is off sale resolves as an
/// import; this is how the decision layer tells `off_sale_on_pokoin` from a
/// true `ct_only` and records the listing to link a removal against.
const FIND_EXISTING_OFF_SALE_SQL: &str = r#"
      select id, status, card_name
      from public.marketplace_user_listings
      where seller_uid = $1 and source_listing_id = $2
        and status in ('inactive', 'paused', 'sold_out')
      order by updated_at desc
      limit 1
"#;

const APPLY_CT_QUANTITY_SQL: &str = r#"
      update public.marketplace_user_listings as listing
      set
        quantity_available = greatest(0, $2 - coalesce((
          select sum(hold.quantity)::int
          from public.marketplace_checkout_holds as hold
          where hold.listing_id = listing.id
        ), 0)),
        status = case
          when greatest(0, $2 - coalesce((
            select sum(hold.quantity)::int
            from public.marketplace_checkout_holds as hold
            where hold.listing_id = listing.id
          ), 0)) <= 0 then 'sold_out'
          when listing.status = 'sold_out' then 'active'
          else listing.status
        end,
        updated_at = now()
      where listing.id = $1::uuid
        and listing.source_listing_id like 'ct:%'
        and (
          $3::timestamptz is null
          or listing.updated_at <= $3::timestamptz
          or greatest(0, $2 - coalesce((
            select sum(hold.quantity)::int
            from public.marketplace_checkout_holds as hold
            where hold.listing_id = listing.id
          ), 0)) <= listing.quantity_available
        )
      returning listing.id, listing.quantity_available, listing.status, listing.card_id, listing.source_listing_id
"#;

const DELIST_CT_LISTING_SQL: &str = r#"
      update public.marketplace_user_listings
      set quantity_available = 0, status = 'inactive', updated_at = now()
      where id = $1::uuid
        and source_listing_id like 'ct:%'
        and status in ('active', 'paused', 'sold_out')
      returning id, quantity_available, status, card_id, source_listing_id
"#;

const LINK_EXISTING_LISTING_SQL: &str = r#"
      update public.marketplace_user_listings as listing
      set
        source_listing_id = $2,
        quantity_available = greatest(0, $3 - coalesce((
          select sum(hold.quantity)::int
          from public.marketplace_checkout_holds as hold
          where hold.listing_id = listing.id
        ), 0)),
        status = case
          when greatest(0, $3 - coalesce((
            select sum(hold.quantity)::int
            from public.marketplace_checkout_holds as hold
            where hold.listing_id = listing.id
          ), 0)) <= 0 then 'sold_out'
          else 'active'
        end,
        updated_at = now()
        {price_sql}
      where listing.id = $1::uuid
      returning listing.id, listing.source_listing_id, listing.quantity_available, listing.status, listing.card_id
"#;

const CREATE_IMPORTED_LISTING_SQL: &str = r#"
      insert into public.marketplace_user_listings (
        card_id, seller_uid, seller_name, seller_country, seller_reputation_label,
        condition, language, price_pkn, quantity_available, signed, reverse,
        first_edition, foil_state, variant_state, sealed, graded,
        shipping_available, reserve_available, nft_available, seller_comment,
        source, source_listing_id, status, card_name, card_image_url,
        set_name, collector_number, altered, marketplace_game, location
      )
      values (
        $1,$2,$3,$4,'New',
        $5,$6,$7,$8,$9,$10,
        $11,$12,'',false,$13,
        true,false,false,$14,
        $15,$16,'active',$17,$18,
        $19,$20,$21,$22,$23
      )
      returning id, source_listing_id, quantity_available, status, card_id, marketplace_game, location
"#;

const REACTIVATE_HIDDEN_SQL: &str = r#"
        update public.marketplace_user_listings
        set status = 'active', quantity_available = $2, price_pkn = $3,
            location = case
              when $4 <> '' then $4
              else coalesce(location, '')
            end,
            updated_at = now()
        where id = $1::uuid
        returning id, source_listing_id, quantity_available, status, card_id, location
"#;

const PATCH_LOCATION_IF_EMPTY_SQL: &str = r#"
          update public.marketplace_user_listings
          set location = $2, updated_at = now()
          where id = $1::uuid
            and coalesce(btrim(location), '') = ''
          returning id, source_listing_id, quantity_available, status, card_id, location
"#;

const FIND_EXISTING_BY_SOURCE_SQL: &str = r#"
      select id, source_listing_id, quantity_available, status, card_id, location
      from public.marketplace_user_listings
      where seller_uid = $1 and source_listing_id = $2
      limit 1
"#;

const UPSERT_1DR_ASSET_SQL: &str = r#"
        insert into public.marketplace_cardtrader_1dr_assets (
          seller_uid, ct_product_id, blueprint_id, card_id, card_name, set_name,
          collector_number, card_image_url, condition, language, reverse,
          first_edition, signed, altered, graded, quantity, price_pkn,
          last_seen_at, updated_at
        )
        values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17, now(), now())
        on conflict (seller_uid, ct_product_id) do update set
          blueprint_id = excluded.blueprint_id,
          card_id = excluded.card_id,
          card_name = excluded.card_name,
          set_name = excluded.set_name,
          collector_number = excluded.collector_number,
          card_image_url = excluded.card_image_url,
          condition = excluded.condition,
          language = excluded.language,
          reverse = excluded.reverse,
          first_edition = excluded.first_edition,
          signed = excluded.signed,
          altered = excluded.altered,
          graded = excluded.graded,
          quantity = excluded.quantity,
          price_pkn = excluded.price_pkn,
          last_seen_at = now(),
          updated_at = now()
"#;

const HIDE_IMPORTED_LISTINGS_SQL: &str = r#"
      update public.marketplace_user_listings
      set status = 'inactive', updated_at = now()
      where seller_uid = $1
        and source = $2
        and source_listing_id like 'ct:%'
        and status <> 'inactive'
        and ($3::boolean is false or status <> 'sold_out')
      returning id, card_id
"#;

const READ_1DR_ASSETS_SQL: &str = r#"
      select ct_product_id, blueprint_id, card_id, card_name, set_name,
             collector_number, card_image_url, condition, language, reverse,
             first_edition, signed, altered, graded, quantity, price_pkn, updated_at
      from public.marketplace_cardtrader_1dr_assets
      where seller_uid = $1 and quantity > 0
      order by price_pkn * quantity desc, card_name asc
      limit $2
"#;

const SOLD_BY_BLUEPRINT_SQL: &str = r#"
        select
          source_item_id::text as source_item_id,
          blueprint_id::text as blueprint_id,
          sale_day,
          sale_price_pkn as pkn,
          quantity
        from public.marketplace_sold_digest
        where blueprint_id::text = any($1::text[])
        order by sale_day desc
        limit 2000
"#;

pub async fn load_seller_listings(db: &DbPools, seller_uid: &str) -> ApiResult<Vec<ListingRow>> {
    let rows = db
        .query("pokemon", LOAD_SELLER_LISTINGS_SQL, &[json!(seller_uid)])
        .await?;
    Ok(rows.iter().map(listing_row).collect())
}

/// CardTrader product id → its product link's `missing_from_ct`.
pub async fn load_link_missing_flags(
    db: &DbPools,
    seller_uid: &str,
) -> ApiResult<HashMap<String, bool>> {
    match db
        .query("pokemon", LOAD_PRODUCT_LINKS_SQL, &[json!(seller_uid)])
        .await
    {
        Ok(rows) => Ok(rows
            .iter()
            .map(|link| {
                (
                    clean_text_value(link.get("ct_product_id").unwrap_or(&Value::Null), 80),
                    link.get("missing_from_ct") == Some(&Value::Bool(true)),
                )
            })
            .collect()),
        Err(error) if error.is_table_missing() => Ok(HashMap::new()),
        Err(error) => Err(error),
    }
}

pub async fn upsert_product_link(
    db: &DbPools,
    seller_uid: &str,
    ct_product_id: &str,
    listing_id: &str,
    blueprint_id: &str,
    quantity: i64,
    origin: &str,
    missing_from_ct: bool,
) -> ApiResult<()> {
    if let Err(error) = db
        .write(
            "pokemon",
            FREE_STALE_LINK_SQL,
            &[json!(seller_uid), json!(ct_product_id), json!(listing_id)],
        )
        .await
    {
        if !error.is_table_missing() {
            return Err(error);
        }
    }
    match db
        .write(
            "pokemon",
            UPSERT_PRODUCT_LINK_SQL,
            &[
                json!(seller_uid),
                json!(ct_product_id),
                json!(listing_id),
                json!(if blueprint_id.is_empty() {
                    String::new()
                } else {
                    blueprint_id.to_string()
                }),
                json!(quantity),
                json!(origin),
                json!(missing_from_ct),
            ],
        )
        .await
    {
        Ok(_) => Ok(()),
        Err(error) if error.is_table_missing() => Ok(()),
        Err(error) => Err(error),
    }
}

pub async fn record_seller_sync(
    db: &DbPools,
    seller_uid: &str,
    ok: bool,
    incomplete: bool,
    error: &str,
    summary: &Value,
    export_count: i64,
    complete: bool,
) -> ApiResult<()> {
    match db
        .write(
            "pokemon",
            RECORD_SELLER_SYNC_SQL,
            &[
                json!(seller_uid),
                json!(ok),
                json!(incomplete),
                json!(clean_text(
                    Some(if error.is_empty() { "" } else { error }),
                    500
                )),
                json!(summary.to_string()),
                json!(complete),
                json!(export_count),
            ],
        )
        .await
    {
        Ok(_) => Ok(()),
        Err(err) if err.is_table_missing() => Ok(()),
        Err(err) => Err(err),
    }
}

pub async fn read_seller_sync(db: &DbPools, seller_uid: &str) -> ApiResult<Option<Value>> {
    match db
        .query("pokemon", READ_SELLER_SYNC_SQL, &[json!(seller_uid)])
        .await
    {
        Ok(rows) => Ok(rows.first().cloned()),
        Err(error) if error.is_table_missing() => Ok(None),
        Err(error) => Err(error),
    }
}

/// `cardMetadataMany` — batch catalog metadata, scoped per game.
pub async fn card_metadata_many(db: &DbPools, card_ids: &[String], game: &str) -> Value {
    let ids: Vec<String> = card_ids
        .iter()
        .map(|id| clean_text(Some(id), 80))
        .filter(|id| !id.is_empty())
        .collect::<Vec<_>>()
        .into_iter()
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();
    if ids.is_empty() {
        return json!({});
    }
    let game = crate::db::normalize_game(game);
    let fallback = if game == "pokemon" {
        "Pokemon".to_string()
    } else {
        game.clone()
    };
    match db
        .query(
            &game,
            CARD_METADATA_MANY_SQL,
            &[json!(ids), json!(fallback)],
        )
        .await
    {
        Ok(rows) => {
            let mut map = serde_json::Map::new();
            for row in rows {
                let key = clean_text_value(row.get("card_id").unwrap_or(&Value::Null), 80);
                map.insert(key, row);
            }
            Value::Object(map)
        }
        Err(error) => {
            tracing::warn!(game = %game, "cardtrader batch metadata lookup failed: {}", error.message);
            json!({})
        }
    }
}

/// `applyCtQuantity` — absolute CT quantity minus checkout holds.
pub async fn apply_ct_quantity(
    db: &DbPools,
    listing_id: &str,
    quantity: i64,
) -> ApiResult<Option<Value>> {
    apply_ct_quantity_since(db, listing_id, quantity, None).await
}

/// `apply_ct_quantity` for a quantity read from an export fetched at
/// `export_started_at` (writer clock). A row written after that instant (a
/// webhook decrement, a checkout) may only go down: raising it would put back
/// stock the export never saw sold (specs/tla/ct-reconcile NoStaleResurrection).
/// `None` when the row is not CardTrader-linked or the raise was refused.
pub async fn apply_ct_quantity_since(
    db: &DbPools,
    listing_id: &str,
    quantity: i64,
    export_started_at: Option<&str>,
) -> ApiResult<Option<Value>> {
    let qty = quantity.clamp(0, 999_999);
    let since = export_started_at.map(|at| json!(at)).unwrap_or(Value::Null);
    let rows = db
        .write(
            "pokemon",
            APPLY_CT_QUANTITY_SQL,
            &[json!(listing_id), json!(qty), since],
        )
        .await?;
    Ok(rows.first().cloned())
}

/// The writer's clock, the same clock that stamps `updated_at`.
pub async fn writer_clock(db: &DbPools) -> Option<String> {
    match db
        .write("pokemon", "select clock_timestamp()::text as now", &[])
        .await
    {
        Ok(rows) => rows
            .first()
            .and_then(|row| row.get("now"))
            .and_then(Value::as_str)
            .map(str::to_string),
        Err(error) => {
            tracing::warn!(
                "cardtrader reconcile writer clock unavailable: {}",
                error.message
            );
            None
        }
    }
}

/// Advisory-lock key serialising imports of one CardTrader product.
pub fn import_lock_key(seller_uid: &str, source_listing_id: &str) -> String {
    format!("ct-import:{seller_uid}:{source_listing_id}")
}

/// A product's Pokoin price: its CardTrader ask net of the commission the
/// seller pays on it, whole PKN (prices are digits only) and never below the
/// lowest automatic price.
pub fn net_product_prices(
    products: &mut [NormalizedProduct],
    rule: crate::ct_fees::FeeRule,
    channel: crate::ct_fees::Channel,
) {
    for product in products {
        product.price_pkn = product
            .price_pkn
            .and_then(|gross| rule.net_pkn(gross, channel))
            .map(crate::pricing::lowest_auto_price);
    }
}

/// `delistCtListing` — seller removed it on CardTrader: inactive, not sold.
pub async fn delist_ct_listing(db: &DbPools, listing_id: &str) -> ApiResult<Option<Value>> {
    let rows = db
        .write("pokemon", DELIST_CT_LISTING_SQL, &[json!(listing_id)])
        .await?;
    Ok(rows.first().cloned())
}

/// A push in doubt holds one `ct:pending:…` claim for every identical copy it
/// sent (cardtrader::group); the product names only the primary. Linking the
/// primary links the whole claim, quantities untouched: the product was made
/// from their sum, and the next reconcile spreads any difference.
const LINK_PENDING_GROUP_SQL: &str = r#"
      with claim as (
        select seller_uid, source_listing_id from public.marketplace_user_listings
        where id = $1::uuid and source_listing_id like 'ct:pending:%'
      )
      update public.marketplace_user_listings as listing
      set source_listing_id = $2, updated_at = now()
      from claim
      where listing.seller_uid = claim.seller_uid and listing.source_listing_id = claim.source_listing_id
      returning listing.id, listing.source_listing_id, listing.quantity_available, listing.status, listing.card_id
"#;

/// `linkExistingListing` — attach a pokoin-only listing to the CT product.
pub async fn link_existing_listing(
    db: &DbPools,
    listing_id: &str,
    product: &NormalizedProduct,
) -> ApiResult<Option<Value>> {
    let source_listing_id = ct_source_listing_id(&product.id);
    let claimed = db
        .write(
            "pokemon",
            LINK_PENDING_GROUP_SQL,
            &[json!(listing_id), json!(source_listing_id)],
        )
        .await?;
    if !claimed.is_empty() {
        let id = listing_id.to_string();
        let copies: i64 = claimed
            .iter()
            .filter(|row| {
                matches!(
                    row.get("status").and_then(Value::as_str),
                    Some("active") | Some("paused")
                )
            })
            .map(|row| {
                row.get("quantity_available")
                    .and_then(Value::as_i64)
                    .unwrap_or(0)
                    .max(0)
            })
            .sum();
        let mut row = claimed
            .iter()
            .find(|row| clean_text_value(row.get("id").unwrap_or(&Value::Null), 80) == id)
            .or(claimed.first())
            .cloned();
        if let Some(row) = row.as_mut() {
            // What the claimed copies hold now: a copy sold or removed on
            // Pokoin while the create was in doubt is still on the product.
            row["pendingGroupCopies"] = json!(copies);
        }
        return Ok(row);
    }
    let qty = product.quantity.clamp(0, 999_999);
    let sql = if product.price_pkn.unwrap_or(0.0) > 0.0 {
        LINK_EXISTING_LISTING_SQL.replace("{price_sql}", ", price_pkn = $4")
    } else {
        LINK_EXISTING_LISTING_SQL.replace("{price_sql}", "")
    };
    let mut params = vec![json!(listing_id), json!(source_listing_id), json!(qty)];
    if product.price_pkn.unwrap_or(0.0) > 0.0 {
        params.push(json!(product.price_pkn));
    }
    let rows = db.write("pokemon", &sql, &params).await?;
    Ok(rows.first().cloned())
}

/// `createImportedListing` — new listing row for a CT product.
#[allow(clippy::too_many_arguments)]
pub async fn create_imported_listing(
    db: &DbPools,
    seller_uid: &str,
    seller_name: &str,
    seller_country: &str,
    product: &NormalizedProduct,
    card_id: &str,
    marketplace_game: &str,
    reactivate_hidden: bool,
    meta: &Value,
    location: &str,
) -> ApiResult<Option<Value>> {
    let qty = product.quantity.clamp(0, 999_999);
    let price_pkn = product.price_pkn;
    let Some(price_pkn) = price_pkn.filter(|p| *p > 0.0) else {
        return Err(
            ApiError::new(500, "CardTrader product has no usable price.").with_code("no_price"),
        );
    };
    if qty <= 0 {
        return Err(
            ApiError::new(500, "CardTrader product quantity is zero.").with_code("zero_qty")
        );
    }
    let source_listing_id = ct_source_listing_id(&product.id);
    let country = clean_text(Some(seller_country), 2).to_uppercase();
    let country_code =
        if country.len() == 2 && country.chars().all(|c| c.is_ascii_uppercase()) && country != "EU"
        {
            country
        } else {
            String::new()
        };
    let stock_location = clean_text(Some(location), 120);

    // Find-then-insert runs in one writer transaction under an advisory lock
    // on (seller, product): two reconcilers (Redis lock expired or Redis down)
    // used to both miss the row and both insert (specs/tla/ct-reconcile
    // UniqueLink). The find reads the writer, never the lagging replica.
    let mut tx = db.writer()?.begin().await?;
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(import_lock_key(seller_uid, &source_listing_id))
        .execute(&mut *tx)
        .await?;
    let find_params = [json!(seller_uid), json!(source_listing_id)];
    let existing = rows_to_json(
        &bound_query(FIND_EXISTING_BY_SOURCE_SQL, &find_params)
            .fetch_all(&mut *tx)
            .await?,
    );
    if let Some(found) = existing.first().cloned() {
        let found_status = clean_text_value(found.get("status").unwrap_or(&Value::Null), 40);
        let found_location = clean_text_value(found.get("location").unwrap_or(&Value::Null), 120);
        let write = if found_status == "inactive" && reactivate_hidden {
            Some((
                REACTIVATE_HIDDEN_SQL,
                vec![
                    found["id"].clone(),
                    json!(qty),
                    json!(price_pkn),
                    json!(stock_location),
                ],
            ))
        } else if !stock_location.is_empty() && found_location.is_empty() {
            Some((
                PATCH_LOCATION_IF_EMPTY_SQL,
                vec![found["id"].clone(), json!(stock_location)],
            ))
        } else {
            None
        };
        let row = match write {
            Some((sql, params)) => {
                rows_to_json(&bound_query(sql, &params).fetch_all(&mut *tx).await?)
                    .first()
                    .cloned()
            }
            None => None,
        };
        tx.commit().await?;
        return Ok(row.or(Some(found)));
    }

    let card_name = if !product.name.is_empty() {
        product.name.clone()
    } else {
        clean_text_value(meta.get("card_name").unwrap_or(&Value::Null), 240)
    };
    let set_name = {
        let from_meta = clean_text_value(meta.get("set_name").unwrap_or(&Value::Null), 240);
        if !from_meta.is_empty() {
            from_meta
        } else if marketplace_game == "pokemon" {
            "Pokemon".to_string()
        } else {
            marketplace_game.to_string()
        }
    };
    let game = if marketplace_game.is_empty() {
        "pokemon"
    } else {
        marketplace_game
    };
    // Every game's seller listings live in the shared marketplace writer
    // (marketplace_game column), as in Node. The port wrote non-Pokemon
    // imports to the per-game writer, which load_seller_listings never reads,
    // so the product was imported again on every run.
    let insert_params = [
        json!(card_id),
        json!(seller_uid),
        json!(if clean_text(Some(seller_name), 120).is_empty() {
            "Pokoin seller".to_string()
        } else {
            clean_text(Some(seller_name), 120)
        }),
        json!(country_code),
        json!(product.condition),
        json!(product.language),
        json!(price_pkn),
        json!(qty),
        json!(product.signed),
        json!(product.reverse),
        json!(product.first_edition),
        json!(if product.reverse {
            "reverse"
        } else {
            "standard"
        }),
        json!(product.graded),
        json!(if product.description.is_empty() {
            String::new()
        } else {
            product.description.clone()
        }),
        json!(SOURCE_IMPORT),
        json!(source_listing_id),
        json!(if card_name.is_empty() {
            card_id.to_string()
        } else {
            card_name
        }),
        json!(clean_text_value(
            meta.get("card_image_url").unwrap_or(&Value::Null),
            800
        )),
        json!(set_name),
        json!(clean_text_value(
            meta.get("collector_number").unwrap_or(&Value::Null),
            80
        )),
        json!(product.altered),
        json!(game),
        json!(stock_location),
    ];
    let rows = rows_to_json(
        &bound_query(CREATE_IMPORTED_LISTING_SQL, &insert_params)
            .fetch_all(&mut *tx)
            .await?,
    );
    tx.commit().await?;
    Ok(rows.first().cloned())
}

/// `hideImportedCardTraderListings` — disconnect/1-DR hide path.
pub async fn hide_imported_cardtrader_listings(
    db: &DbPools,
    seller_uid: &str,
    keep_sold_out: bool,
) -> ApiResult<i64> {
    let rows = db
        .write(
            "pokemon",
            HIDE_IMPORTED_LISTINGS_SQL,
            &[
                json!(seller_uid),
                json!(SOURCE_IMPORT),
                json!(keep_sold_out),
            ],
        )
        .await?;
    let _ = db
        .write(
            "pokemon",
            "delete from public.marketplace_cardtrader_product_links where seller_uid = $1 and origin = 'import'",
            &[json!(seller_uid)],
        )
        .await;
    let mut seen = std::collections::HashSet::new();
    for row in &rows {
        let card_id = clean_text_value(row.get("card_id").unwrap_or(&Value::Null), 80);
        if !card_id.is_empty() && seen.insert(card_id.clone()) {
            let _ = db
                .write(
                    "pokemon",
                    "select public.refresh_marketplace_blueprint_price_summary($1)",
                    &[json!(card_id)],
                )
                .await;
        }
    }
    Ok(rows.len() as i64)
}

/// Unlink cleanup: imported CardTrader stock leaves Pokoin for good.
/// Deletes the imported listing rows (CardTrader-imported 1-DR and synced
/// stock — they are CardTrader's, re-imported on reconnect) and the 1-DR
/// asset mirror. `sold_out` rows stay: they are the seller's sales history
/// and feed sold comps. Returns (deleted listings, deleted 1-DR assets).
pub async fn delete_imported_cardtrader_stock(
    db: &DbPools,
    seller_uid: &str,
) -> ApiResult<(i64, i64)> {
    let listings = db
        .write(
            "pokemon",
            "delete from public.marketplace_user_listings
              where seller_uid = $1
                and source = $2
                and source_listing_id like 'ct:%'
                and status <> 'sold_out'
              returning card_id",
            &[json!(seller_uid), json!(SOURCE_IMPORT)],
        )
        .await?;
    let assets = db
        .write(
            "pokemon",
            "delete from public.marketplace_cardtrader_1dr_assets where seller_uid = $1",
            &[json!(seller_uid)],
        )
        .await?;
    let _ = db
        .write(
            "pokemon",
            "delete from public.marketplace_cardtrader_product_links where seller_uid = $1 and origin = 'import'",
            &[json!(seller_uid)],
        )
        .await;
    let mut seen = std::collections::HashSet::new();
    for row in &listings {
        let card_id = clean_text_value(row.get("card_id").unwrap_or(&Value::Null), 80);
        if !card_id.is_empty() && seen.insert(card_id.clone()) {
            let _ = db
                .write(
                    "pokemon",
                    "select public.refresh_marketplace_blueprint_price_summary($1)",
                    &[json!(card_id)],
                )
                .await;
        }
    }
    Ok((listings.len() as i64, assets.len() as i64))
}

pub async fn read_one_day_ready_assets(
    db: &DbPools,
    seller_uid: &str,
    limit: i64,
) -> ApiResult<Vec<Value>> {
    let bounded = limit.clamp(1, 2000);
    match db
        .query(
            "pokemon",
            READ_1DR_ASSETS_SQL,
            &[json!(seller_uid), json!(bounded)],
        )
        .await
    {
        Ok(rows) => Ok(rows),
        Err(error) if error.is_table_missing() => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// `soldPriceBook`/`lastSoldFor` collapsed: last sale row per blueprint.
fn last_sold_book(rows: &[Value]) -> std::collections::HashMap<String, (String, f64)> {
    let mut book = std::collections::HashMap::new();
    for row in rows {
        let blueprint = clean_text_value(row.get("blueprint_id").unwrap_or(&Value::Null), 80);
        let day = clean_text_value(row.get("sale_day").unwrap_or(&Value::Null), 40);
        let pkn = row.get("pkn").and_then(Value::as_f64).unwrap_or(0.0);
        if blueprint.is_empty() {
            continue;
        }
        let entry = book.entry(blueprint).or_insert((day.clone(), pkn));
        if *entry.0.as_bytes().first().unwrap_or(&0) != 0 && day > entry.0 {
            *entry = (day, pkn);
        }
    }
    book
}

/// The full reconcile (`reconcileCardTraderInventory`).
pub struct ReconcileArgs<'a> {
    pub firestore: &'a dyn FirestoreStore,
    pub db: &'a DbPools,
    pub ct: &'a CardTraderClient,
    pub uid: &'a str,
    pub seller_name: String,
    pub token: Option<String>,
    pub one_day_ready: Option<bool>,
    pub on_progress: Option<Box<dyn Fn(Value) + Send + Sync>>,
    /// Power Tools rows per game: their locations go onto the matched listings.
    pub power_tools_by_game: Option<crate::cardtrader::link::PowerToolsByGame>,
    pub preview_games_only: bool,
    /// Which way new stock is copied; `None` reads the integration doc.
    pub direction: Option<crate::cardtrader::link::Direction>,
    /// This run holds the shared reconcile lock (or runs where there is no
    /// shared lock to take). Only then may it write to CardTrader.
    pub exclusive: bool,
}

pub async fn reconcile_cardtrader_inventory(args: ReconcileArgs<'_>) -> ApiResult<Value> {
    let ReconcileArgs {
        firestore,
        db,
        ct,
        uid,
        seller_name,
        token,
        one_day_ready,
        on_progress,
        power_tools_by_game,
        preview_games_only,
        direction,
        exclusive,
    } = args;
    let emit = |partial: Value| {
        if let Some(callback) = &on_progress {
            callback(partial);
        }
    };
    let mut summary = empty_summary();
    let seller_uid = clean_text(Some(uid), 160);
    if seller_uid.is_empty() {
        return Err(ApiError::bad_request("Missing seller uid."));
    }

    let token = match token {
        Some(token) => token,
        None => match ct_integration::decrypt_integration_token(firestore, &seller_uid).await {
            Ok(token) => token,
            Err(error) => {
                let _ = record_seller_sync(
                    db,
                    &seller_uid,
                    false,
                    true,
                    &error.message,
                    &summary,
                    0,
                    false,
                )
                .await;
                return Ok(json!({
                    "ok": false, "incomplete": true, "connected": false,
                    "destructiveSkipped": true,
                    "error": if error.message.is_empty() { "CardTrader is not connected.".to_string() } else { error.message.clone() },
                    "summary": summary,
                }));
            }
        },
    };

    let mut seller_country = String::new();
    if let Ok(user) = firestore.get_doc("users", &seller_uid).await {
        if user.exists {
            let raw = clean_text_value(user.data.get("shipFromCountry").unwrap_or(&Value::Null), 2)
                .to_uppercase();
            if raw.len() == 2 && raw.chars().all(|c| c.is_ascii_uppercase()) && raw != "EU" {
                seller_country = raw;
            }
        }
    }

    // Account type decides where the stock goes.
    let one_day_ready = match one_day_ready {
        Some(flag) => flag,
        None => match ct.validate_token(&token).await {
            Ok(info) => {
                let ready = info.get("oneDayReady") == Some(&Value::Bool(true));
                let _ = ct_integration::mark_one_day_ready(firestore, &seller_uid, ready).await;
                ready
            }
            Err(error) => {
                let _ = record_seller_sync(
                    db,
                    &seller_uid,
                    false,
                    true,
                    &error.message,
                    &summary,
                    0,
                    false,
                )
                .await;
                return Ok(json!({
                    "ok": false, "incomplete": true, "connected": true,
                    "destructiveSkipped": true,
                    "error": if error.message.is_empty() { "CardTrader account check failed.".to_string() } else { error.message.clone() },
                    "summary": summary,
                }));
            }
        },
    };

    emit(json!({ "phase": "export", "processed": 0, "total": 0 }));

    // Taken before the export request: rows written after it may only go down.
    let export_started_at = writer_clock(db).await;
    let export = match ct.fetch_products_export(&token).await {
        Ok(export) => export,
        Err(error) => {
            summary["errors"].incr(1);
            summary["errorItems"].as_array_mut().unwrap().push(json!({ "reason": if error.message.is_empty() { "export_failed".to_string() } else { error.message.clone() } }));
            let _ = record_seller_sync(
                db,
                &seller_uid,
                false,
                true,
                &error.message,
                &summary,
                0,
                false,
            )
            .await;
            return Ok(json!({
                "ok": false, "incomplete": true, "connected": true, "destructiveSkipped": true,
                "error": if error.message.is_empty() { "CardTrader inventory export failed.".to_string() } else { error.message.clone() },
                "summary": summary,
            }));
        }
    };

    let products = &export.products;
    // A row whose id was not understood makes the export unable to say what
    // is absent: no destructive step (1-Day Ready asset deletes included).
    let (allow_destructive, gate_reason) = if export.unparsed_rows > 0 {
        (false, "unparsed_export")
    } else {
        destructive_reconcile_gate(true, true, true)
    };
    summary["inventory"].set_i64(products.len() as i64);

    if preview_games_only {
        let mut games: serde_json::Map<String, Value> = serde_json::Map::new();
        for product in products {
            let game = marketplace_game_for_product(product);
            if game.is_empty() {
                continue;
            }
            games.entry(game.to_string()).or_insert(json!(0)).incr(1);
        }
        let games: Value = games
            .into_iter()
            .map(|(id, count)| json!({ "id": id, "count": count }))
            .collect::<Vec<_>>()
            .into();
        let mut preview = summary.clone();
        preview["running"] = json!(false);
        preview["phase"] = json!("preview_games");
        preview["games"] = games.clone();
        preview["previewGamesOnly"] = json!(true);
        return Ok(
            json!({ "ok": true, "connected": true, "previewGamesOnly": true, "games": games, "summary": preview }),
        );
    }

    if one_day_ready {
        return reconcile_one_day_ready_assets(
            db,
            firestore,
            ct,
            &seller_uid,
            products,
            allow_destructive,
            gate_reason,
            &mut summary,
            &emit,
            &token,
        )
        .await;
    }

    // Pokoin prices a CardTrader product at what the seller nets there, after
    // CardTrader's commission (ct_fees, docs/PRICING.md): imports and links
    // take that, never the CardTrader ask itself.
    let channel = match ct_integration::read_pricing_doc(firestore, &seller_uid).await {
        Ok(doc) => crate::ct_fees::resolve_seller_channel(db, &doc.data).await,
        Err(_) => crate::ct_fees::seller_channel(&Value::Null),
    };
    let mut export = export;
    net_product_prices(&mut export.products, crate::ct_fees::rule(), channel);
    let products = &export.products;
    let direction = match direction {
        Some(direction) => direction,
        None => crate::cardtrader::link::read_direction(firestore, &seller_uid).await,
    };
    // A ghost is a live CardTrader product whose only Pokoin listing is off
    // sale (paused/inactive/sold-out) — stock the seller took off Pokoin but
    // CardTrader still sells. Auto-destroying it is a CardTrader write, so it
    // needs this run to hold the lock (`exclusive`), a complete export
    // (`allow_destructive`), a direction that pushes to CardTrader, and the
    // env kill-switch off (`POKOIN_CT_AUTO_DESTROY_GHOSTS=0` disables it).
    let can_auto_destroy_ghosts = exclusive
        && allow_destructive
        && direction.pushes()
        && std::env::var("POKOIN_CT_AUTO_DESTROY_GHOSTS").as_deref() != Ok("0");
    let mut result = reconcile_linked_listings(
        &PgReconcileStore(db),
        firestore,
        ct,
        &token,
        &seller_uid,
        &seller_name,
        &seller_country,
        &export,
        export_started_at.as_deref(),
        direction.imports(),
        can_auto_destroy_ghosts,
        &emit,
    )
    .await?;
    let mut amended = false;
    if let Some(by_game) = power_tools_by_game.as_ref() {
        let (mut reconcile, locations) =
            crate::cardtrader::link::power_tools_reconcile(products, by_game);
        match crate::cardtrader::link::apply_power_tools_locations(db, &seller_uid, &locations)
            .await
        {
            Ok(applied) => reconcile["locationsApplied"] = json!(applied),
            Err(error) => {
                reconcile["error"] = json!(error.message);
                result["summary"]["errors"].incr(1);
            }
        }
        let review = reconcile["ctOnly"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty())
            || reconcile["ptOnly"]
                .as_array()
                .is_some_and(|rows| !rows.is_empty());
        result["summary"]["powerToolsReconcile"] = reconcile;
        result["summary"]["needsPowerToolsReview"] = json!(review);
        amended = true;
    } else if let Some(backfill) =
        backfill_unlocated_ct_listings(db, firestore, &seller_uid, products).await
    {
        result["summary"]["locationsBackfilled"] = json!(backfill.filled);
        if let Some(meta) = backfill.pt_meta {
            result["summary"]["ptLocationBackfill"] = meta;
        }
        amended = true;
    }
    // Pokoin → CardTrader: list what is only on Pokoin, after the plan linked
    // every Pokoin listing that already has a CardTrader twin.
    if direction.pushes() {
        let pushed = match crate::cardtrader::link::push_gate(result["complete"] == true, exclusive)
        {
            Some(reason) => json!({ "blocked": reason, "pushed": 0 }),
            None => {
                crate::cardtrader::link::push_unlisted(
                    db,
                    ct,
                    &token,
                    &seller_uid,
                    crate::cardtrader::link::PushBudget::from_env(),
                    products,
                    export_started_at.as_deref(),
                    channel,
                )
                .await
            }
        };
        if pushed.get("error").is_some_and(|error| !error.is_null()) {
            result["summary"]["errors"].incr(1);
            result["ok"] = json!(false);
            result["error"] = pushed["error"].clone();
        }
        result["summary"]["pushedToCardTrader"] = pushed;
        amended = true;
    }
    result["summary"]["direction"] = json!(direction.as_str());
    if amended {
        let complete = result["complete"] == true;
        record_seller_sync(
            db,
            &seller_uid,
            result["summary"]["errors"].as_i64().unwrap_or(0) == 0,
            !complete,
            if complete {
                ""
            } else {
                result["gateReason"].as_str().unwrap_or_default()
            },
            &result["summary"],
            result["summary"]["inventory"].as_i64().unwrap_or(0),
            complete,
        )
        .await?;
    }
    Ok(result)
}

const PT_BACKFILL_COOLDOWN_MS: i64 = 6 * 3_600_000;

struct LocationBackfillResult {
    filled: i64,
    pt_meta: Option<Value>,
}

/// Best-effort post-reconcile location backfill for active/paused CardTrader
/// listings whose Pokoin `location` is still blank. Runs AFTER quantity
/// reconciliation so `updated_at` bumps never race `APPLY_CT_QUANTITY_SQL`.
/// Never overwrites an existing Pokoin location, never fails the reconcile,
/// and throttles live Power Tools inventory fetches when no new unlocated
/// PT-linked cards have arrived within 6 hours.
async fn backfill_unlocated_ct_listings(
    db: &DbPools,
    firestore: &dyn FirestoreStore,
    seller_uid: &str,
    products: &[NormalizedProduct],
) -> Option<LocationBackfillResult> {
    let unlocated = match crate::cardtrader::link::unlocated_ct_listings(db, seller_uid).await {
        Ok(rows) if !rows.is_empty() => rows,
        Ok(_) => return None,
        Err(error) => {
            tracing::warn!(seller_uid, error = %error.message, "cardtrader location backfill: could not load unlocated listings");
            return None;
        }
    };

    let (pt_games, pt_pending_count) =
        crate::cardtrader::link::pending_pt_backfill_games(products, &unlocated);

    let mut pt_locations: Option<HashMap<String, String>> = None;
    let mut pt_meta: Option<Value> = None;

    if !pt_games.is_empty() {
        let now_ms = crate::time_util::now_ms();
        let should_fetch_pt = match read_seller_sync(db, seller_uid).await {
            Ok(Some(prev)) => {
                let prev_meta = prev.pointer("/last_sync_summary/ptLocationBackfill");
                let prev_ms = prev_meta
                    .and_then(|m| m.get("checkedAt"))
                    .and_then(Value::as_str)
                    .and_then(crate::time_util::ms_from_iso);
                let prev_unmatched = prev_meta
                    .and_then(|m| m.get("unmatchedCount"))
                    .and_then(Value::as_u64)
                    .map(|n| n as usize);
                !matches!(
                    (prev_ms, prev_unmatched),
                    (Some(at), Some(prev_n))
                        if now_ms.saturating_sub(at) < PT_BACKFILL_COOLDOWN_MS
                            && pt_pending_count <= prev_n
                )
            }
            _ => true,
        };

        if should_fetch_pt {
            if let Ok(pt_doc) = crate::powertools::read_power_tools_doc(firestore, seller_uid).await
            {
                if let Ok(jwt) = crate::powertools::session_from_doc(&pt_doc) {
                    if !jwt.is_empty() {
                        let account = pt_doc.data.get("metadata").unwrap_or(&Value::Null);
                        let matched_account = matches!(
                            crate::powertools::cardtrader_match(firestore, seller_uid, account)
                                .await,
                            Ok(Value::Bool(true))
                        );
                        if matched_account {
                            let client = crate::powertools::PowerToolsClient::new();
                            match client
                                .fetch_inventory_locations_by_product_id(&jwt, &pt_games)
                                .await
                            {
                                Ok(map) => {
                                    pt_locations = Some(map);
                                }
                                Err(error) => {
                                    if error.code.as_deref() == Some("powertools_session_expired") {
                                        crate::powertools::mark_session_expired(
                                            firestore, seller_uid,
                                        )
                                        .await;
                                    }
                                    tracing::warn!(
                                        seller_uid,
                                        code = error.code.as_deref().unwrap_or(""),
                                        error = %error.message,
                                        "cardtrader location backfill: Power Tools inventory lookup failed"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let candidates = crate::cardtrader::link::match_backfill_locations(
        products,
        &unlocated,
        pt_locations.as_ref(),
    );
    let filled = match crate::cardtrader::link::backfill_empty_locations(
        db,
        seller_uid,
        &candidates,
    )
    .await
    {
        Ok(n) => n,
        Err(error) => {
            tracing::warn!(seller_uid, error = %error.message, "cardtrader location backfill: write failed");
            0
        }
    };

    if pt_locations.is_some() {
        let remaining_pt = pt_pending_count.saturating_sub(filled.max(0) as usize);
        pt_meta = Some(json!({
            "checkedAt": crate::time_util::iso_from_ms(crate::time_util::now_ms()),
            "pendingCount": pt_pending_count,
            "filled": filled,
            "unmatchedCount": remaining_pt,
            "games": pt_games,
        }));
    }

    if filled > 0 || pt_meta.is_some() {
        Some(LocationBackfillResult { filled, pt_meta })
    } else {
        None
    }
}

/// The Postgres reads and writes of the standard (not 1-Day Ready)
/// reconcile, as a trait so the executor runs against an in-memory store in
/// tests. [`PgReconcileStore`] is the production one.
pub(crate) trait ReconcileStore: Send + Sync {
    fn seller_listings<'a>(
        &'a self,
        seller_uid: &'a str,
    ) -> BoxFuture<'a, ApiResult<Vec<ListingRow>>>;
    fn link_missing_flags<'a>(
        &'a self,
        seller_uid: &'a str,
    ) -> BoxFuture<'a, ApiResult<HashMap<String, bool>>>;
    fn card_metadata<'a>(&'a self, card_ids: &'a [String]) -> BoxFuture<'a, Value>;
    fn apply_quantity<'a>(
        &'a self,
        listing_id: &'a str,
        quantity: i64,
        export_started_at: Option<&'a str>,
    ) -> BoxFuture<'a, ApiResult<Option<Value>>>;
    fn link_listing<'a>(
        &'a self,
        listing_id: &'a str,
        product: &'a NormalizedProduct,
    ) -> BoxFuture<'a, ApiResult<Option<Value>>>;
    #[allow(clippy::too_many_arguments)]
    fn import_listing<'a>(
        &'a self,
        seller_uid: &'a str,
        seller_name: &'a str,
        seller_country: &'a str,
        product: &'a NormalizedProduct,
        card_id: &'a str,
        reactivate_hidden: bool,
        meta: &'a Value,
    ) -> BoxFuture<'a, ApiResult<Option<Value>>>;
    fn delist<'a>(&'a self, listing_id: &'a str) -> BoxFuture<'a, ApiResult<Option<Value>>>;
    /// Products `job cardtrader-group-products` is folding duplicates into
    /// (an open row in `marketplace_cardtrader_consolidations`): their
    /// quantity is left alone until the job closes them.
    /// `Err` when they cannot be read (the table missing included): the
    /// caller then holds every shared product's quantity.
    fn consolidating<'a>(
        &'a self,
        _seller_uid: &'a str,
    ) -> BoxFuture<'a, Result<HashSet<String>, String>> {
        Box::pin(async { Ok(HashSet::new()) })
    }
    /// Whether any member of a product (`source`) was written after the
    /// export was taken: then the export may predate a sale or an edit, and a
    /// copy the group gains from it may not exist.
    fn group_written_after<'a>(
        &'a self,
        _seller_uid: &'a str,
        _source: &'a str,
        _since: &'a str,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async { false })
    }
    /// Whether an active listing still sells from this CardTrader product
    /// (`ct_product_id`, the bare id): ghost cleanup never destroys a product an
    /// active sibling holds copies on. `false` for the in-memory mocks, which
    /// have no other listings.
    fn has_active_sibling<'a>(
        &'a self,
        _seller_uid: &'a str,
        _ct_product_id: &'a str,
    ) -> BoxFuture<'a, ApiResult<bool>> {
        Box::pin(async { Ok(false) })
    }
    #[allow(clippy::too_many_arguments)]
    fn upsert_link<'a>(
        &'a self,
        seller_uid: &'a str,
        ct_product_id: &'a str,
        listing_id: &'a str,
        blueprint_id: &'a str,
        quantity: i64,
        origin: &'a str,
        missing_from_ct: bool,
    ) -> BoxFuture<'a, ApiResult<()>>;
    #[allow(clippy::too_many_arguments)]
    fn record_sync<'a>(
        &'a self,
        seller_uid: &'a str,
        ok: bool,
        incomplete: bool,
        error: &'a str,
        summary: &'a Value,
        export_count: i64,
        complete: bool,
    ) -> BoxFuture<'a, ApiResult<()>>;

    /// Whether the ask-and-remember decision flow is on. `true` for the real
    /// store (Postgres + migration 167) and the decision tests; `false` for the
    /// legacy in-memory mocks, so their behaviour is byte-identical to before.
    fn decisions_enabled(&self) -> bool {
        false
    }
    /// Every remembered decision for the seller, keyed by `ct_product_id`.
    fn load_decisions<'a>(
        &'a self,
        _seller_uid: &'a str,
    ) -> BoxFuture<'a, ApiResult<HashMap<String, DecisionRecord>>> {
        Box::pin(async { Ok(HashMap::new()) })
    }
    /// The off-sale Pokoin listing behind a CT product: `(listing_id, status,
    /// card_name)`, `None` when the product is CT-only (never on Pokoin).
    fn find_existing_off_sale<'a>(
        &'a self,
        _seller_uid: &'a str,
        _ct_product_id: &'a str,
    ) -> BoxFuture<'a, ApiResult<Option<(String, String, String)>>> {
        Box::pin(async { Ok(None) })
    }
    /// Record (or refresh) a pending mismatch; `true` when the caller should
    /// notify (pending and not yet notified).
    fn upsert_pending_decision<'a>(
        &'a self,
        _seller_uid: &'a str,
        _item: &'a PendingPromptCandidate,
    ) -> BoxFuture<'a, ApiResult<bool>> {
        Box::pin(async { Ok(false) })
    }
    /// Stamp the batched prompt's event id on the notified products.
    fn mark_decisions_notified<'a>(
        &'a self,
        _seller_uid: &'a str,
        _ct_product_ids: &'a [String],
        _event_id: &'a str,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Ok(()) })
    }
    /// Stamp `resolved_at` once a decision has been carried out.
    fn mark_decision_resolved<'a>(
        &'a self,
        _seller_uid: &'a str,
        _ct_product_id: &'a str,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async { Ok(()) })
    }
    /// Delete pending rows a complete export no longer contains; the count.
    fn prune_absent_pending_decisions<'a>(
        &'a self,
        _seller_uid: &'a str,
        _present_ct_ids: &'a [String],
    ) -> BoxFuture<'a, ApiResult<i64>> {
        Box::pin(async { Ok(0) })
    }
}

pub(crate) struct PgReconcileStore<'d>(pub &'d DbPools);

impl ReconcileStore for PgReconcileStore<'_> {
    fn seller_listings<'a>(
        &'a self,
        seller_uid: &'a str,
    ) -> BoxFuture<'a, ApiResult<Vec<ListingRow>>> {
        Box::pin(load_seller_listings(self.0, seller_uid))
    }

    fn consolidating<'a>(
        &'a self,
        seller_uid: &'a str,
    ) -> BoxFuture<'a, Result<HashSet<String>, String>> {
        Box::pin(async move {
            match self
                .0
                .write("pokemon", OPEN_CONSOLIDATIONS_SQL, &[json!(seller_uid)])
                .await
            {
                Ok(rows) => Ok(rows
                    .iter()
                    .map(|row| {
                        clean_text_value(row.get("kept_product_id").unwrap_or(&Value::Null), 80)
                    })
                    .collect()),
                Err(error) => Err(error.message),
            }
        })
    }

    fn group_written_after<'a>(
        &'a self,
        seller_uid: &'a str,
        source: &'a str,
        since: &'a str,
    ) -> BoxFuture<'a, bool> {
        Box::pin(async move {
            match self
                .0
                .write(
                    "pokemon",
                    GROUP_WRITTEN_AFTER_SQL,
                    &[json!(seller_uid), json!(source), json!(since)],
                )
                .await
            {
                Ok(rows) => rows
                    .first()
                    .and_then(|row| row.get("fresh"))
                    .and_then(Value::as_bool)
                    .unwrap_or(true),
                // Unknown: refuse the raise.
                Err(_) => true,
            }
        })
    }

    fn has_active_sibling<'a>(
        &'a self,
        seller_uid: &'a str,
        ct_product_id: &'a str,
    ) -> BoxFuture<'a, ApiResult<bool>> {
        Box::pin(async move {
            let source = ct_source_listing_id(ct_product_id);
            let rows = self
                .0
                .query(
                    "pokemon",
                    HAS_ACTIVE_SIBLING_SQL,
                    &[json!(seller_uid), json!(source)],
                )
                .await?;
            Ok(rows
                .first()
                .and_then(|row| row.get("has_sibling"))
                .and_then(Value::as_bool)
                .unwrap_or(false))
        })
    }

    fn link_missing_flags<'a>(
        &'a self,
        seller_uid: &'a str,
    ) -> BoxFuture<'a, ApiResult<HashMap<String, bool>>> {
        Box::pin(load_link_missing_flags(self.0, seller_uid))
    }

    fn card_metadata<'a>(&'a self, card_ids: &'a [String]) -> BoxFuture<'a, Value> {
        Box::pin(card_metadata_many(self.0, card_ids, "pokemon"))
    }

    fn apply_quantity<'a>(
        &'a self,
        listing_id: &'a str,
        quantity: i64,
        export_started_at: Option<&'a str>,
    ) -> BoxFuture<'a, ApiResult<Option<Value>>> {
        Box::pin(apply_ct_quantity_since(
            self.0,
            listing_id,
            quantity,
            export_started_at,
        ))
    }

    fn link_listing<'a>(
        &'a self,
        listing_id: &'a str,
        product: &'a NormalizedProduct,
    ) -> BoxFuture<'a, ApiResult<Option<Value>>> {
        Box::pin(link_existing_listing(self.0, listing_id, product))
    }

    fn import_listing<'a>(
        &'a self,
        seller_uid: &'a str,
        seller_name: &'a str,
        seller_country: &'a str,
        product: &'a NormalizedProduct,
        card_id: &'a str,
        reactivate_hidden: bool,
        meta: &'a Value,
    ) -> BoxFuture<'a, ApiResult<Option<Value>>> {
        let initial_location =
            crate::cardtrader::sync_core::location_from_user_data_field(&product.user_data_field)
                .unwrap_or_default();
        Box::pin(async move {
            create_imported_listing(
                self.0,
                seller_uid,
                seller_name,
                seller_country,
                product,
                card_id,
                marketplace_game_for_product(product),
                reactivate_hidden,
                meta,
                &initial_location,
            )
            .await
        })
    }

    fn delist<'a>(&'a self, listing_id: &'a str) -> BoxFuture<'a, ApiResult<Option<Value>>> {
        Box::pin(delist_ct_listing(self.0, listing_id))
    }

    fn upsert_link<'a>(
        &'a self,
        seller_uid: &'a str,
        ct_product_id: &'a str,
        listing_id: &'a str,
        blueprint_id: &'a str,
        quantity: i64,
        origin: &'a str,
        missing_from_ct: bool,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(upsert_product_link(
            self.0,
            seller_uid,
            ct_product_id,
            listing_id,
            blueprint_id,
            quantity,
            origin,
            missing_from_ct,
        ))
    }

    fn record_sync<'a>(
        &'a self,
        seller_uid: &'a str,
        ok: bool,
        incomplete: bool,
        error: &'a str,
        summary: &'a Value,
        export_count: i64,
        complete: bool,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(record_seller_sync(
            self.0,
            seller_uid,
            ok,
            incomplete,
            error,
            summary,
            export_count,
            complete,
        ))
    }

    fn decisions_enabled(&self) -> bool {
        true
    }

    fn load_decisions<'a>(
        &'a self,
        seller_uid: &'a str,
    ) -> BoxFuture<'a, ApiResult<HashMap<String, DecisionRecord>>> {
        Box::pin(
            async move { crate::cardtrader::decisions::load_decisions(self.0, seller_uid).await },
        )
    }

    fn find_existing_off_sale<'a>(
        &'a self,
        seller_uid: &'a str,
        ct_product_id: &'a str,
    ) -> BoxFuture<'a, ApiResult<Option<(String, String, String)>>> {
        Box::pin(async move {
            let source = ct_source_listing_id(ct_product_id);
            let rows = self
                .0
                .write(
                    "pokemon",
                    FIND_EXISTING_OFF_SALE_SQL,
                    &[json!(seller_uid), json!(source)],
                )
                .await?;
            Ok(rows.first().map(|row| {
                (
                    clean_text_value(row.get("id").unwrap_or(&Value::Null), 80),
                    clean_text_value(row.get("status").unwrap_or(&Value::Null), 20),
                    clean_text_value(row.get("card_name").unwrap_or(&Value::Null), 240),
                )
            }))
        })
    }

    fn upsert_pending_decision<'a>(
        &'a self,
        seller_uid: &'a str,
        item: &'a PendingPromptCandidate,
    ) -> BoxFuture<'a, ApiResult<bool>> {
        Box::pin(async move {
            crate::cardtrader::decisions::upsert_pending_mismatch(self.0, seller_uid, item).await
        })
    }

    fn mark_decisions_notified<'a>(
        &'a self,
        seller_uid: &'a str,
        ct_product_ids: &'a [String],
        event_id: &'a str,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            crate::cardtrader::decisions::mark_notified(
                self.0,
                seller_uid,
                ct_product_ids,
                event_id,
            )
            .await
        })
    }

    fn mark_decision_resolved<'a>(
        &'a self,
        seller_uid: &'a str,
        ct_product_id: &'a str,
    ) -> BoxFuture<'a, ApiResult<()>> {
        Box::pin(async move {
            crate::cardtrader::decisions::mark_resolved(self.0, seller_uid, ct_product_id).await
        })
    }

    fn prune_absent_pending_decisions<'a>(
        &'a self,
        seller_uid: &'a str,
        present_ct_ids: &'a [String],
    ) -> BoxFuture<'a, ApiResult<i64>> {
        Box::pin(async move {
            crate::cardtrader::decisions::prune_absent_pending(self.0, seller_uid, present_ct_ids)
                .await
        })
    }
}

/// Counters of applied actions. The plan counts what it means to do; these
/// count what was done, once each (the job logged "removed: 800" for 400
/// removals: the plan's count plus the destructive pass's).
const APPLIED_COUNTERS: [&str; 3] = ["updated", "matchedExisting", "removed"];

/// The standard reconcile of a fetched export: plan, apply, then the
/// destructive pass for linked products that left the export.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn reconcile_linked_listings(
    store: &dyn ReconcileStore,
    firestore: &dyn FirestoreStore,
    ct: &CardTraderClient,
    token: &str,
    seller_uid: &str,
    seller_name: &str,
    seller_country: &str,
    export: &ProductsExport,
    export_started_at: Option<&str>,
    import_new: bool,
    can_auto_destroy_ghosts: bool,
    emit: &(dyn Fn(Value) + Send + Sync),
) -> ApiResult<Value> {
    let listings = store.seller_listings(seller_uid).await?;
    let link_missing = store.link_missing_flags(seller_uid).await?;

    // Fail closed: open consolidations that cannot be read hold every shared
    // product's quantity for this run (migration 134 not applied, a database
    // error), so a group mid-consolidation never loses copies.
    let consolidating = match store.consolidating(seller_uid).await {
        Ok(open) => Some(open),
        Err(error) => {
            tracing::warn!(seller_uid, %error, "cardtrader reconcile: open consolidations unreadable; group quantities held");
            None
        }
    };
    let plan = plan_inventory_reconcile_with(
        export,
        &listings,
        &link_missing,
        consolidating.as_ref(),
        true,
        true,
    );
    let mut summary_note = consolidating
        .is_none()
        .then_some("open_consolidations_unreadable");
    let quantity_of: HashMap<&str, i64> = listings
        .iter()
        .map(|row| (row.id.as_str(), row.quantity_available))
        .collect();
    let mut summary = plan.summary.clone();
    for key in APPLIED_COUNTERS {
        summary[key] = json!(0);
    }
    if let Some(note) = summary_note.take() {
        summary["groupQuantitiesHeld"] = json!(note);
    }
    if !import_new {
        // Pokoin → CardTrader only: CardTrader-only products stay off Pokoin.
        summary["imported"] = json!(0);
        summary["notImported"] = json!(0);
    }

    // First row wins on a duplicate id, as the linear find did.
    let mut product_by_id: HashMap<&str, &NormalizedProduct> =
        HashMap::with_capacity(export.products.len());
    for product in &export.products {
        product_by_id.entry(product.id.as_str()).or_insert(product);
    }

    // Ask-and-remember decisions: when on, a CT product with no active Pokoin
    // listing is never force-imported nor auto-destroyed — it is recorded as a
    // pending mismatch and queued for ONE batched Poko prompt, and a remembered
    // choice is honoured. Loaded once; `newly_unnotified` collects the products
    // whose prompt has not been sent yet this run.
    let decisions_on = store.decisions_enabled();
    let decisions = if decisions_on {
        store.load_decisions(seller_uid).await.unwrap_or_default()
    } else {
        HashMap::new()
    };
    let mut newly_unnotified: Vec<PendingPromptCandidate> = Vec::new();

    emit(json!({ "phase": "export_done", "processed": 0, "total": plan.actions.len() }));

    // Batch metadata for imports (per game). With decisions on, every import
    // candidate needs its card metadata for the prompt preview, not just the
    // ones a push direction would import.
    let import_card_ids: Vec<String> = plan
        .actions
        .iter()
        .filter_map(|action| match action {
            PlannedAction::Import { card_id, .. }
                if (import_new || decisions_on) && !card_id.is_empty() =>
            {
                Some(card_id.clone())
            }
            _ => None,
        })
        .collect();
    let meta_by_card = store.card_metadata(&import_card_ids).await;

    emit(
        json!({ "phase": "import", "processed": 0, "total": plan.actions.len(), "inventory": summary["inventory"], "pokemonInventory": summary["pokemonInventory"] }),
    );

    // A 429 stops auto-destroying ghosts for this run: the rest are reported and
    // retried by the next reconcile (their link row keeps `missing_from_ct =
    // false`, so they are still ghosts).
    let mut ghost_destroy_stopped = false;
    let mut processed = 0i64;
    for action in &plan.actions {
        let result: ApiResult<()> = async {
            match action {
                PlannedAction::Unresolved { product_id, reason } => {
                    summary["unresolved"].incr(1);
                    summary["unresolvedItems"].as_array_mut().unwrap().push(json!({ "ctProductId": product_id, "reason": reason }));
                    Ok(())
                }
                PlannedAction::Noop { product_id, listing_id } => {
                    record_missing_link(store, seller_uid, &link_missing, &product_by_id, product_id, listing_id, &mut summary).await
                }
                PlannedAction::UpdateQty { product_id, listing_id, quantity } => {
                    record_missing_link(store, seller_uid, &link_missing, &product_by_id, product_id, listing_id, &mut summary).await?;
                    if store.apply_quantity(listing_id, *quantity, export_started_at).await?.is_none() {
                        // Written after the export was taken (webhook, checkout):
                        // the next complete export settles it.
                        ensure_counter(&mut summary, "staleSkipped", 1);
                        return Ok(());
                    }
                    summary["updated"].incr(1);
                    Ok(())
                }
                PlannedAction::UpdateGroupQty { product_id, primary_id, changes } => {
                    record_missing_link(store, seller_uid, &link_missing, &product_by_id, product_id, primary_id, &mut summary).await?;
                    // A copy the group gains from CardTrader is only real when no
                    // member was written after the export: the raise lands on a
                    // primary whose own row is old, so the per-row stale guard
                    // cannot see a sale or an edit of another member.
                    let raises = changes.iter().any(|(id, quantity)| *quantity > quantity_of.get(id.as_str()).copied().unwrap_or(0));
                    let hold_raises = raises
                        && match export_started_at {
                            Some(since) => store.group_written_after(seller_uid, &ct_source_listing_id(product_id), since).await,
                            None => false,
                        };
                    if hold_raises {
                        ensure_counter(&mut summary, "groupRaiseDeferred", 1);
                    }
                    let mut applied = 0;
                    for (listing_id, quantity) in changes {
                        if hold_raises && *quantity > quantity_of.get(listing_id.as_str()).copied().unwrap_or(0) {
                            continue;
                        }
                        if store.apply_quantity(listing_id, *quantity, export_started_at).await?.is_some() {
                            applied += 1;
                        } else {
                            ensure_counter(&mut summary, "staleSkipped", 1);
                        }
                    }
                    if applied > 0 {
                        summary["updated"].incr(1);
                    }
                    Ok(())
                }
                PlannedAction::Link { product_id, listing_id } => {
                    if let Some(product) = product_by_id.get(product_id.as_str()) {
                        let updated = store.link_listing(listing_id, product).await?;
                        if updated.is_none() {
                            summary["errors"].incr(1);
                            summary["errorItems"].as_array_mut().unwrap().push(json!({ "ctProductId": product_id, "reason": "link_failed" }));
                            return Ok(());
                        }
                        summary["matchedExisting"].incr(1);
                        // An in-doubt group create, linked now: the copies the
                        // product holds beyond what its members still have were
                        // sold or removed on Pokoin meanwhile; take them off.
                        let mut quantity = product.quantity;
                        let pending_copies = updated.as_ref().and_then(|row| row.get("pendingGroupCopies")).and_then(Value::as_i64);
                        // Our own create (a pending claim) stays a push; a listing
                        // matched to the seller's product is a match.
                        let origin = if pending_copies.is_some() { "push" } else { "match" };
                        if let Some(copies) = pending_copies {
                            if copies < product.quantity && ct.increment_product(token, product_id, copies - product.quantity).await.is_ok() {
                                ensure_counter(&mut summary, "settledInDoubtCreate", 1);
                                quantity = copies;
                            }
                        }
                        store.upsert_link(seller_uid, product_id, listing_id, &product.blueprint_id, quantity, origin, false).await?;
                    }
                    Ok(())
                }
                PlannedAction::Import { product_id, card_id, .. } if decisions_on => {
                    let Some(product) = product_by_id.get(product_id.as_str()) else {
                        return Ok(());
                    };
                    let decision = decisions.get(product_id.as_str()).map(|record| record.decision);
                    match decision {
                        // Remembered: leave it on CardTrader, never import or notify.
                        // The plan counted this as an import; it is not one.
                        Some(SyncDecision::KeepCtOnly) => {
                            ensure_counter(&mut summary, "imported", -1);
                            summary["keptCtOnly"].incr(1);
                            Ok(())
                        }
                        // Remembered: import into Pokoin now (reactivating an
                        // off-sale row), link it, and resolve the decision.
                        Some(SyncDecision::ImportToPokoin) => {
                            let meta = meta_by_card.get(card_id).cloned().unwrap_or(json!({}));
                            let created = store
                                .import_listing(seller_uid, seller_name, seller_country, product, card_id, true, &meta)
                                .await?;
                            let Some(created) = created else {
                                summary["errors"].incr(1);
                                summary["errorItems"].as_array_mut().unwrap().push(json!({ "ctProductId": product_id, "reason": "import_failed" }));
                                return Ok(());
                            };
                            let listing_id = clean_text_value(created.get("id").unwrap_or(&Value::Null), 80);
                            store
                                .upsert_link(seller_uid, product_id, &listing_id, &product.blueprint_id, product.quantity, "import", false)
                                .await?;
                            // The plan already counted this import; nothing to add.
                            let _ = store.mark_decision_resolved(seller_uid, product_id).await;
                            Ok(())
                        }
                        // Remembered: take it off CardTrader. A CardTrader write,
                        // so it needs the lock and a complete export, never a
                        // product an active sibling still sells from, and stops on
                        // the first 429 like the ghost pass.
                        Some(SyncDecision::RemoveFromCt) => {
                            // Never an import: undo the plan's count whatever the gates below do.
                            ensure_counter(&mut summary, "imported", -1);
                            if can_auto_destroy_ghosts && !ghost_destroy_stopped {
                                let has_sibling = store.has_active_sibling(seller_uid, product_id).await.unwrap_or(true);
                                if !has_sibling {
                                    let _ = ct.update_product(token, product_id, json!({ "quantity": 0 })).await;
                                    let existing = store.find_existing_off_sale(seller_uid, product_id).await.ok().flatten();
                                    let listing_id = existing.as_ref().map(|(id, _, _)| id.as_str()).unwrap_or("");
                                    let removed = match ct.destroy_product(token, product_id).await {
                                        Ok(_) => true,
                                        // Already gone off CardTrader: settled.
                                        Err(error) if error.code.as_deref() == Some("cardtrader_http_404") => true,
                                        Err(error) if error.code.as_deref() == Some("cardtrader_http_429") => {
                                            ghost_destroy_stopped = true;
                                            false
                                        }
                                        Err(_) => false,
                                    };
                                    if removed {
                                        if !listing_id.is_empty() {
                                            store
                                                .upsert_link(seller_uid, product_id, listing_id, &product.blueprint_id, 0, "user_removed", true)
                                                .await?;
                                        }
                                        summary["removedFromCt"].incr(1);
                                        summary["ghostsDestroyed"].incr(1);
                                        let _ = store.mark_decision_resolved(seller_uid, product_id).await;
                                    } else {
                                        summary["errors"].incr(1);
                                    }
                                }
                            }
                            Ok(())
                        }
                        // Pending or no decision yet: record the mismatch and
                        // queue it for the one batched prompt. Never imported and
                        // never destroyed here — that is the whole point.
                        _ => {
                            // Awaiting the seller: never an import, undo the plan's count.
                            ensure_counter(&mut summary, "imported", -1);
                            let existing = store.find_existing_off_sale(seller_uid, product_id).await.unwrap_or(None);
                            let (mismatch_kind, existing_listing_id) = match &existing {
                                Some((listing_id, _, _)) => (MismatchKind::OffSaleOnPokoin, Some(listing_id.clone())),
                                None => (MismatchKind::CtOnly, None),
                            };
                            let meta = meta_by_card.get(card_id).cloned().unwrap_or(json!({}));
                            let card_name = if !product.name.is_empty() {
                                product.name.clone()
                            } else {
                                clean_text_value(meta.get("card_name").unwrap_or(&Value::Null), 240)
                            };
                            let candidate = PendingPromptCandidate {
                                ct_product_id: product_id.clone(),
                                blueprint_id: product.blueprint_id.clone(),
                                card_id: card_id.clone(),
                                game: marketplace_game_for_product(product).to_string(),
                                card_name,
                                set_name: clean_text_value(meta.get("set_name").unwrap_or(&Value::Null), 240),
                                card_image_url: clean_text_value(meta.get("card_image_url").unwrap_or(&Value::Null), 500),
                                condition: product.condition.to_string(),
                                language: product.language.to_string(),
                                ct_quantity: product.quantity,
                                ct_price_pkn: product.price_pkn.unwrap_or(0.0),
                                sealed: false,
                                mismatch_kind,
                                existing_listing_id,
                            };
                            let needs_notify = store.upsert_pending_decision(seller_uid, &candidate).await.unwrap_or(false);
                            summary["awaitingDecision"].incr(1);
                            if needs_notify {
                                newly_unnotified.push(candidate);
                            }
                            Ok(())
                        }
                    }
                }
                PlannedAction::Import { .. } if !import_new => {
                    summary["notImported"].incr(1);
                    Ok(())
                }
                PlannedAction::Import { product_id, card_id, .. } => {
                    if let Some(product) = product_by_id.get(product_id.as_str()) {
                        let reactivate = link_missing.get(product_id).copied().unwrap_or(true);
                        let meta = meta_by_card.get(card_id).cloned().unwrap_or(json!({}));
                        let created = store
                            .import_listing(seller_uid, seller_name, seller_country, product, card_id, reactivate, &meta)
                            .await?;
                        let Some(created) = created else {
                            summary["errors"].incr(1);
                            summary["errorItems"].as_array_mut().unwrap().push(json!({ "ctProductId": product_id, "reason": "import_failed" }));
                            return Ok(());
                        };
                        let listing_id = clean_text_value(created.get("id").unwrap_or(&Value::Null), 80);
                        let row_status = clean_text_value(created.get("status").unwrap_or(&Value::Null), 20);
                        // A ghost: a live CardTrader product whose only Pokoin
                        // listing is off sale (paused/inactive/sold-out). The plan
                        // counted it as an import; it is not one, and leaving it
                        // silently for sale is the bug this catches
                        // (docs/CARDTRADER_SELLER_SYNC.md). `!reactivate` is
                        // `missing_from_ct == false`: a link row exists, so the
                        // product was never truly absent from CardTrader.
                        if crate::cardtrader::push::off_sale(&row_status) && !reactivate {
                            ensure_counter(&mut summary, "imported", -1);
                            summary["ghostOffSale"].incr(1);
                            if let Some(items) = summary["ghostOffSaleItems"].as_array_mut() {
                                if items.len() < 50 {
                                    items.push(json!({
                                        "ctProductId": product_id,
                                        "listingId": listing_id,
                                        "status": row_status,
                                        "cardName": clean_text_value(created.get("card_name").unwrap_or(&Value::Null), 120),
                                    }));
                                }
                            }
                            tracing::warn!(
                                seller_uid = %seller_uid,
                                product_id = %product_id,
                                listing_id = %listing_id,
                                status = %row_status,
                                "cardtrader reconcile: off-sale listing still for sale on CardTrader (ghost)"
                            );
                            if can_auto_destroy_ghosts && !ghost_destroy_stopped {
                                // Never destroy a product an active listing still
                                // sells from; an unknown answer (a database error)
                                // is treated as "has a sibling", so the ghost is
                                // only reported and the next reconcile retries it.
                                let has_sibling = store.has_active_sibling(seller_uid, product_id).await.unwrap_or(true);
                                if !has_sibling {
                                    let _ = ct.update_product(token, product_id, json!({ "quantity": 0 })).await;
                                    match ct.destroy_product(token, product_id).await {
                                        Ok(_) => {
                                            store
                                                .upsert_link(seller_uid, product_id, &listing_id, &product.blueprint_id, 0, "ghost_cleanup", true)
                                                .await?;
                                            summary["ghostsDestroyed"].incr(1);
                                        }
                                        // Already gone: the product is off CardTrader.
                                        Err(error) if error.code.as_deref() == Some("cardtrader_http_404") => {
                                            store
                                                .upsert_link(seller_uid, product_id, &listing_id, &product.blueprint_id, 0, "ghost_cleanup", true)
                                                .await?;
                                            summary["ghostsDestroyed"].incr(1);
                                        }
                                        // Rate limited: stop destroying ghosts for
                                        // this run. The link row keeps
                                        // missing_from_ct = false, so the rest are
                                        // still ghosts the next reconcile retries.
                                        Err(error) if error.code.as_deref() == Some("cardtrader_http_429") => {
                                            ghost_destroy_stopped = true;
                                            summary["ghostDestroyFailed"].incr(1);
                                        }
                                        Err(_) => {
                                            summary["ghostDestroyFailed"].incr(1);
                                        }
                                    }
                                }
                            }
                            return Ok(());
                        }
                        store
                            .upsert_link(
                                seller_uid,
                                product_id,
                                &listing_id,
                                &product.blueprint_id,
                                product.quantity,
                                "import",
                                false,
                            )
                            .await?;
                    }
                    Ok(())
                }
                PlannedAction::Remove { .. } => Ok(()),
            }
        }
        .await;
        if let Err(error) = result {
            summary["errors"].incr(1);
            summary["errorItems"]
                .as_array_mut()
                .unwrap()
                .push(json!({ "reason": error.message }));
        }
        processed += 1;
        if processed % 25 == 0 || processed == plan.actions.len() as i64 {
            emit(json!({
                "phase": "import", "processed": processed, "total": plan.actions.len(),
                "inventory": summary["inventory"], "pokemonInventory": summary["pokemonInventory"],
                "imported": summary["imported"], "updated": summary["updated"],
                "matchedExisting": summary["matchedExisting"],
            }));
        }
    }

    if decisions_on {
        // Pending rows that vanished from a complete export are stale: drop them
        // so they cannot be re-prompted forever.
        if plan.allow_destructive {
            let present: Vec<String> = export
                .products
                .iter()
                .map(|product| product.id.clone())
                .collect();
            let _ = store
                .prune_absent_pending_decisions(seller_uid, &present)
                .await;
        }
        // One batched Poko message per reconcile run; failures never fail the sync.
        if !newly_unnotified.is_empty() {
            let event_id = format!("ct-sync-{}", uuid::Uuid::new_v4());
            match crate::cardtrader::decisions::notify_seller_via_poko(
                firestore,
                seller_uid,
                &newly_unnotified,
                &event_id,
            )
            .await
            {
                Ok(()) => {
                    let ids: Vec<String> = newly_unnotified
                        .iter()
                        .map(|candidate| candidate.ct_product_id.clone())
                        .collect();
                    let _ = store
                        .mark_decisions_notified(seller_uid, &ids, &event_id)
                        .await;
                    summary["pokoNotified"].set_i64(ids.len() as i64);
                }
                Err(error) => {
                    tracing::warn!(seller_uid, error = %error.message, "cardtrader reconcile: poko sync prompt failed");
                }
            }
        }
    }

    // Destructive pass: vanished products with sale evidence classification.
    if plan.allow_destructive {
        // (product_id, listing row) for linked listings whose product left the
        // export. Synthetic import placeholders are never removal candidates.
        let listing_by_id: HashMap<&str, &ListingRow> =
            listings.iter().map(|row| (row.id.as_str(), row)).collect();
        let mut vanished: Vec<(String, ListingRow)> = Vec::new();
        for action in &plan.actions {
            if let PlannedAction::Remove {
                product_id,
                listing_id,
                source_id,
            } = action
            {
                if listing_id.starts_with("import:") {
                    continue;
                }
                let found = listing_by_id.get(listing_id.as_str());
                let row = found
                    .filter(|row| row.source_listing_id == *source_id)
                    .map(|row| (*row).clone())
                    .unwrap_or(ListingRow {
                        id: listing_id.clone(),
                        card_id: String::new(),
                        quantity_available: 0,
                        status: String::new(),
                        source_listing_id: source_id.clone(),
                        created_ms: found.and_then(|row| row.created_ms),
                    });
                vanished.push((product_id.clone(), row));
            }
        }

        // Sale evidence comes from CardTrader's own seller orders, never from
        // "it vanished from the export". No data ⇒ Unknown: take it down,
        // claim nothing. Fetched only when something newly vanished.
        let mut sales: Option<HashMap<String, Vec<(Value, Value)>>> = None;
        if !vanished.is_empty() {
            if let Ok(orders) = ct
                .fetch_seller_sale_orders(token, &sale_evidence_from(&SALE_EVIDENCE_DAYS), 100, 50)
                .await
            {
                sales = Some(sale_items_by_product(&orders));
            }
        }
        let mut marked: HashSet<String> = HashSet::new();
        for (product_id, listing) in vanished {
            let verdict =
                classify_vanished_product(&product_id, listing.created_ms, sales.as_ref());
            match verdict {
                VanishedVerdict::Sold { sales: matched } => {
                    let _ = store.apply_quantity(&listing.id, 0, None).await?;
                    ensure_counter(&mut summary, "soldOnCardTrader", 1);
                    // Record missed sales once each (Firestore create = claim).
                    for (order, item) in matched {
                        let id = crate::cardtrader::webhook::event_doc_id(
                            seller_uid,
                            &clean_text_value(order.get("id").unwrap_or(&Value::Null), 40),
                            &crate::cardtrader::webhook::order_item_id(&item),
                        );
                        match firestore
                            .create_doc(
                                crate::cardtrader::webhook::EVENTS_COLLECTION,
                                &id,
                                json!({
                                    "uid": seller_uid,
                                    "orderId": clean_text_value(order.get("id").unwrap_or(&Value::Null), 40),
                                    "orderItemId": crate::cardtrader::webhook::order_item_id(&item),
                                    "cause": "reconcile",
                                    "listingId": listing.id,
                                    "quantity": i64_field(&item, &["quantity"]).unwrap_or(1).max(1),
                                    "productId": crate::error::clean_text_value(item.get("product_id").unwrap_or(&Value::Null), 80),
                                    "createdAt": crate::time_util::iso_from_ms(crate::time_util::now_ms()),
                                }),
                            )
                            .await
                        {
                            Ok(()) => {
                                let _ = crate::cardtrader::webhook::record_cardtrader_sale(
                                    firestore,
                                    seller_uid,
                                    &order,
                                    &item,
                                    &json!({ "id": listing.id, "card_id": listing.card_id }),
                                    "",
                                )
                                .await;
                            }
                            Err(_) => {}
                        }
                    }
                }
                VanishedVerdict::Delisted | VanishedVerdict::Unknown => {
                    let _ = store.delist(&listing.id).await?;
                    ensure_counter(&mut summary, "delisted", 1);
                }
            }
            summary["removed"].incr(1);
            // One link row per product, even when several listings shared it.
            if marked.insert(product_id.clone()) {
                // A link row that cannot be written is one error, never the
                // end of the run: the listings are already settled above.
                if let Err(error) = store
                    .upsert_link(seller_uid, &product_id, &listing.id, "", 0, "import", true)
                    .await
                {
                    summary["errors"].incr(1);
                    summary["errorItems"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({ "ctProductId": product_id, "reason": error.message }));
                }
            }
        }
    }

    emit(json!({
        "phase": "finishing", "processed": plan.actions.len(), "total": plan.actions.len(),
        "inventory": summary["inventory"], "pokemonInventory": summary["pokemonInventory"],
    }));

    let mut persisted = summary.clone();
    persisted["running"] = json!(false);
    persisted["phase"] = json!("done");
    persisted["processed"] = json!(plan.actions.len());
    persisted["unresolvedItems"] = truncate_array(&persisted["unresolvedItems"], 25);
    persisted["errorItems"] = truncate_array(&persisted["errorItems"], 25);

    // The plan's gate, not the HTTP one: an unparsed export or a blocked mass
    // removal is an incomplete sync that the periodic job must report.
    let (allow_destructive, gate_reason) = (plan.allow_destructive, plan.gate_reason);
    store
        .record_sync(
            seller_uid,
            persisted["errors"].as_i64().unwrap_or(0) == 0,
            !allow_destructive,
            if allow_destructive { "" } else { gate_reason },
            &persisted,
            summary["inventory"].as_i64().unwrap_or(0),
            allow_destructive,
        )
        .await?;

    Ok(json!({
        "ok": true,
        "incomplete": !allow_destructive,
        "connected": true,
        "complete": allow_destructive,
        "destructiveSkipped": !allow_destructive,
        "gateReason": gate_reason,
        "summary": persisted,
    }))
}

/// A listing can be linked by its `ct:<product>` source without a product-link
/// row: another channel set that source (Card Rails' own CardTrader push), so
/// none of Pokoin's import, push or match paths wrote one. The webhook still
/// finds it by source, but the row is how settled removals and link counts
/// see it: record it the first time the product is seen in an export
/// (2026-10-14: 2 of a seller's 1,463 linked listings had none).
#[allow(clippy::too_many_arguments)]
async fn record_missing_link(
    store: &dyn ReconcileStore,
    seller_uid: &str,
    link_missing: &HashMap<String, bool>,
    product_by_id: &HashMap<&str, &NormalizedProduct>,
    product_id: &str,
    listing_id: &str,
    summary: &mut Value,
) -> ApiResult<()> {
    // Rows written by this run (an import placeholder) are not listings yet.
    if link_missing.contains_key(product_id) || listing_id.starts_with("import:") {
        return Ok(());
    }
    let Some(product) = product_by_id.get(product_id) else {
        return Ok(());
    };
    store
        .upsert_link(
            seller_uid,
            product_id,
            listing_id,
            &product.blueprint_id,
            product.quantity,
            "match",
            false,
        )
        .await?;
    ensure_counter(summary, "linksRecorded", 1);
    Ok(())
}

fn ensure_counter(summary: &mut Value, key: &str, delta: i64) {
    let current = summary.get(key).and_then(Value::as_i64).unwrap_or(0);
    summary[key] = json!(current + delta);
}

fn truncate_array(value: &Value, limit: usize) -> Value {
    match value.as_array() {
        Some(rows) => Value::Array(rows.iter().take(limit).cloned().collect()),
        None => json!([]),
    }
}

fn sale_evidence_from(days: &i64) -> String {
    let from_ms = crate::time_util::now_ms() - days * 86_400_000;
    crate::time_util::utc_day_key_from_ms(from_ms)
}

/// Start day of the 1-Day Ready order read: two days before the last
/// successful sync (late-confirmed orders still land), never older than the
/// evidence window. A first sync, or an unreadable record, reads the window.
fn incremental_evidence_from(last_ok_sync_ms: Option<i64>, now_ms: i64) -> String {
    let window_ms = now_ms - SALE_EVIDENCE_DAYS * 86_400_000;
    let from_ms = last_ok_sync_ms
        .map(|ms| (ms - 2 * 86_400_000).max(window_ms))
        .unwrap_or(window_ms);
    crate::time_util::utc_day_key_from_ms(from_ms)
}

async fn last_ok_sync_ms(db: &DbPools, seller_uid: &str) -> Option<i64> {
    let row = read_seller_sync(db, seller_uid).await.ok().flatten()?;
    if row.get("last_sync_ok") != Some(&Value::Bool(true)) {
        return None;
    }
    crate::time_util::ms_from_iso(row.get("last_sync_at")?.as_str()?)
}

/// 1-Day Ready pass: assets table + hide public copies + record 1dr sales.
#[allow(clippy::too_many_arguments)]
async fn reconcile_one_day_ready_assets(
    db: &DbPools,
    firestore: &dyn FirestoreStore,
    ct: &CardTraderClient,
    seller_uid: &str,
    products: &[NormalizedProduct],
    allow_destructive: bool,
    gate_reason: &str,
    summary: &mut Value,
    emit: &(dyn Fn(Value) + Send + Sync),
    token: &str,
) -> ApiResult<Value> {
    summary["mode"] = json!("one_day_ready");
    summary["assets"] = json!(0);
    summary["assetCards"] = json!(0);
    summary["assetValuePkn"] = json!(0);
    summary["hiddenListings"] = json!(0);

    let mut pokemon_products = Vec::new();
    for product in products {
        if !is_pokemon_product(product) {
            summary["skippedNonPokemon"].incr(1);
            continue;
        }
        summary["pokemonInventory"].incr(1);
        pokemon_products.push(product);
    }

    emit(json!({
        "phase": "import", "processed": 0, "total": pokemon_products.len(),
        "inventory": summary["inventory"], "pokemonInventory": summary["pokemonInventory"],
    }));

    let card_ids: Vec<String> = pokemon_products
        .iter()
        .map(|p| public_card_id_from_blueprint(&p.blueprint_id).unwrap_or_default())
        .collect();
    let meta_by_card = card_metadata_many(db, &card_ids, "pokemon").await;

    let mut rows: Vec<Value> = Vec::new();
    let mut processed = 0i64;
    for product in &pokemon_products {
        let card_id = public_card_id_from_blueprint(&product.blueprint_id).unwrap_or_default();
        let meta = meta_by_card.get(&card_id).cloned().unwrap_or(json!({}));
        let row = one_day_ready_asset_row(product, &card_id, &meta);
        let write = db
            .write(
                "pokemon",
                UPSERT_1DR_ASSET_SQL,
                &[
                    json!(seller_uid),
                    row["ctProductId"].clone(),
                    row["blueprintId"].clone(),
                    row["cardId"].clone(),
                    row["cardName"].clone(),
                    row["setName"].clone(),
                    row["collectorNumber"].clone(),
                    row["cardImageUrl"].clone(),
                    row["condition"].clone(),
                    row["language"].clone(),
                    row["reverse"].clone(),
                    row["firstEdition"].clone(),
                    row["signed"].clone(),
                    row["altered"].clone(),
                    row["graded"].clone(),
                    row["quantity"].clone(),
                    row["pricePkn"].clone(),
                ],
            )
            .await;
        match write {
            Ok(_) => rows.push(row),
            Err(error) => {
                summary["errors"].incr(1);
                summary["errorItems"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({ "ctProductId": product.id, "reason": error.message }));
            }
        }
        processed += 1;
        if processed == pokemon_products.len() as i64 || processed % 25 == 0 {
            emit(json!({
                "phase": "import", "processed": processed, "total": pokemon_products.len(),
                "inventory": summary["inventory"], "pokemonInventory": summary["pokemonInventory"],
            }));
        }
    }

    // Only a complete, error-free pass may delete assets CardTrader no longer has.
    if allow_destructive && summary["errors"].as_i64() == Some(0) {
        let keep: Vec<Value> = rows.iter().map(|row| row["ctProductId"].clone()).collect();
        let removed = db
            .write(
                "pokemon",
                "delete from public.marketplace_cardtrader_1dr_assets where seller_uid = $1 and not (ct_product_id = any($2::text[]))",
                &[json!(seller_uid), json!(keep)],
            )
            .await?
            .len() as i64;
        summary["removed"].set_i64(removed);
    }
    let hidden = hide_imported_cardtrader_listings(db, seller_uid, false)
        .await
        .unwrap_or(0);
    summary["hiddenListings"] = json!(hidden);
    let totals = one_day_ready_totals(&rows);
    summary["assets"] = totals["products"].clone();
    summary["assetCards"] = totals["cards"].clone();
    summary["assetValuePkn"] = totals["valuePkn"].clone();

    // 1dr sales since the last successful sync, once each.
    let mut one_day_ready_sales = 0i64;
    let evidence_from = incremental_evidence_from(
        last_ok_sync_ms(db, seller_uid).await,
        crate::time_util::now_ms(),
    );
    if let Ok(orders) = ct
        .fetch_seller_sale_orders(token, &evidence_from, 100, 50)
        .await
    {
        let sales = sale_items_by_product(&orders);
        let mut flat: Vec<(Value, Value)> = Vec::new();
        for list in sales.values() {
            flat.extend(list.iter().cloned());
        }
        for (order, item) in flat {
            let id = crate::cardtrader::webhook::event_doc_id(
                seller_uid,
                &clean_text_value(order.get("id").unwrap_or(&Value::Null), 40),
                &crate::cardtrader::webhook::order_item_id(&item),
            );
            match firestore
                .create_doc(
                    crate::cardtrader::webhook::EVENTS_COLLECTION,
                    &id,
                    json!({
                        "uid": seller_uid,
                        "orderId": clean_text_value(order.get("id").unwrap_or(&Value::Null), 40),
                        "orderItemId": crate::cardtrader::webhook::order_item_id(&item),
                        "cause": "1dr",
                        "productId": clean_text(item.get("product_id").or_else(|| item.get("productId")).and_then(crate::error::scalar_text).as_deref(), 80),
                        "createdAt": crate::time_util::iso_from_ms(crate::time_util::now_ms()),
                    }),
                )
                .await
            {
                Ok(()) => {
                    let blueprint_id = item
                        .get("blueprint_id")
                        .or_else(|| item.get("blueprintId"))
                        .and_then(crate::error::scalar_text)
                        .unwrap_or_default();
                    let _ = crate::cardtrader::webhook::record_cardtrader_sale(
                        firestore,
                        seller_uid,
                        &order,
                        &item,
                        &json!({
                            "id": format!("ct:{}", clean_text(item.get("product_id").or_else(|| item.get("productId")).and_then(crate::error::scalar_text).as_deref(), 80)),
                            "card_id": public_card_id_from_blueprint(&blueprint_id).unwrap_or_default(),
                        }),
                        "1dr",
                    )
                    .await;
                    one_day_ready_sales += 1;
                }
                Err(error) if error.status == 409 => {}
                Err(_) => {}
            }
        }
    }
    summary["oneDayReadySales"] = json!(one_day_ready_sales);

    let mut persisted = summary.clone();
    persisted["running"] = json!(false);
    persisted["phase"] = json!("done");
    persisted["unresolvedItems"] = truncate_array(&persisted["unresolvedItems"], 25);
    persisted["errorItems"] = truncate_array(&persisted["errorItems"], 25);
    record_seller_sync(
        db,
        seller_uid,
        summary["errors"].as_i64().unwrap_or(0) == 0,
        !allow_destructive,
        if allow_destructive { "" } else { gate_reason },
        &persisted,
        summary["inventory"].as_i64().unwrap_or(0),
        allow_destructive,
    )
    .await?;
    Ok(json!({
        "ok": true,
        "oneDayReady": true,
        "incomplete": !allow_destructive,
        "connected": true,
        "complete": allow_destructive,
        "destructiveSkipped": !allow_destructive,
        "summary": persisted,
    }))
}

/// `withLastSold` pricing for the assets endpoint.
pub async fn with_last_sold(db: &DbPools, rows: Vec<Value>) -> Vec<Value> {
    let ids: Vec<String> = rows
        .iter()
        .filter_map(|row| {
            row.get("blueprint_id")
                .map(|v| crate::error::clean_text_value(v, 40))
        })
        .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()))
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();
    let mut book = std::collections::HashMap::new();
    if !ids.is_empty() {
        if let Ok(sold_rows) = db
            .query("pokemon", SOLD_BY_BLUEPRINT_SQL, &[json!(ids)])
            .await
        {
            book = last_sold_book(&sold_rows);
        }
    }
    rows.into_iter()
        .map(|mut row| {
            let blueprint = clean_text_value(row.get("blueprint_id").unwrap_or(&Value::Null), 80);
            if let Some((day, pkn)) = book.get(&blueprint) {
                row["market_pkn"] = json!(pkn);
                row["market_day"] = json!(day);
            } else {
                row["market_pkn"] = Value::Null;
                row["market_day"] = Value::Null;
            }
            row
        })
        .collect()
}

#[cfg(test)]
mod ghost_tests {
    use super::{reconcile_linked_listings, ReconcileStore};
    use crate::cardtrader::client::CardTraderClient;
    use crate::cardtrader::sync_core::{
        normalize_product, ListingRow, NormalizedProduct, ProductsExport,
    };
    use crate::error::ApiResult;
    use crate::firebase::MemoryFirestore;
    use futures_util::future::BoxFuture;
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// Every `upsert_link` the mock records: `(ct_product_id, origin, missing_from_ct, qty)`.
    type UpsertLog = Arc<Mutex<Vec<(String, String, bool, i64)>>>;

    /// An in-memory [`ReconcileStore`]: empty listings (so the product resolves
    /// as an import), a fixed `link_missing` map, the off-sale row
    /// `import_listing` answers, a configurable `has_active_sibling`, and every
    /// `upsert_link` recorded as `(ct_product_id, origin, missing_from_ct, qty)`.
    struct MockStore {
        link_missing: HashMap<String, bool>,
        import_result: Option<Value>,
        has_sibling: bool,
        upserted: UpsertLog,
    }

    impl MockStore {
        fn new(
            link_missing: HashMap<String, bool>,
            import_result: Value,
            has_sibling: bool,
        ) -> Self {
            Self {
                link_missing,
                import_result: Some(import_result),
                has_sibling,
                upserted: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    impl ReconcileStore for MockStore {
        fn seller_listings<'a>(
            &'a self,
            _seller_uid: &'a str,
        ) -> BoxFuture<'a, ApiResult<Vec<ListingRow>>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn link_missing_flags<'a>(
            &'a self,
            _seller_uid: &'a str,
        ) -> BoxFuture<'a, ApiResult<HashMap<String, bool>>> {
            let flags = self.link_missing.clone();
            Box::pin(async move { Ok(flags) })
        }
        fn card_metadata<'a>(&'a self, _card_ids: &'a [String]) -> BoxFuture<'a, Value> {
            Box::pin(async { json!({}) })
        }
        fn apply_quantity<'a>(
            &'a self,
            _listing_id: &'a str,
            _quantity: i64,
            _export_started_at: Option<&'a str>,
        ) -> BoxFuture<'a, ApiResult<Option<Value>>> {
            Box::pin(async { Ok(None) })
        }
        fn link_listing<'a>(
            &'a self,
            _listing_id: &'a str,
            _product: &'a NormalizedProduct,
        ) -> BoxFuture<'a, ApiResult<Option<Value>>> {
            Box::pin(async { Ok(None) })
        }
        #[allow(clippy::too_many_arguments)]
        fn import_listing<'a>(
            &'a self,
            _seller_uid: &'a str,
            _seller_name: &'a str,
            _seller_country: &'a str,
            _product: &'a NormalizedProduct,
            _card_id: &'a str,
            _reactivate_hidden: bool,
            _meta: &'a Value,
        ) -> BoxFuture<'a, ApiResult<Option<Value>>> {
            let result = self.import_result.clone();
            Box::pin(async move { Ok(result) })
        }
        fn delist<'a>(&'a self, _listing_id: &'a str) -> BoxFuture<'a, ApiResult<Option<Value>>> {
            Box::pin(async { Ok(None) })
        }
        #[allow(clippy::too_many_arguments)]
        fn upsert_link<'a>(
            &'a self,
            _seller_uid: &'a str,
            ct_product_id: &'a str,
            _listing_id: &'a str,
            _blueprint_id: &'a str,
            quantity: i64,
            origin: &'a str,
            missing_from_ct: bool,
        ) -> BoxFuture<'a, ApiResult<()>> {
            let log = self.upserted.clone();
            let ct_product_id = ct_product_id.to_string();
            let origin = origin.to_string();
            Box::pin(async move {
                log.lock()
                    .unwrap()
                    .push((ct_product_id, origin, missing_from_ct, quantity));
                Ok(())
            })
        }
        fn has_active_sibling<'a>(
            &'a self,
            _seller_uid: &'a str,
            _ct_product_id: &'a str,
        ) -> BoxFuture<'a, ApiResult<bool>> {
            let has = self.has_sibling;
            Box::pin(async move { Ok(has) })
        }
        #[allow(clippy::too_many_arguments)]
        fn record_sync<'a>(
            &'a self,
            _seller_uid: &'a str,
            _ok: bool,
            _incomplete: bool,
            _error: &'a str,
            _summary: &'a Value,
            _export_count: i64,
            _complete: bool,
        ) -> BoxFuture<'a, ApiResult<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    /// A fake CardTrader: `PUT`/`DELETE /products/:id` answer `delete_status`
    /// for DELETE (200 success, 404 already gone, 429 rate limited); every call
    /// is logged as `"<METHOD> <path>"`. Shared with `decision_tests`.
    pub(super) async fn fake_ct(delete_status: u16) -> (String, Arc<Mutex<Vec<String>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let seen = log.clone();
        let app = axum::Router::new().fallback(move |request: axum::extract::Request| {
            let seen = seen.clone();
            async move {
                let method = request.method().clone();
                let path = request.uri().path().to_string();
                seen.lock().unwrap().push(format!("{method} {path}"));
                if method == axum::http::Method::DELETE && delete_status != 200 {
                    let status = axum::http::StatusCode::from_u16(delete_status).unwrap();
                    return (status, axum::Json(json!({ "error": "no" })));
                }
                (
                    axum::http::StatusCode::OK,
                    axum::Json(json!({ "ok": true })),
                )
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{addr}"), log)
    }

    /// The ghost product: live on CardTrader (id 900001), a mapped blueprint
    /// (110481 → card 220962), no Pokoin user data field. Shared with
    /// `decision_tests`.
    pub(super) fn ghost_product() -> NormalizedProduct {
        normalize_product(&json!({
            "id": 900001, "blueprint_id": 110481, "game_id": 5, "quantity": 1,
            "name_en": "Espurr", "price_cents": 250,
            "properties_hash": { "condition": "Near Mint", "pokemon_language": "en", "collector_number": "58/102" },
        }))
    }

    async fn run_reconcile(
        store: &MockStore,
        can_auto_destroy: bool,
        delete_status: u16,
    ) -> (Value, Arc<Mutex<Vec<String>>>) {
        let (base, log) = fake_ct(delete_status).await;
        let ct = CardTraderClient::with_base(base);
        let firestore = MemoryFirestore::new();
        let export = ProductsExport {
            products: vec![ghost_product()],
            ..Default::default()
        };
        let emit = |_: Value| {};
        let result = reconcile_linked_listings(
            store,
            &firestore,
            &ct,
            "token",
            "seller-1",
            "alice",
            "IT",
            &export,
            None,
            true,
            can_auto_destroy,
            &emit,
        )
        .await
        .expect("reconcile");
        (result, log)
    }

    fn missing_false() -> HashMap<String, bool> {
        let mut map = HashMap::new();
        map.insert("900001".to_string(), false);
        map
    }

    /// An off-sale listing whose product is still live on CardTrader and whose
    /// link row says the product was never absent (`missing_from_ct = false`):
    /// with auto-destroy on it is destroyed, reported as a ghost, and not an
    /// import.
    #[tokio::test]
    async fn an_inactive_ghost_is_destroyed_when_auto_destroy_is_on() {
        let store = MockStore::new(
            missing_false(),
            json!({ "id": "listing-1", "status": "inactive", "card_name": "Espurr" }),
            false,
        );
        let (result, log) = run_reconcile(&store, true, 200).await;
        let summary = &result["summary"];
        assert_eq!(summary["ghostOffSale"], json!(1));
        assert_eq!(summary["ghostsDestroyed"], json!(1));
        assert_eq!(summary["ghostDestroyFailed"], json!(0));
        assert_eq!(summary["imported"], json!(0), "a ghost is not an import");
        assert_eq!(
            summary["ghostOffSaleItems"][0]["ctProductId"],
            json!("900001")
        );
        assert_eq!(
            summary["ghostOffSaleItems"][0]["listingId"],
            json!("listing-1")
        );
        assert_eq!(summary["ghostOffSaleItems"][0]["status"], json!("inactive"));
        let calls = log.lock().unwrap();
        assert!(
            calls.contains(&"PUT /products/900001".to_string()),
            "quantity zeroed first"
        );
        assert!(
            calls.contains(&"DELETE /products/900001".to_string()),
            "the ghost product is destroyed"
        );
        let upserted = store.upserted.lock().unwrap();
        assert!(
            upserted
                .iter()
                .any(|(pid, origin, missing, qty)| pid == "900001"
                    && origin == "ghost_cleanup"
                    && *missing
                    && *qty == 0),
            "the link row is marked missing_from_ct: {upserted:?}"
        );
    }

    /// The same ghost with auto-destroy off: reported, never touched on
    /// CardTrader, and not counted as an import.
    #[tokio::test]
    async fn an_inactive_ghost_is_only_reported_when_auto_destroy_is_off() {
        let store = MockStore::new(
            missing_false(),
            json!({ "id": "listing-1", "status": "inactive", "card_name": "Espurr" }),
            false,
        );
        let (result, log) = run_reconcile(&store, false, 200).await;
        let summary = &result["summary"];
        assert_eq!(summary["ghostOffSale"], json!(1));
        assert_eq!(summary["ghostsDestroyed"], json!(0));
        assert_eq!(summary["imported"], json!(0));
        assert!(
            log.lock().unwrap().is_empty(),
            "no CardTrader write when auto-destroy is off"
        );
        assert!(
            store.upserted.lock().unwrap().is_empty(),
            "no link cleanup when auto-destroy is off"
        );
    }

    /// An off-sale row that shares its product with an active sibling: the
    /// sibling still sells from it, so it is never destroyed.
    #[tokio::test]
    async fn a_ghost_with_an_active_sibling_is_not_destroyed() {
        let store = MockStore::new(
            missing_false(),
            json!({ "id": "listing-1", "status": "inactive", "card_name": "Espurr" }),
            true,
        );
        let (result, log) = run_reconcile(&store, true, 200).await;
        let summary = &result["summary"];
        assert_eq!(summary["ghostOffSale"], json!(1));
        assert_eq!(summary["ghostsDestroyed"], json!(0));
        assert!(
            log.lock().unwrap().is_empty(),
            "an active sibling still sells from the product"
        );
        assert!(store.upserted.lock().unwrap().is_empty());
    }

    /// A product that was truly missing (`missing_from_ct = true`, so
    /// `reactivate = true`) and is restocked: a normal import, never a ghost.
    #[tokio::test]
    async fn a_restocked_product_is_a_normal_import_not_a_ghost() {
        let mut link_missing = HashMap::new();
        link_missing.insert("900001".to_string(), true);
        let store = MockStore::new(
            link_missing,
            json!({ "id": "listing-1", "status": "active", "card_name": "Espurr" }),
            false,
        );
        let (result, log) = run_reconcile(&store, true, 200).await;
        let summary = &result["summary"];
        assert_eq!(
            summary["ghostOffSale"],
            json!(0),
            "reactivate=true is not a ghost"
        );
        assert_eq!(summary["ghostsDestroyed"], json!(0));
        assert_eq!(summary["imported"], json!(1), "counted as a normal import");
        assert!(log.lock().unwrap().is_empty(), "a restock is not destroyed");
        let upserted = store.upserted.lock().unwrap();
        assert!(
            upserted
                .iter()
                .any(|(pid, origin, missing, _)| pid == "900001"
                    && origin == "import"
                    && !*missing),
            "the restock is linked normally: {upserted:?}"
        );
    }
}

#[cfg(test)]
mod decision_tests {
    use super::ghost_tests::{fake_ct, ghost_product};
    use super::{reconcile_linked_listings, ReconcileStore};
    use crate::cardtrader::client::CardTraderClient;
    use crate::cardtrader::decisions::{
        DecisionRecord, MismatchKind, PendingPromptCandidate, SyncDecision,
    };
    use crate::cardtrader::sync_core::{ListingRow, NormalizedProduct, ProductsExport};
    use crate::error::ApiResult;
    use crate::firebase::{FirestoreStore, MemoryFirestore};
    use futures_util::future::BoxFuture;
    use serde_json::{json, Value};
    use std::collections::{HashMap, HashSet};
    use std::sync::{Arc, Mutex};

    /// An in-memory [`ReconcileStore`] with decisions on: preset remembered
    /// decisions and off-sale rows, and in-memory sets standing in for the
    /// `cardtrader_sync_decisions` table — `upsert_pending_decision` answers
    /// like the SQL (pending and not yet notified), `mark_decisions_notified`
    /// stamps the notified set.
    type UpsertedLinkLog = Arc<Mutex<Vec<(String, String, bool, i64)>>>;

    struct DecisionMockStore {
        decisions: HashMap<String, DecisionRecord>,
        off_sale: HashMap<String, (String, String, String)>,
        has_sibling: bool,
        import_result: Option<Value>,
        notified: Arc<Mutex<HashSet<String>>>,
        resolved: Arc<Mutex<HashSet<String>>>,
        pending: Arc<Mutex<Vec<PendingPromptCandidate>>>,
        upserted: UpsertedLinkLog,
    }

    impl DecisionMockStore {
        fn new() -> Self {
            Self {
                decisions: HashMap::new(),
                off_sale: HashMap::new(),
                has_sibling: false,
                import_result: Some(
                    json!({ "id": "listing-1", "status": "active", "card_name": "Espurr" }),
                ),
                notified: Arc::new(Mutex::new(HashSet::new())),
                resolved: Arc::new(Mutex::new(HashSet::new())),
                pending: Arc::new(Mutex::new(Vec::new())),
                upserted: Arc::new(Mutex::new(Vec::new())),
            }
        }

        /// A remembered choice for product 900001, as `load_decisions` would
        /// hand it back.
        fn remember(&mut self, decision: SyncDecision, kind: MismatchKind, listing: Option<&str>) {
            self.decisions.insert(
                "900001".to_string(),
                DecisionRecord {
                    ct_product_id: "900001".to_string(),
                    blueprint_id: "110481".to_string(),
                    card_id: "220962".to_string(),
                    game: "pokemon".to_string(),
                    card_name: "Espurr".to_string(),
                    set_name: String::new(),
                    card_image_url: String::new(),
                    condition: "NM".to_string(),
                    language: "EN".to_string(),
                    ct_quantity: 1,
                    ct_price_pkn: 2.5,
                    sealed: false,
                    mismatch_kind: kind,
                    existing_listing_id: listing.map(str::to_string),
                    decision,
                    resolved_at: None,
                    notified_event_id: String::new(),
                    notified_at: None,
                    decided_at: None,
                    last_seen_at: "2026-12-22T00:00:00Z".to_string(),
                },
            );
        }
    }

    impl ReconcileStore for DecisionMockStore {
        fn decisions_enabled(&self) -> bool {
            true
        }
        fn seller_listings<'a>(
            &'a self,
            _seller_uid: &'a str,
        ) -> BoxFuture<'a, ApiResult<Vec<ListingRow>>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn link_missing_flags<'a>(
            &'a self,
            _seller_uid: &'a str,
        ) -> BoxFuture<'a, ApiResult<HashMap<String, bool>>> {
            let mut map = HashMap::new();
            map.insert("900001".to_string(), false);
            Box::pin(async move { Ok(map) })
        }
        fn card_metadata<'a>(&'a self, _card_ids: &'a [String]) -> BoxFuture<'a, Value> {
            Box::pin(async { json!({}) })
        }
        fn apply_quantity<'a>(
            &'a self,
            _listing_id: &'a str,
            _quantity: i64,
            _export_started_at: Option<&'a str>,
        ) -> BoxFuture<'a, ApiResult<Option<Value>>> {
            Box::pin(async { Ok(None) })
        }
        fn link_listing<'a>(
            &'a self,
            _listing_id: &'a str,
            _product: &'a NormalizedProduct,
        ) -> BoxFuture<'a, ApiResult<Option<Value>>> {
            Box::pin(async { Ok(None) })
        }
        #[allow(clippy::too_many_arguments)]
        fn import_listing<'a>(
            &'a self,
            _seller_uid: &'a str,
            _seller_name: &'a str,
            _seller_country: &'a str,
            _product: &'a NormalizedProduct,
            _card_id: &'a str,
            _reactivate_hidden: bool,
            _meta: &'a Value,
        ) -> BoxFuture<'a, ApiResult<Option<Value>>> {
            let result = self.import_result.clone();
            Box::pin(async move { Ok(result) })
        }
        fn delist<'a>(&'a self, _listing_id: &'a str) -> BoxFuture<'a, ApiResult<Option<Value>>> {
            Box::pin(async { Ok(None) })
        }
        #[allow(clippy::too_many_arguments)]
        fn upsert_link<'a>(
            &'a self,
            _seller_uid: &'a str,
            ct_product_id: &'a str,
            _listing_id: &'a str,
            _blueprint_id: &'a str,
            quantity: i64,
            origin: &'a str,
            missing_from_ct: bool,
        ) -> BoxFuture<'a, ApiResult<()>> {
            let log = self.upserted.clone();
            let ct_product_id = ct_product_id.to_string();
            let origin = origin.to_string();
            Box::pin(async move {
                log.lock()
                    .unwrap()
                    .push((ct_product_id, origin, missing_from_ct, quantity));
                Ok(())
            })
        }
        fn has_active_sibling<'a>(
            &'a self,
            _seller_uid: &'a str,
            _ct_product_id: &'a str,
        ) -> BoxFuture<'a, ApiResult<bool>> {
            let has = self.has_sibling;
            Box::pin(async move { Ok(has) })
        }
        #[allow(clippy::too_many_arguments)]
        fn record_sync<'a>(
            &'a self,
            _seller_uid: &'a str,
            _ok: bool,
            _incomplete: bool,
            _error: &'a str,
            _summary: &'a Value,
            _export_count: i64,
            _complete: bool,
        ) -> BoxFuture<'a, ApiResult<()>> {
            Box::pin(async { Ok(()) })
        }
        fn load_decisions<'a>(
            &'a self,
            _seller_uid: &'a str,
        ) -> BoxFuture<'a, ApiResult<HashMap<String, DecisionRecord>>> {
            let decisions = self.decisions.clone();
            Box::pin(async move { Ok(decisions) })
        }
        fn find_existing_off_sale<'a>(
            &'a self,
            _seller_uid: &'a str,
            ct_product_id: &'a str,
        ) -> BoxFuture<'a, ApiResult<Option<(String, String, String)>>> {
            let found = self.off_sale.get(ct_product_id).cloned();
            Box::pin(async move { Ok(found) })
        }
        fn upsert_pending_decision<'a>(
            &'a self,
            _seller_uid: &'a str,
            item: &'a PendingPromptCandidate,
        ) -> BoxFuture<'a, ApiResult<bool>> {
            let pending = self.pending.clone();
            let notified = self.notified.clone();
            let ct_product_id = item.ct_product_id.clone();
            let candidate = item.clone();
            Box::pin(async move {
                pending.lock().unwrap().push(candidate);
                Ok(!notified.lock().unwrap().contains(&ct_product_id))
            })
        }
        fn mark_decisions_notified<'a>(
            &'a self,
            _seller_uid: &'a str,
            ct_product_ids: &'a [String],
            _event_id: &'a str,
        ) -> BoxFuture<'a, ApiResult<()>> {
            let notified = self.notified.clone();
            let ids = ct_product_ids.to_vec();
            Box::pin(async move {
                notified.lock().unwrap().extend(ids);
                Ok(())
            })
        }
        fn mark_decision_resolved<'a>(
            &'a self,
            _seller_uid: &'a str,
            ct_product_id: &'a str,
        ) -> BoxFuture<'a, ApiResult<()>> {
            let resolved = self.resolved.clone();
            let ct_product_id = ct_product_id.to_string();
            Box::pin(async move {
                resolved.lock().unwrap().insert(ct_product_id);
                Ok(())
            })
        }
        fn prune_absent_pending_decisions<'a>(
            &'a self,
            _seller_uid: &'a str,
            _present_ct_ids: &'a [String],
        ) -> BoxFuture<'a, ApiResult<i64>> {
            Box::pin(async { Ok(0) })
        }
    }

    /// One complete-export reconcile of the ghost product against the mock,
    /// with auto-destroy configurable, exactly like the ghost tests.
    async fn run(
        store: &DecisionMockStore,
        firestore: &MemoryFirestore,
        can_auto_destroy: bool,
    ) -> (Value, Arc<Mutex<Vec<String>>>) {
        let (base, log) = fake_ct(200).await;
        let ct = CardTraderClient::with_base(base);
        let export = ProductsExport {
            products: vec![ghost_product()],
            ..Default::default()
        };
        let emit = |_: Value| {};
        let result = reconcile_linked_listings(
            store,
            firestore,
            &ct,
            "token",
            "seller-1",
            "alice",
            "IT",
            &export,
            None,
            true,
            can_auto_destroy,
            &emit,
        )
        .await
        .expect("reconcile");
        (result, log)
    }

    async fn prompt_event_count(firestore: &MemoryFirestore) -> usize {
        firestore
            .query_where_gte("poko_conversations/seller-1/events", "source", "", 50)
            .await
            .expect("events")
            .len()
    }

    /// Spec test (2): an undecided CT-only mismatch is recorded as pending, one
    /// batched Poko message goes out with a genuine Firestore timestamp, the
    /// product is neither imported nor destroyed — and the second reconcile of
    /// the same store never prompts again.
    #[tokio::test]
    async fn an_undecided_ct_only_mismatch_is_pending_prompted_once_and_never_touched() {
        let store = DecisionMockStore::new();
        let firestore = MemoryFirestore::new();
        let (result, log) = run(&store, &firestore, true).await;
        let summary = &result["summary"];
        assert_eq!(summary["awaitingDecision"], json!(1));
        assert_eq!(summary["pokoNotified"], json!(1));
        assert_eq!(summary["imported"], json!(0), "never force-imported");
        assert_eq!(summary["removedFromCt"], json!(0));
        assert_eq!(summary["ghostsDestroyed"], json!(0), "never auto-destroyed");
        assert!(log.lock().unwrap().is_empty(), "no CardTrader write");

        {
            let pending = store.pending.lock().unwrap();
            assert_eq!(pending.len(), 1);
            assert_eq!(pending[0].ct_product_id, "900001");
            assert_eq!(pending[0].mismatch_kind, MismatchKind::CtOnly);
            assert_eq!(pending[0].existing_listing_id, None);
        }
        assert!(store.notified.lock().unwrap().contains("900001"));

        let events = firestore
            .query_where_gte("poko_conversations/seller-1/events", "source", "", 50)
            .await
            .expect("events");
        assert_eq!(events.len(), 1, "exactly ONE batched message");
        assert_eq!(events[0].data["source"], json!("cardtrader_sync_prompt"));
        assert_eq!(events[0].data["role"], json!("assistant"));
        assert_eq!(events[0].data["metadata"]["count"], json!(1));
        assert_eq!(events[0].data["metadata"]["ctOnlyCount"], json!(1));
        assert!(
            events[0].data["createdAt"]
                .get("__firestoreTimestamp")
                .is_some(),
            "a genuine Firestore timestamp"
        );

        // Second reconcile: the row is pending but already notified — no
        // duplicate prompt, still no import or destroy.
        let (result2, log2) = run(&store, &firestore, true).await;
        assert_eq!(result2["summary"]["awaitingDecision"], json!(1));
        assert_eq!(
            result2["summary"]["pokoNotified"],
            json!(0),
            "no duplicate prompt"
        );
        assert_eq!(result2["summary"]["imported"], json!(0));
        assert_eq!(prompt_event_count(&firestore).await, 1);
        assert!(log2.lock().unwrap().is_empty());
    }

    /// Spec test (2), off-sale half: a CT product whose Pokoin listing is off
    /// sale is recorded as `off_sale_on_pokoin` with that listing's id.
    #[tokio::test]
    async fn an_off_sale_mismatch_records_its_listing_and_prompts_once() {
        let mut store = DecisionMockStore::new();
        store.off_sale.insert(
            "900001".to_string(),
            (
                "listing-9".to_string(),
                "inactive".to_string(),
                "Espurr".to_string(),
            ),
        );
        let firestore = MemoryFirestore::new();
        let (result, log) = run(&store, &firestore, true).await;
        assert_eq!(result["summary"]["awaitingDecision"], json!(1));
        assert_eq!(result["summary"]["pokoNotified"], json!(1));
        assert_eq!(result["summary"]["imported"], json!(0));
        assert!(log.lock().unwrap().is_empty());
        let pending = store.pending.lock().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].mismatch_kind, MismatchKind::OffSaleOnPokoin);
        assert_eq!(pending[0].existing_listing_id.as_deref(), Some("listing-9"));
    }

    /// Spec test (3): a remembered `keep_ct_only` is honoured silently — no
    /// import, no link, no CardTrader write, no prompt, no pending row.
    #[tokio::test]
    async fn a_remembered_keep_ct_only_is_skipped_silently() {
        let mut store = DecisionMockStore::new();
        store.remember(SyncDecision::KeepCtOnly, MismatchKind::CtOnly, None);
        let firestore = MemoryFirestore::new();
        let (result, log) = run(&store, &firestore, true).await;
        let summary = &result["summary"];
        assert_eq!(summary["keptCtOnly"], json!(1));
        assert_eq!(summary["awaitingDecision"], json!(0));
        assert_eq!(summary["pokoNotified"], json!(0));
        assert_eq!(summary["imported"], json!(0));
        assert!(log.lock().unwrap().is_empty());
        assert!(store.pending.lock().unwrap().is_empty());
        assert!(store.upserted.lock().unwrap().is_empty());
        assert_eq!(prompt_event_count(&firestore).await, 0);
    }

    /// Spec test (4): a remembered `import_to_pokoin` imports with
    /// reactivation, links the listing, marks the decision resolved, and never
    /// prompts.
    #[tokio::test]
    async fn a_remembered_import_to_pokoin_imports_links_and_resolves() {
        let mut store = DecisionMockStore::new();
        store.remember(SyncDecision::ImportToPokoin, MismatchKind::CtOnly, None);
        let firestore = MemoryFirestore::new();
        let (result, log) = run(&store, &firestore, true).await;
        let summary = &result["summary"];
        assert_eq!(summary["imported"], json!(1));
        assert_eq!(summary["awaitingDecision"], json!(0));
        assert_eq!(summary["pokoNotified"], json!(0));
        assert!(
            log.lock().unwrap().is_empty(),
            "an import needs no CardTrader write"
        );
        let upserted = store.upserted.lock().unwrap();
        assert!(
            upserted
                .iter()
                .any(|(pid, origin, missing, qty)| pid == "900001"
                    && origin == "import"
                    && !*missing
                    && *qty == 1),
            "the imported listing is linked: {upserted:?}"
        );
        assert!(store.resolved.lock().unwrap().contains("900001"));
        assert!(store.pending.lock().unwrap().is_empty());
    }

    /// Spec test (5): a remembered `remove_from_ct` zeroes and destroys the
    /// product on CardTrader, marks the link missing with quantity 0, and
    /// resolves the decision.
    #[tokio::test]
    async fn a_remembered_remove_from_ct_destroys_and_resolves() {
        let mut store = DecisionMockStore::new();
        store.remember(
            SyncDecision::RemoveFromCt,
            MismatchKind::OffSaleOnPokoin,
            Some("listing-9"),
        );
        store.off_sale.insert(
            "900001".to_string(),
            (
                "listing-9".to_string(),
                "inactive".to_string(),
                "Espurr".to_string(),
            ),
        );
        let firestore = MemoryFirestore::new();
        let (result, log) = run(&store, &firestore, true).await;
        let summary = &result["summary"];
        assert_eq!(summary["removedFromCt"], json!(1));
        assert_eq!(summary["ghostsDestroyed"], json!(1));
        assert_eq!(summary["awaitingDecision"], json!(0));
        assert_eq!(summary["pokoNotified"], json!(0));
        let calls = log.lock().unwrap();
        assert!(
            calls.contains(&"PUT /products/900001".to_string()),
            "quantity zeroed first"
        );
        assert!(
            calls.contains(&"DELETE /products/900001".to_string()),
            "the product is destroyed"
        );
        drop(calls);
        let upserted = store.upserted.lock().unwrap();
        assert!(
            upserted
                .iter()
                .any(|(pid, origin, missing, qty)| pid == "900001"
                    && origin == "user_removed"
                    && *missing
                    && *qty == 0),
            "the link row is marked missing: {upserted:?}"
        );
        assert!(store.resolved.lock().unwrap().contains("900001"));
    }

    /// The same remembered `remove_from_ct` while an active sibling still sells
    /// from the product: never touched on CardTrader, never resolved.
    #[tokio::test]
    async fn a_remove_from_ct_with_an_active_sibling_is_left_alone() {
        let mut store = DecisionMockStore::new();
        store.has_sibling = true;
        store.remember(SyncDecision::RemoveFromCt, MismatchKind::CtOnly, None);
        let firestore = MemoryFirestore::new();
        let (result, log) = run(&store, &firestore, true).await;
        assert_eq!(result["summary"]["removedFromCt"], json!(0));
        assert!(
            log.lock().unwrap().is_empty(),
            "an active sibling still sells from it"
        );
        assert!(store.upserted.lock().unwrap().is_empty());
        assert!(store.resolved.lock().unwrap().is_empty());
        assert_eq!(prompt_event_count(&firestore).await, 0);
    }
}
