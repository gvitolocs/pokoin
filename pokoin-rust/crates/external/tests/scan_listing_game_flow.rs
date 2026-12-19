//! A Scan desk batch of another game, submitted against a real Postgres: the
//! listings it writes carry the batch's own game, not the column's Pokémon
//! default, both when a listing is created and when a pending one is rewritten.
//!
//! ```text
//! docker run -d --rm --name pokoin-scan-game-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55484:5432 --tmpfs /var/lib/postgresql/data postgres:17-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55484/postgres \
//!   cargo test -p pokoin-external --test scan_listing_game_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the test is skipped. It drops and
//! recreates the scan and listing tables: a throwaway database only.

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

/// An open batch with the given defaults and one priced, matched row per card
/// id: the shape a seller submits without touching the pricing desk.
async fn batch_with_priced_rows(
    pool: &sqlx::PgPool,
    defaults: Value,
    cards: &[&str],
) -> (String, Vec<String>) {
    let batch: String = sqlx::query("insert into public.scan_batches (seller_uid, defaults, item_seq) values ($1, $2, $3) returning id::text")
        .bind(SELLER)
        .bind(sqlx::types::Json(defaults))
        .bind(cards.len() as i64)
        .fetch_one(pool)
        .await
        .expect("batch")
        .get(0);
    let mut items = Vec::new();
    for (index, card) in cards.iter().enumerate() {
        let id: String = sqlx::query(
            "insert into public.scan_items (batch_id, seller_uid, recognition_state, seq, position, card_id, card_name, price_pkn)
             values ($1::uuid, $2, 'matched', $3::bigint, $4::double precision, $5, $5, 3.5) returning id::text",
        )
        .bind(&batch)
        .bind(SELLER)
        .bind(index as i64 + 1)
        .bind(index as f64 + 1.0)
        .bind(*card)
        .fetch_one(pool)
        .await
        .expect("item")
        .get(0);
        items.push(id);
    }
    (batch, items)
}

/// What the batch's rows ended up listed as: `(card id, game, status)`.
async fn listed_games(pool: &sqlx::PgPool, batch: &str) -> Vec<(String, String, String)> {
    sqlx::query(
        "select i.card_id, l.marketplace_game, l.status
           from public.scan_items i
           join public.marketplace_user_listings l on l.id = i.listing_id
          where i.batch_id = $1::uuid order by i.card_id",
    )
    .bind(batch)
    .fetch_all(pool)
    .await
    .expect("listings")
    .iter()
    .map(|row| (row.get(0), row.get(1), row.get(2)))
    .collect()
}

#[tokio::test]
async fn a_scan_batch_lists_its_own_game_and_never_the_column_default() {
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
        "drop table if exists public.marketplace_user_listings, public.scan_items, public.scan_sessions, public.scan_batches cascade",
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

    // The defaults name another game: both rows are listed in it.
    let (magic, _) =
        batch_with_priced_rows(&pool, json!({"game": "magic"}), &["220961", "220962"]).await;
    scan_store::submit_batch(
        &db, &OWNED, SELLER, &magic, "k0", "Seller", "list", &targets,
    )
    .await
    .expect("submit magic");
    assert_eq!(
        listed_games(&pool, &magic).await,
        vec![
            (
                "220961".to_string(),
                "magic".to_string(),
                "active".to_string()
            ),
            (
                "220962".to_string(),
                "magic".to_string(),
                "active".to_string()
            )
        ],
        "a Magic scan is not stored as Pokémon"
    );

    // An alias is normalised the same way every other listing writer does it.
    let (alias, _) = batch_with_priced_rows(&pool, json!({"game": "MTG"}), &["220963"]).await;
    scan_store::submit_batch(
        &db, &OWNED, SELLER, &alias, "k1", "Seller", "list", &targets,
    )
    .await
    .expect("submit alias");
    assert_eq!(
        listed_games(&pool, &alias).await,
        vec![(
            "220963".to_string(),
            "magic".to_string(),
            "active".to_string()
        )]
    );

    // No game in the defaults is Pokémon, as before.
    let (quiet, _) = batch_with_priced_rows(&pool, json!({}), &["220964"]).await;
    scan_store::submit_batch(
        &db, &OWNED, SELLER, &quiet, "k2", "Seller", "list", &targets,
    )
    .await
    .expect("submit pokemon");
    assert_eq!(
        listed_games(&pool, &quiet).await,
        vec![(
            "220964".to_string(),
            "pokemon".to_string(),
            "active".to_string()
        )]
    );

    // A pending listing of the same scan row is rewritten too: the conflict
    // update carries the game as much as the insert does.
    let (again, items) = batch_with_priced_rows(&pool, json!({"game": "magic"}), &["220965"]).await;
    sqlx::query(
        "insert into public.marketplace_user_listings (card_id, seller_uid, source, source_listing_id, status, marketplace_game, price_pkn)
         values ($1, $2, 'pokoin_scan_batch', 'scan:' || $3, 'inactive', 'pokemon', 3.5)",
    )
    .bind("220965")
    .bind(SELLER)
    .bind(&items[0])
    .execute(&pool)
    .await
    .expect("pending listing");
    scan_store::submit_batch(
        &db, &OWNED, SELLER, &again, "k3", "Seller", "list", &targets,
    )
    .await
    .expect("submit again");
    assert_eq!(
        listed_games(&pool, &again).await,
        vec![(
            "220965".to_string(),
            "magic".to_string(),
            "active".to_string()
        )]
    );

    // Active scan_sessions rows have a uuid `id` column. Both submit_batch and
    // discard_batch must cast `id::text as id` when ending sessions so
    // end_session_row never receives an empty string.
    sqlx::raw_sql(
        "create table if not exists public.scan_pairings (
            id uuid primary key default gen_random_uuid(),
            session_id uuid not null references public.scan_sessions(id) on delete cascade
        );",
    )
    .execute(&pool)
    .await
    .expect("scan_pairings table");

    let (with_session, _) = batch_with_priced_rows(&pool, json!({}), &["220966"]).await;
    let submit_session_id: String = sqlx::query(
        "insert into public.scan_sessions (seller_uid, batch_id, status)
         values ($1, $2::uuid, 'connected') returning id::text",
    )
    .bind(SELLER)
    .bind(&with_session)
    .fetch_one(&pool)
    .await
    .expect("submit session")
    .get(0);
    scan_store::submit_batch(
        &db,
        &OWNED,
        SELLER,
        &with_session,
        "k4",
        "Seller",
        "list",
        &targets,
    )
    .await
    .expect("submit with active scan_session");
    let s_row =
        sqlx::query("select status, end_reason from public.scan_sessions where id = $1::uuid")
            .bind(&submit_session_id)
            .fetch_one(&pool)
            .await
            .expect("session after submit");
    assert_eq!(s_row.get::<String, _>(0), "ended");
    assert_eq!(
        s_row.get::<Option<String>, _>(1).as_deref(),
        Some("completed")
    );

    let (to_discard, _) = batch_with_priced_rows(&pool, json!({}), &["220967"]).await;
    let discard_session_id: String = sqlx::query(
        "insert into public.scan_sessions (seller_uid, batch_id, status)
         values ($1, $2::uuid, 'waiting') returning id::text",
    )
    .bind(SELLER)
    .bind(&to_discard)
    .fetch_one(&pool)
    .await
    .expect("discard session")
    .get(0);
    scan_store::discard_batch(&db, SELLER, &to_discard)
        .await
        .expect("discard with active scan_session");
    let d_row =
        sqlx::query("select status, end_reason from public.scan_sessions where id = $1::uuid")
            .bind(&discard_session_id)
            .fetch_one(&pool)
            .await
            .expect("session after discard");
    assert_eq!(d_row.get::<String, _>(0), "ended");
    assert_eq!(
        d_row.get::<Option<String>, _>(1).as_deref(),
        Some("discarded")
    );

    // Regression: patching photoUrls + sellerComment must NOT mutate the
    // immutable `defaults_snapshot` column (blocked by scan_items_guard_event
    // in production) and must carry both into marketplace_user_listings.
    sqlx::raw_sql(
        "create or replace function public.scan_items_guard_event() returns trigger language plpgsql as $$
         begin
           if new.defaults_snapshot is distinct from old.defaults_snapshot then
             raise exception 'scan event columns are immutable';
           end if;
           return new;
         end; $$;
         drop trigger if exists scan_items_guard_event on public.scan_items;
         create trigger scan_items_guard_event before update on public.scan_items
           for each row execute function public.scan_items_guard_event();",
    )
    .execute(&pool)
    .await
    .expect("guard trigger");

    let (with_media, media_items) = batch_with_priced_rows(&pool, json!({}), &["220968"]).await;
    let photo_a = "https://api.pokoin.com/api/user-photos/listing/seller-1/front.jpg";
    let photo_b = "https://api.pokoin.com/api/user-photos/listing/seller-1/back.jpg";
    scan_store::patch_item(
        &db,
        SELLER,
        &media_items[0],
        &json!({
            "sellerComment": "Clean holo, tiny edge nick",
            "photoUrls": [photo_a, photo_b],
        }),
        false,
    )
    .await
    .expect("patch photoUrls + sellerComment with guard trigger active");
    scan_store::submit_batch(
        &db,
        &OWNED,
        SELLER,
        &with_media,
        "k5",
        "Seller",
        "list",
        &targets,
    )
    .await
    .expect("submit batch with photos and comment");
    let media_row = sqlx::query(
        "select l.seller_comment, l.photo_urls
           from public.scan_items i
           join public.marketplace_user_listings l on l.id = i.listing_id
          where i.id = $1::uuid",
    )
    .bind(&media_items[0])
    .fetch_one(&pool)
    .await
    .expect("media listing");
    assert_eq!(media_row.get::<String, _>(0), "Clean holo, tiny edge nick");
    assert_eq!(
        media_row.get::<Vec<String>, _>(1),
        vec![photo_a.to_string(), photo_b.to_string()]
    );
}
