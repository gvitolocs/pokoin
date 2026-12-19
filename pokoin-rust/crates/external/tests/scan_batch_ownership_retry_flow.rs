//! A Scan desk batch whose ownership write fails part way: the listings that
//! submit committed are gone again, the batch stays open for a retry, and the
//! same submit with a working writer lists each row exactly once.
//!
//! ```text
//! docker run -d --rm --name pokoin-ownership-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55482:5432 --tmpfs /var/lib/postgresql/data postgres:17-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55482/postgres \
//!   cargo test -p pokoin-external --test scan_batch_ownership_retry_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the test is skipped. It drops and
//! recreates the scan and listing tables: a throwaway database only.

use std::sync::atomic::{AtomicUsize, Ordering};

use futures_util::future::BoxFuture;
use pokoin_external::db::DbPools;
use pokoin_external::scan_store::{self, ScanOwnership, ScanOwnershipArgs};
use pokoin_external::{ApiError, ApiResult};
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

/// Writes every row it is handed.
struct Owned;

impl ScanOwnership for Owned {
    fn upsert<'a>(&'a self, _args: ScanOwnershipArgs) -> BoxFuture<'a, ApiResult<Value>> {
        Box::pin(async { Ok(json!({ "ok": true })) })
    }
}

/// Answers 503 on the second row, like a Firestore outage after one write.
#[derive(Default)]
struct FailsOnSecondRow(AtomicUsize);

impl ScanOwnership for FailsOnSecondRow {
    fn upsert<'a>(&'a self, args: ScanOwnershipArgs) -> BoxFuture<'a, ApiResult<Value>> {
        let call = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        let item_id = args.row.get("id").cloned().unwrap_or(Value::Null);
        Box::pin(async move {
            if call == 2 {
                return Err(
                    ApiError::new(503, "Collection ownership write is unavailable.")
                        .with_code("ownership_write_failed"),
                );
            }
            Ok(json!({ "docId": item_id, "quantity": 1 }))
        })
    }
}

async fn batch_with_rows(pool: &sqlx::PgPool) -> String {
    let batch: String = sqlx::query("insert into public.scan_batches (seller_uid, defaults, item_seq) values ($1, $2, 2) returning id::text")
        .bind(SELLER)
        .bind(sqlx::types::Json(json!({})))
        .fetch_one(pool)
        .await
        .expect("batch")
        .get(0);
    for (seq, card, price) in [(1_i64, "220962", 12.5_f64), (2, "222410", 30.0)] {
        sqlx::query(
            "insert into public.scan_items (batch_id, seller_uid, recognition_state, seq, position,
               card_id, card_name, price_pkn, quantity)
             values ($1::uuid, $2, 'matched', $3, $3, $4, $4, $5, 1)",
        )
        .bind(&batch)
        .bind(SELLER)
        .bind(seq)
        .bind(card)
        .bind(price)
        .execute(pool)
        .await
        .expect("item");
    }
    batch
}

async fn listing_rows(pool: &sqlx::PgPool) -> Vec<(String, String, i64)> {
    sqlx::query(
        "select card_id, status, count(*)::bigint
           from public.marketplace_user_listings
          group by card_id, status
          order by card_id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
    .iter()
    .map(|row| (row.get(0), row.get(1), row.get(2)))
    .collect()
}

async fn batch_status(pool: &sqlx::PgPool, batch: &str) -> String {
    sqlx::query("select status from public.scan_batches where id = $1::uuid")
        .bind(batch)
        .fetch_one(pool)
        .await
        .expect("batch row")
        .get(0)
}

#[tokio::test]
async fn a_failed_ownership_write_leaves_no_listing_and_the_batch_open() {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await
        .expect("connect");
    sqlx::raw_sql(
        "drop table if exists public.seller_pricing_group_members, public.seller_pricing_groups,
           public.marketplace_user_listings, public.scan_items, public.scan_sessions, public.scan_batches cascade",
    )
    .execute(&pool)
    .await
    .expect("drop");
    sqlx::raw_sql(SCAN_SCHEMA)
        .execute(&pool)
        .await
        .expect("scan schema");
    sqlx::raw_sql(LISTINGS)
        .execute(&pool)
        .await
        .expect("listings");
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let targets = json!({"pokoin": true, "cardtrader": false});
    let batch = batch_with_rows(&pool).await;

    let refused = scan_store::submit_batch(
        &db,
        &FailsOnSecondRow::default(),
        SELLER,
        &batch,
        "k1",
        "Seller",
        "list",
        &targets,
    )
    .await
    .unwrap_err();
    assert_eq!(
        (refused.status, refused.code.as_deref()),
        (503, Some("ownership_write_failed"))
    );
    assert!(
        listing_rows(&pool).await.is_empty(),
        "the failed submit wrote nothing"
    );
    let row_states: Vec<String> =
        sqlx::query("select status from public.scan_items where batch_id = $1::uuid")
            .bind(&batch)
            .fetch_all(&pool)
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect();
    assert_eq!(row_states, vec!["active".to_string(), "active".to_string()]);
    assert_eq!(batch_status(&pool, &batch).await, "open");

    // The same batch, same rows, with a writer that answers.
    let out = scan_store::submit_batch(
        &db, &Owned, SELLER, &batch, "k2", "Seller", "list", &targets,
    )
    .await
    .expect("retry");
    assert_eq!(out["result"]["listings"], json!(2));
    assert_eq!(out["result"]["ownership"], json!(2));
    assert_eq!(
        listing_rows(&pool).await,
        vec![
            ("220962".to_string(), "active".to_string(), 1),
            ("222410".to_string(), "active".to_string(), 1),
        ],
        "each row is listed once"
    );
    assert_eq!(batch_status(&pool, &batch).await, "submitted");
}
