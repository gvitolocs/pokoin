//! A Scan desk submit that asks for CardTrader, against a real Postgres: when
//! CardTrader refuses a row the Pokoin listing stays, the refused scan item
//! returns to `active` with the refusal on the row, and the batch stays open
//! so the seller can edit and retry.
//!
//! ```text
//! docker run -d --rm --name pokoin-scan-ct-partial-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55485:5432 --tmpfs /var/lib/postgresql/data postgres:17-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55485/postgres \
//!   cargo test -p pokoin-external --test scan_batch_cardtrader_partial_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the test is skipped. It drops and
//! recreates the scan and listing tables: a throwaway database only. No
//! Firebase is configured here, so the CardTrader push fails closed and every
//! requested row is a refusal — the same reopen path a live facet refusal uses.

use futures_util::future::BoxFuture;
use pokoin_external::db::DbPools;
use pokoin_external::scan_store::{self, ScanOwnership, ScanOwnershipArgs};
use pokoin_external::ApiResult;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::Row;

const SCAN_SCHEMA: &str = include_str!("fixtures/scan_schema.sql");
const SELLER: &str = "seller-1";
const LISTINGS: &str = "
create extension if not exists pgcrypto;
create table public.marketplace_user_listings (
  id uuid primary key default gen_random_uuid(),
  card_id text not null, seller_uid text not null, seller_name text not null default '',
  condition text not null default 'NM', language text not null default 'EN',
  price_pkn numeric not null default 0 check (price_pkn >= 0), quantity_available integer not null default 1,
  signed boolean not null default false, reverse boolean not null default false, first_edition boolean not null default false,
  foil_state text not null default 'standard', graded boolean not null default false,
  grading_company text, grade text, certification_id text, seller_comment text not null default '', photo_urls text[] not null default '{}',
  source text not null default 'pokoin_user_listing', source_listing_id text not null default '',
  card_name text not null default '', card_image_url text not null default '', set_name text not null default '',
  collector_number text not null default '', location text not null default '', altered boolean not null default false,
  status text not null default 'active', marketplace_game text not null default 'pokemon',
  updated_at timestamptz not null default now());
create unique index marketplace_user_listings_scan_source_uidx on public.marketplace_user_listings (source_listing_id)
  where source = 'pokoin_scan_batch' and source_listing_id <> '' and source_listing_id not like 'ct:%';";

struct Owned;

impl ScanOwnership for Owned {
    fn upsert<'a>(&'a self, _args: ScanOwnershipArgs) -> BoxFuture<'a, ApiResult<Value>> {
        Box::pin(async { Ok(json!({})) })
    }
}

const OWNED: Owned = Owned;

async fn setup(pool: &sqlx::PgPool) {
    sqlx::raw_sql(
        "drop table if exists public.marketplace_user_listings, public.scan_items, public.scan_sessions, public.scan_batches cascade",
    )
    .execute(pool)
    .await
    .expect("drop");
    sqlx::raw_sql(SCAN_SCHEMA)
        .execute(pool)
        .await
        .expect("scan schema");
    sqlx::raw_sql(LISTINGS)
        .execute(pool)
        .await
        .expect("listings");
}

async fn magic_batch(pool: &sqlx::PgPool) -> (String, String) {
    let batch: String = sqlx::query(
        "insert into public.scan_batches (seller_uid, defaults, item_seq) values ($1, $2, 1) returning id::text",
    )
    .bind(SELLER)
    .bind(sqlx::types::Json(json!({"game": "magic"})))
    .fetch_one(pool)
    .await
    .expect("batch")
    .get(0);
    let item: String = sqlx::query(
        "insert into public.scan_items (batch_id, seller_uid, recognition_state, seq, position, card_id, card_name, price_pkn, foil_state)
         values ($1::uuid, $2, 'matched', 1, 1, '837528', 'Tabaxi Toucaneers', 64, 'reverse') returning id::text",
    )
    .bind(&batch)
    .bind(SELLER)
    .fetch_one(pool)
    .await
    .expect("item")
    .get(0);
    (batch, item)
}

#[tokio::test]
async fn a_cardtrader_refusal_leaves_the_scan_row_open_and_editable() {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .expect("connect");
    setup(&pool).await;
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let (batch, item) = magic_batch(&pool).await;
    let targets = json!({"pokoin": true, "cardtrader": true});
    let answer = scan_store::submit_batch(
        &db, &OWNED, SELLER, &batch, "k-ct", "Seller", "list", &targets,
    )
    .await
    .expect("submit");
    assert_eq!(answer["cardtrader"]["ok"], false, "{answer}");
    assert_eq!(answer["batch"]["status"], "open", "{answer}");

    let batch_status: String =
        sqlx::query_scalar("select status from public.scan_batches where id = $1::uuid")
            .bind(&batch)
            .fetch_one(&pool)
            .await
            .expect("batch status");
    assert_eq!(batch_status, "open");

    let (item_status, error): (String, Option<String>) = sqlx::query_as(
        "select status, recognition->>'cardtraderError' from public.scan_items where id = $1::uuid",
    )
    .bind(&item)
    .fetch_one(&pool)
    .await
    .expect("item");
    assert_eq!(item_status, "active");
    assert!(
        error.as_deref().is_some_and(|text| !text.is_empty()),
        "refusal reason stays on the open row: {error:?}"
    );

    let listing_status: String = sqlx::query_scalar(
        "select status from public.marketplace_user_listings where source_listing_id = $1",
    )
    .bind(format!("scan:{item}"))
    .fetch_one(&pool)
    .await
    .expect("listing");
    assert_eq!(listing_status, "active", "Pokoin listing stays live");

    sqlx::query(
        "update public.scan_items set foil_state = 'standard', price_pkn = 64 where id = $1::uuid",
    )
    .bind(&item)
    .execute(&pool)
    .await
    .expect("seller edits the refused row");
    let retry = scan_store::submit_batch(
        &db,
        &OWNED,
        SELLER,
        &batch,
        "k-ct-retry",
        "Seller",
        "list",
        &targets,
    )
    .await
    .expect("retry after edit");
    assert_eq!(retry["batch"]["status"], "open", "{retry}");
    let listing_count: i64 = sqlx::query_scalar(
        "select count(*) from public.marketplace_user_listings where source_listing_id = $1",
    )
    .bind(format!("scan:{item}"))
    .fetch_one(&pool)
    .await
    .expect("listing count");
    assert_eq!(
        listing_count, 1,
        "retry updates the live listing instead of inserting another"
    );
}
