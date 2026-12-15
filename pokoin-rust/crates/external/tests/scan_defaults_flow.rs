//! A Scan desk batch whose defaults change while cards are already in it: the
//! change reaches the cards added after it and leaves the ones already there
//! alone, and a bulk write moves only the rows and the keys it names.
//!
//! ```text
//! docker run -d --rm --name pokoin-defaults-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55482:5432 --tmpfs /var/lib/postgresql/data postgres:17-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55482/postgres \
//!   cargo test -p pokoin-external --test scan_defaults_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` the tests are skipped. They drop and
//! recreate the scan tables: a throwaway database only, and one lock keeps the
//! tests from rebuilding it under each other.

use pokoin_external::db::DbPools;
use pokoin_external::scan_store;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::Row;
use tokio::sync::Mutex;

const SCAN_SCHEMA: &str = include_str!("fixtures/scan_schema.sql");
const SELLER: &str = "seller-1";
static SCHEMA_LOCK: Mutex<()> = Mutex::const_new(());

async fn fresh_pool(url: &str) -> sqlx::PgPool {
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(url)
        .await
        .expect("connect");
    sqlx::raw_sql(
        "drop table if exists public.scan_items, public.scan_sessions, public.scan_batches cascade",
    )
    .execute(&pool)
    .await
    .expect("drop");
    sqlx::raw_sql(SCAN_SCHEMA)
        .execute(&pool)
        .await
        .expect("scan schema");
    pool
}

/// A batch of `count` active rows, every one carrying `condition` / `language`.
async fn batch_with_rows(
    pool: &sqlx::PgPool,
    defaults: Value,
    count: i64,
    condition: &str,
    language: &str,
) -> String {
    let batch: String = sqlx::query(
        "insert into public.scan_batches (seller_uid, defaults, item_seq) values ($1, $2, $3) returning id::text",
    )
    .bind(SELLER)
    .bind(sqlx::types::Json(defaults))
    .bind(count)
    .fetch_one(pool)
    .await
    .expect("batch")
    .get(0);
    for seq in 1..=count {
        sqlx::query(
            "insert into public.scan_items (batch_id, seller_uid, recognition_state, seq, position, card_id, card_name, condition, language)
             values ($1::uuid, $2, 'matched', $3, $3, $4, $4, $5, $6)",
        )
        .bind(&batch)
        .bind(SELLER)
        .bind(seq)
        .bind(format!("card-{seq}"))
        .bind(condition)
        .bind(language)
        .execute(pool)
        .await
        .expect("item");
    }
    batch
}

async fn row_ids(pool: &sqlx::PgPool, batch: &str) -> Vec<String> {
    sqlx::query_scalar(
        "select id::text from public.scan_items where batch_id = $1::uuid order by position",
    )
    .bind(batch)
    .fetch_all(pool)
    .await
    .expect("ids")
}

async fn row_states(pool: &sqlx::PgPool, batch: &str) -> Vec<(String, String)> {
    sqlx::query_as("select condition, language from public.scan_items where batch_id = $1::uuid order by position")
        .bind(batch)
        .fetch_all(pool)
        .await
        .expect("rows")
}

async fn row_seqs(pool: &sqlx::PgPool, batch: &str) -> Vec<(String, i64)> {
    sqlx::query_as(
        "select id::text, seq from public.scan_items where batch_id = $1::uuid order by position",
    )
    .bind(batch)
    .fetch_all(pool)
    .await
    .expect("seqs")
}

#[tokio::test]
async fn changing_defaults_leaves_existing_rows_alone() {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let _lock = SCHEMA_LOCK.lock().await;
    let pool = fresh_pool(&url).await;
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let batch = batch_with_rows(
        &pool,
        json!({ "language": "IT", "condition": "MP" }),
        3,
        "MP",
        "IT",
    )
    .await;

    let out = scan_store::set_defaults(
        &db,
        SELLER,
        &batch,
        &json!({ "language": "EN", "condition": "EX" }),
    )
    .await
    .expect("defaults");
    assert_eq!(out["items"], json!([]), "a defaults change answers no rows");
    assert_eq!(
        row_states(&pool, &batch).await,
        vec![("MP".to_string(), "IT".to_string()); 3],
        "the cards already in the batch keep what they were scanned with",
    );

    let added = scan_store::add_manual(&db, SELLER, &batch, &json!({ "cardId": "220962" }))
        .await
        .expect("add");
    let item = &added["items"][0];
    assert_eq!(
        item["language"],
        json!("EN"),
        "the next card takes the new default"
    );
    assert_eq!(
        item["condition"],
        json!("EX"),
        "the next card takes the new default"
    );
}

#[tokio::test]
async fn bulk_patch_changes_only_named_rows_and_keys() {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let _lock = SCHEMA_LOCK.lock().await;
    let pool = fresh_pool(&url).await;
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let batch = batch_with_rows(&pool, json!({}), 10, "NM", "EN").await;
    let ids = row_ids(&pool, &batch).await;
    let before = row_seqs(&pool, &batch).await;
    let named: Vec<String> = ids.iter().take(4).cloned().collect();
    let edits: Vec<Value> = named
        .iter()
        .map(|id| json!({ "itemId": id, "patch": { "condition": "EX", "language": "IT" } }))
        .collect();

    let out = scan_store::bulk_patch_items(&db, SELLER, &batch, &json!(edits))
        .await
        .expect("bulk");
    assert_eq!(
        out["items"].as_array().map(Vec::len),
        Some(4),
        "only the named rows are answered"
    );

    let after = row_seqs(&pool, &batch).await;
    let moved: Vec<i64> = after
        .iter()
        .filter(|(id, _)| named.contains(id))
        .map(|(_, seq)| *seq)
        .collect();
    assert_eq!(moved.len(), 4);
    assert!(
        moved.iter().all(|seq| *seq == moved[0]),
        "one seq for the whole write"
    );
    assert!(
        moved[0] > before.iter().map(|(_, seq)| *seq).max().unwrap(),
        "the write is newer than every row before it"
    );
    for (id, seq) in &after {
        if named.contains(id) {
            continue;
        }
        let previous = before
            .iter()
            .find(|(other, _)| other == id)
            .map(|(_, seq)| *seq);
        assert_eq!(
            *seq,
            previous.unwrap(),
            "a row the bulk did not name keeps its seq"
        );
    }

    let states = row_states(&pool, &batch).await;
    assert_eq!(
        states[..4],
        vec![("EX".to_string(), "IT".to_string()); 4],
        "the named rows took both keys"
    );
    assert_eq!(
        states[4..],
        vec![("NM".to_string(), "EN".to_string()); 6],
        "the other rows are untouched"
    );
    let untouched: i64 = sqlx::query_scalar(
        "select count(*) from public.scan_items where batch_id = $1::uuid and foil_state = 'standard' and location = ''",
    )
    .bind(&batch)
    .fetch_one(&pool)
    .await
    .expect("count");
    assert_eq!(untouched, 10, "a key the patch does not name is left alone");
}

#[tokio::test]
async fn bulk_patch_refuses_all_when_one_row_is_invalid() {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let _lock = SCHEMA_LOCK.lock().await;
    let pool = fresh_pool(&url).await;
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let batch = batch_with_rows(&pool, json!({}), 4, "NM", "EN").await;
    let ids = row_ids(&pool, &batch).await;
    let before = row_seqs(&pool, &batch).await;

    let edits = json!([
        { "itemId": ids[0], "patch": { "condition": "EX" } },
        { "itemId": ids[1], "patch": { "condition": "XX" } },
        { "itemId": ids[2], "patch": { "condition": "EX" } },
    ]);
    let refused = scan_store::bulk_patch_items(&db, SELLER, &batch, &edits)
        .await
        .unwrap_err();
    assert_eq!(
        (refused.status, refused.code.as_deref()),
        (409, Some("bulk_invalid"))
    );
    let problems = refused
        .problems
        .as_ref()
        .and_then(Value::as_array)
        .expect("problems");
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0]["itemId"], json!(ids[1]));
    assert_eq!(
        row_states(&pool, &batch).await,
        vec![("NM".to_string(), "EN".to_string()); 4],
        "nothing is written"
    );
    assert_eq!(row_seqs(&pool, &batch).await, before, "no seq is taken");

    // A bulk edit never changes which card a row is.
    let card = json!([
        { "itemId": ids[0], "patch": { "condition": "EX" } },
        { "itemId": ids[1], "patch": { "cardId": "220962" } },
    ]);
    let refused = scan_store::bulk_patch_items(&db, SELLER, &batch, &card)
        .await
        .unwrap_err();
    assert_eq!(refused.code.as_deref(), Some("bulk_invalid"));
    assert_eq!(
        row_states(&pool, &batch).await,
        vec![("NM".to_string(), "EN".to_string()); 4]
    );

    // An id that is not a uuid names the row it belongs to, instead of failing
    // the whole request on the ::uuid cast.
    let malformed = json!([
        { "itemId": ids[0], "patch": { "condition": "EX" } },
        { "itemId": "not-a-uuid", "patch": { "condition": "EX" } },
    ]);
    let refused = scan_store::bulk_patch_items(&db, SELLER, &batch, &malformed)
        .await
        .unwrap_err();
    assert_eq!(
        (refused.status, refused.code.as_deref()),
        (409, Some("bulk_invalid"))
    );
    let problems = refused
        .problems
        .as_ref()
        .and_then(Value::as_array)
        .expect("problems");
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0]["itemId"], json!("not-a-uuid"));
    assert_eq!(problems[0]["reason"], json!("not_in_batch"));
    assert_eq!(
        row_states(&pool, &batch).await,
        vec![("NM".to_string(), "EN".to_string()); 4]
    );

    // The same refusal answers a list with nothing in it and a row named twice.
    let empty = scan_store::bulk_patch_items(&db, SELLER, &batch, &json!([]))
        .await
        .unwrap_err();
    assert_eq!(
        (empty.status, empty.code.as_deref()),
        (400, Some("bulk_invalid"))
    );
    let twice = json!([
        { "itemId": ids[0], "patch": { "condition": "EX" } },
        { "itemId": ids[0], "patch": { "condition": "EX" } },
    ]);
    let refused = scan_store::bulk_patch_items(&db, SELLER, &batch, &twice)
        .await
        .unwrap_err();
    assert_eq!(
        (refused.status, refused.code.as_deref()),
        (400, Some("bulk_invalid"))
    );
    assert_eq!(
        row_states(&pool, &batch).await,
        vec![("NM".to_string(), "EN".to_string()); 4]
    );
}

#[tokio::test]
async fn bulk_patch_refuses_rows_of_another_batch_or_closed_batch() {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let _lock = SCHEMA_LOCK.lock().await;
    let pool = fresh_pool(&url).await;
    let db = DbPools::lazy(pool.clone(), pool.clone());
    let batch = batch_with_rows(&pool, json!({}), 2, "NM", "EN").await;
    let other = batch_with_rows(&pool, json!({}), 1, "NM", "EN").await;
    let ids = row_ids(&pool, &batch).await;
    let foreign = row_ids(&pool, &other).await.remove(0);

    let edits = json!([
        { "itemId": ids[0], "patch": { "condition": "EX" } },
        { "itemId": foreign, "patch": { "condition": "EX" } },
    ]);
    let refused = scan_store::bulk_patch_items(&db, SELLER, &batch, &edits)
        .await
        .unwrap_err();
    assert_eq!(
        (refused.status, refused.code.as_deref()),
        (409, Some("bulk_invalid"))
    );
    let problems = refused
        .problems
        .as_ref()
        .and_then(Value::as_array)
        .expect("problems");
    assert_eq!(problems.len(), 1);
    assert_eq!(problems[0]["itemId"], json!(foreign));
    assert_eq!(
        row_states(&pool, &batch).await,
        vec![("NM".to_string(), "EN".to_string()); 2]
    );
    assert_eq!(
        row_states(&pool, &other).await,
        vec![("NM".to_string(), "EN".to_string())]
    );

    sqlx::query("update public.scan_batches set status = 'submitted' where id = $1::uuid")
        .bind(&batch)
        .execute(&pool)
        .await
        .expect("close");
    let closed = json!([{ "itemId": ids[0], "patch": { "condition": "EX" } }]);
    let refused = scan_store::bulk_patch_items(&db, SELLER, &batch, &closed)
        .await
        .unwrap_err();
    assert_eq!(
        (refused.status, refused.code.as_deref()),
        (409, Some("batch_closed"))
    );
    assert_eq!(
        row_states(&pool, &batch).await,
        vec![("NM".to_string(), "EN".to_string()); 2]
    );
}
