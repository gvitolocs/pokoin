//! The comparison a connected tool makes (spec 4.1, 4.4, 4.5 — step P5): the digest of a seller's
//! shelf, the contents of one bucket, and the listing read that repairs it.
//!
//! Nothing here trusts the shipped statement for its own numbers: the digest each case expects is
//! computed in this file from the rows the case planted, by an MD5 written out below and checked
//! against the three published digests. So the SQL of 4.1 and the definition of 4.1 meet as two
//! implementations, which is the only way `docs/sync/reconcile-vectors.json` can mean anything to
//! both sides.
//!
//! Needs a throwaway Postgres, because the digest is the database's arithmetic.
//!
//! ```text
//! docker run -d --rm --name pokoin-reconcile-test-pg -e POSTGRES_PASSWORD=test \
//!   -p 127.0.0.1:55531:5432 --tmpfs /var/lib/postgresql postgres:19-alpine
//! POKOIN_TEST_DATABASE_URL=postgres://postgres:test@127.0.0.1:55531/postgres \
//!   cargo test -p pokoin-commerce --test seller_reconcile_flow
//! ```
//!
//! Without `POKOIN_TEST_DATABASE_URL` every case is skipped. Each case runs in a database of its
//! own (`flow_reconcile_<case>`), dropped first when an earlier run left one, so the cases can run
//! side by side and none sees another's rows. The schema is `tests/sql/flow_listings.sql` and
//! migrations 096, 115, 166, 171, 178, 179 and 182 — the files themselves, in the order the
//! operator runs them.

use std::collections::BTreeMap;
use std::sync::Arc;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

use pokoin_commerce::auth::{AuthError, Claims, TokenVerifier};
use pokoin_commerce::config::CommerceConfig;
use pokoin_commerce::state::DomainState;

#[path = "support/seller_schema.rs"]
mod seller_schema;

const VECTORS: &str = include_str!("../../../../docs/sync/reconcile-vectors.json");
const SELLER: &str = "seller-1";
/// A second shelf, to prove none of its rows can reach the first seller's answer.
const OTHER: &str = "seller-2";
/// 4.1's cut: a bucket read names at most this many members and says when there are more.
const MEMBER_LIMIT: i64 = 5_000;

struct UidToken;

#[async_trait]
impl TokenVerifier for UidToken {
    /// The sign-in token is the uid; a `pkn_` grant is never a sign-in.
    async fn verify(&self, token: &str) -> Result<Claims, AuthError> {
        if token.is_empty() || token.starts_with("pkn_") {
            return Err(AuthError::Invalid("not a sign-in token".into()));
        }
        Ok(Claims {
            uid: token.into(),
            ..Default::default()
        })
    }
}

/// MD5's per-round shifts and its sine constants (RFC 1321). The crate pulls `md-5` in only as a
/// transitive dependency of sqlx, and a test has no business adding a dependency of its own to the
/// crate for one hash, so the round function is written out here.
const MD5_SHIFT: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
    14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15,
    21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

const MD5_SINE: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

fn md5(message: &[u8]) -> String {
    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    let bits = (message.len() as u64) * 8;
    let mut bytes = message.to_vec();
    bytes.push(0x80);
    while bytes.len() % 64 != 56 {
        bytes.push(0);
    }
    bytes.extend_from_slice(&bits.to_le_bytes());
    for block in bytes.chunks(64) {
        let mut word = [0u32; 16];
        for (target, source) in word.iter_mut().zip(block.chunks(4)) {
            *target = u32::from_le_bytes([source[0], source[1], source[2], source[3]]);
        }
        let mut a = state[0];
        let mut b = state[1];
        let mut c = state[2];
        let mut d = state[3];
        for round in 0..64usize {
            let (mut f, index) = match round / 16 {
                0 => ((b & c) | (!b & d), round),
                1 => ((d & b) | (!d & c), (5 * round + 1) % 16),
                2 => (b ^ c ^ d, (3 * round + 5) % 16),
                _ => (c ^ (b | !d), (7 * round) % 16),
            };
            f = f
                .wrapping_add(a)
                .wrapping_add(MD5_SINE[round])
                .wrapping_add(word[index])
                .rotate_left(MD5_SHIFT[round])
                .wrapping_add(b);
            a = d;
            d = c;
            c = b;
            b = f;
        }
        for (target, source) in state.iter_mut().zip([a, b, c, d]) {
            *target = target.wrapping_add(source);
        }
    }
    state
        .iter()
        .flat_map(|word| word.to_le_bytes())
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// 4.1's bucket: the leading `bits` bits of the first 16 bits of the id text, read as a number —
/// which is the top `bits` bits of the first four hex characters, so a shift and no bit string.
fn bucket_of(id: &str, bits: u32) -> i64 {
    i64::from(u32::from_str_radix(&id[..4], 16).expect("a hex head") >> (16 - bits))
}

/// 4.1's term: the first 16 hex characters of `md5(id:revision)` as a **signed** 64-bit number,
/// which is what `bit(64)::bigint` is — the two's complement of the same bits.
fn term_of(id: &str, revision: &str) -> i64 {
    let digest = md5(format!("{id}:{revision}").as_bytes());
    i64::from_be_bytes(
        u64::from_str_radix(&digest[..16], 16)
            .expect("a hex digest")
            .to_be_bytes(),
    )
}

fn terms(vector: &Value) -> Vec<(String, String)> {
    let ids = vector["ids"].as_array().expect("a vector names ids");
    let revisions = vector["revisions"]
        .as_array()
        .expect("and their change numbers");
    ids.iter()
        .zip(revisions)
        .map(|(id, revision)| {
            (
                id.as_str().expect("an id of text").to_string(),
                revision.as_str().expect("a number of text").to_string(),
            )
        })
        .collect()
}

fn deleted(vector: &Value) -> Vec<String> {
    vector["deleted"]
        .as_array()
        .map(|rows| {
            rows.iter()
                .map(|row| row.as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The bucket set 4.5's `expect` describes: bucket to its `n` and to the xor of its terms.
fn wanted(vector: &Value) -> BTreeMap<i64, (i64, i64)> {
    let mut out: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
    let bits = vector["bucketBits"].as_u64().expect("a width") as u32;
    let gone = deleted(vector);
    for (id, _) in terms(vector) {
        if gone.contains(&id) {
            continue;
        }
        let entry = vector["expect"].get(&id).expect("and expects it");
        let term: i64 = entry["term"]
            .as_str()
            .expect("a term of text")
            .parse()
            .expect("whole");
        let at = entry["bucket"].as_i64().expect("a bucket");
        assert_eq!(at, bucket_of(&id, bits), "{id} at {bits} bits");
        let slot = out.entry(at).or_insert((0, 0));
        slot.0 += 1;
        slot.1 ^= term;
    }
    out
}

/// The vectors file is the contract both sides test against, so it is tested here against the
/// definition rather than against this file's own arithmetic: the buckets, the terms, the xor and
/// the count of every case must be what 4.1 says of those ids.
#[test]
fn the_vectors_file_follows_the_definition() {
    for (input, digest) in [
        ("", "d41d8cd98f00b204e9800998ecf8427e"),
        ("abc", "900150983cd24fb0d6963f7d28e17f72"),
        (
            "The quick brown fox jumps over the lazy dog",
            "9e107d9d372bb6826bd81d3542a419d6",
        ),
    ] {
        assert_eq!(md5(input.as_bytes()), digest, "md5 of {input:?}");
    }

    let file: Value = serde_json::from_str(VECTORS).expect("the vectors file is json");
    let vectors = file["vectors"].as_array().expect("a list of vectors");
    assert_eq!(vectors.len(), 5, "four required cases and one other width");
    let mut narrow = false;
    let mut past_float = false;
    for vector in vectors {
        let bits = vector["bucketBits"].as_u64().expect("a width");
        narrow |= bits == 5;
        let mut fp: i64 = 0;
        let mut n: i64 = 0;
        for (id, revision) in terms(vector) {
            past_float |= revision.parse::<i64>().unwrap_or_default() > (1i64 << 53);
            let term = term_of(&id, &revision);
            let entry = vector["expect"].get(&id);
            if deleted(vector).contains(&id) {
                assert!(
                    entry.is_none(),
                    "{id} is deleted, so 4.5 expects nothing of it"
                );
                continue;
            }
            let entry = entry.expect("4.5 expects every surviving id");
            assert_eq!(
                entry["bucket"].as_i64(),
                Some(bucket_of(&id, bits as u32)),
                "{id}"
            );
            assert_eq!(
                entry["term"].as_str(),
                Some(term.to_string().as_str()),
                "{id}"
            );
            fp ^= term;
            n += 1;
        }
        assert_eq!(
            vector["fp"].as_str(),
            Some(fp.to_string().as_str()),
            "fp of {bits}"
        );
        assert_eq!(vector["n"].as_i64(), Some(n), "n of {bits}");
        assert_eq!(n, vector["expect"].as_object().expect("a map").len() as i64);
    }
    assert!(
        narrow,
        "4.1's general form is tested at one width besides 8"
    );
    assert!(
        past_float,
        "a number above 2^53 must be in the file, since that is why they are text"
    );
}

// --- the harness -------------------------------------------------------------

struct Env {
    pool: PgPool,
    app: Router,
    /// Card Rails' own token for `SELLER`: the shelf every case compares is the one this grant sees.
    grant: String,
}

impl Env {
    /// 4.1's first form.
    async fn digest(&self, bits: Value) -> (StatusCode, Value) {
        let body = json!({ "action": "reconcile", "bucketBits": bits });
        self.ask(body).await
    }

    /// 4.1's second form.
    async fn members(&self, bits: i64, bucket: Value) -> (StatusCode, Value) {
        self.ask(json!({ "action": "reconcile", "bucketBits": bits, "bucket": bucket }))
            .await
    }

    async fn ask(&self, body: Value) -> (StatusCode, Value) {
        let request = Request::builder()
            .method("POST")
            .uri("/api/cardrails/connector")
            .header("authorization", format!("Bearer {}", self.grant))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = self.app.clone().oneshot(request).await.expect("router");
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// The answer of a call that is expected to succeed.
    async fn ok(&self, body: Value) -> Value {
        let (status, answer) = self.ask(body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
        answer
    }
}

async fn apply(pool: &PgPool, sql: &str) {
    sqlx::raw_sql(sql)
        .execute(pool)
        .await
        .unwrap_or_else(|error| panic!("the sql file runs: {error}"));
}

/// A throwaway database of this case's name with the seller-api schema in it, its grants for
/// `SELLER`, and a router over it.
async fn database(case: &str) -> Option<Env> {
    let url = std::env::var("POKOIN_TEST_DATABASE_URL").ok()?;
    // No workers: the events and the queue are read back by the cases that care about them, and
    // nothing here may post to the network.
    std::env::set_var("POKOIN_LISTING_SYNC_WORKER", "0");
    std::env::set_var("POKOIN_SELLER_WEBHOOK_WORKER", "0");
    std::env::set_var("POKOIN_SELLER_BOOK_WORKER", "0");
    std::env::set_var("POKOIN_READ_CACHE", "0");
    std::env::set_var("CARDTRADER_TOKEN_ENCRYPTION_KEY", "11".repeat(32));

    let name = format!("flow_reconcile_{case}");
    let server = url
        .rsplit_once('/')
        .expect("the database url names a database")
        .0;
    let admin = PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await
        .expect("test server");
    for sql in [
        format!("drop database if exists {name} with (force)"),
        format!("create database {name}"),
    ] {
        sqlx::raw_sql(&sql)
            .execute(&admin)
            .await
            .unwrap_or_else(|error| panic!("{sql}: {error}"));
    }
    drop(admin);

    let pool = PgPoolOptions::new()
        .max_connections(6)
        .connect(&format!("{server}/{name}"))
        .await
        .unwrap_or_else(|error| panic!("connecting to {name}: {error}"));
    for sql in [
        include_str!("sql/flow_listings.sql"),
        include_str!("../../../../scripts/sql/096_marketplace_outbox.sql"),
        include_str!("../../../../scripts/sql/115_seller_api_grants.sql"),
        include_str!("../../../../scripts/sql/166_seller_api_key_binding.sql"),
    ] {
        apply(&pool, sql).await;
    }
    // 171, 178, 179 and 182, in the order the operator runs them: the change number the digest
    // hashes, and the position `horizon` names.
    for sql in seller_schema::LATER {
        apply(&pool, sql).await;
    }

    let state = DomainState::with_pools(
        CommerceConfig::default(),
        pool.clone(),
        pool.clone(),
        None,
        Arc::new(UidToken),
        None,
    );
    let app = pokoin_commerce::router(state.clone());
    let (status, created) = seller_post(
        &app,
        SELLER,
        json!({"action": "create", "client": "Card Rails"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{created}");
    let grant = created["token"]
        .as_str()
        .expect("a token of text")
        .to_string();
    Some(Env { pool, app, grant })
}

/// A seller creating their own token, which is the only way a grant with the scope the connector
/// takes exists.
async fn seller_post(app: &Router, bearer: &str, body: Value) -> (StatusCode, Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/api/seller-api-grants")
        .header("authorization", format!("Bearer {bearer}"))
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = app.clone().oneshot(request).await.expect("router");
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A listing of `seller` with this id, this change number and this status. 171's trigger takes the
/// number on an insert whatever the statement names, so the number arrives by moving the sequence
/// to it: the insert names `revision` so only the trigger draws (an unnamed column also takes the
/// default, which would draw twice), and `setval(…, false)` makes that one draw the value the case
/// asks for. No fixture sets the column itself.
async fn plant(pool: &PgPool, seller: &str, id: Uuid, revision: i64, status: &str) {
    sqlx::query("select setval('public.marketplace_listing_revision_seq', $1, false)")
        .bind(revision)
        .execute(pool)
        .await
        .unwrap_or_else(|error| panic!("moving the sequence to {revision}: {error}"));
    let quantity = if status == "sold_out" { 0 } else { 2 };
    sqlx::query(
        "insert into public.marketplace_user_listings (id, card_id, seller_uid, seller_name, \
            price_pkn, quantity_available, card_name, set_name, collector_number, status, revision) \
         values ($1, '220962', $2, 'alice', 400, $3, 'Espurr', 'Twilight Mask', '017/100', $4, 1)",
    )
    .bind(id)
    .bind(seller)
    .bind(quantity)
    .bind(status)
    .execute(pool)
    .await
    .unwrap_or_else(|error| panic!("planting {id} as {seller}: {error}"));
    assert_eq!(
        revision_of(pool, id).await,
        revision,
        "the row is born at the number the case planted it at"
    );
}

/// A row's change number as the table holds it.
async fn revision_of(pool: &PgPool, id: Uuid) -> i64 {
    sqlx::query_scalar("select revision from public.marketplace_user_listings where id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap_or_else(|error| panic!("the number of {id}: {error}"))
}

/// The shelf of `seller` as this file computes it, from the rows: 4.1's bucket, term and xor, with
/// no help from the statement under test. A total and one entry per bucket that holds a listing.
async fn digest_of(pool: &PgPool, seller: &str, bits: u32) -> (i64, BTreeMap<i64, (i64, i64)>) {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "select l.id::text, l.revision from public.marketplace_user_listings l \
          where l.seller_uid = $1",
    )
    .bind(seller)
    .fetch_all(pool)
    .await
    .expect("the rows of the shelf");
    let mut buckets: BTreeMap<i64, (i64, i64)> = BTreeMap::new();
    for (id, revision) in &rows {
        let slot = buckets.entry(bucket_of(id, bits)).or_insert((0, 0));
        slot.0 += 1;
        slot.1 ^= term_of(id, &revision.to_string());
    }
    (rows.len() as i64, buckets)
}

/// The answer's buckets against the set the case expects: same count of them, same `n` and `fp` in
/// each, and nothing beside — an empty bucket is absent, so a bucket no row landed in must not be
/// named at all (4.5).
fn assert_digest(answer: &Value, want: &(i64, BTreeMap<i64, (i64, i64)>), bits: i64) {
    assert_eq!(answer["bucketBits"].as_i64(), Some(bits), "the width back");
    assert_eq!(answer["total"].as_i64(), Some(want.0), "of the shelf");
    let buckets = answer["buckets"].as_array().expect("a list of buckets");
    assert_eq!(
        buckets.len(),
        want.1.len(),
        "one entry per bucket that holds a listing"
    );
    for bucket in buckets {
        let at = bucket["b"].as_i64().expect("a bucket number");
        let (n, fp) = *want
            .1
            .get(&at)
            .unwrap_or_else(|| panic!("bucket {at} is in the answer and not in the rows"));
        assert_eq!(bucket["n"].as_i64(), Some(n), "n of bucket {at}");
        assert_eq!(
            bucket["fp"].as_str(),
            Some(fp.to_string().as_str()),
            "fp of bucket {at} is text"
        );
    }
}

/// Wait until the server's horizon has passed a transaction id, so a position read after it names
/// rows that are really there. `pg_snapshot_xmin` is a value of the whole server, so a case beside
/// this one with a transaction open holds it down for as long as it runs.
async fn past(pool: &PgPool, xid: &str) {
    for _ in 0..1_000 {
        let gone: bool =
            sqlx::query_scalar("select $1::xid8 < pg_snapshot_xmin(pg_current_snapshot())")
                .bind(xid)
                .fetch_one(pool)
                .await
                .unwrap_or_else(|error| panic!("the horizon against {xid}: {error}"));
        if gone {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the horizon stayed at or under {xid} for 20 s, so these rows are held back");
}

/// The position of the newest event of `SELLER`, as `horizon` states it.
async fn newest_position(pool: &PgPool) -> Option<(String, i64)> {
    sqlx::query_as::<_, (String, i64)>(
        "select e.transaction::text, e.id from public.seller_api_events e \
          where e.seller_uid = $1 order by e.transaction desc, e.id desc limit 1",
    )
    .bind(SELLER)
    .fetch_optional(pool)
    .await
    .expect("the newest event")
}

// --- the cases ---------------------------------------------------------------

/// A uuid whose text begins with these four hex characters, so the case chooses the bucket of a
/// listing: 4.1 cuts on the leading bits of the id text and on nothing else of it. `tail` separates
/// two ids that are to sit in one bucket.
fn ident(head: u16, tail: u8) -> Uuid {
    let mut bytes = [0u8; 16];
    bytes[..2].copy_from_slice(&head.to_be_bytes());
    bytes[6] = 0x40;
    bytes[8] = 0x80;
    bytes[15] = tail;
    Uuid::from_bytes(bytes)
}

/// The ids of a bucket's members, in the order the answer names them.
fn member_ids(answer: &Value) -> Vec<String> {
    answer["members"]
        .as_array()
        .expect("a list of members")
        .iter()
        .map(|member| {
            member["listingId"]
                .as_str()
                .expect("an id of text")
                .to_string()
        })
        .collect()
}

/// An answer's buckets as one comparable map: bucket to its count and its fingerprint, the latter as
/// the text it was sent as, so a difference in sign or in digits cannot hide inside a number.
fn read_buckets(answer: &Value) -> BTreeMap<i64, (i64, String)> {
    answer["buckets"]
        .as_array()
        .expect("a list of buckets")
        .iter()
        .map(|bucket| {
            (
                bucket["b"].as_i64().expect("a bucket number"),
                (
                    bucket["n"].as_i64().expect("a count"),
                    bucket["fp"]
                        .as_str()
                        .expect("a fingerprint of text")
                        .to_string(),
                ),
            )
        })
        .collect()
}

/// 4.5's required case, against the database: the statement `reconcile` runs and the vectors file
/// must agree on every bucket, on `fp`, on `n` and on which ids are not there at all. The file is
/// the same text both sides test against, and the rows are planted with the ids and the numbers it
/// names, deleted ones included.
#[tokio::test]
async fn the_statement_answers_the_vectors_file() {
    let Some(env) = database("vectors").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let file: Value = serde_json::from_str(VECTORS).expect("the vectors file is json");
    for (number, vector) in file["vectors"]
        .as_array()
        .expect("a list")
        .iter()
        .enumerate()
    {
        sqlx::raw_sql("truncate table public.marketplace_user_listings cascade")
            .execute(&env.pool)
            .await
            .expect("an empty shelf");
        let bits = vector["bucketBits"].as_u64().expect("a width") as u32;
        for (id, revision) in terms(vector) {
            let number: i64 = revision.parse().expect("a whole number");
            plant(
                &env.pool,
                SELLER,
                Uuid::parse_str(&id).expect("a uuid"),
                number,
                "active",
            )
            .await;
        }
        for id in deleted(vector) {
            sqlx::query("delete from public.marketplace_user_listings where id = $1")
                .bind(Uuid::parse_str(&id).expect("a uuid"))
                .execute(&env.pool)
                .await
                .expect("a listing that is gone");
        }
        let answer = env.digest(json!(bits)).await;
        let answer = answer.1;
        let want = wanted(vector);
        assert_digest(
            &answer,
            &(vector["n"].as_i64().expect("a count"), want.clone()),
            bits as i64,
        );
        // The whole shelf's fingerprint, which is the file's own number and not a sum of parts.
        let whole =
            answer["buckets"]
                .as_array()
                .expect("buckets")
                .iter()
                .fold(0i64, |acc, bucket| {
                    acc ^ bucket["fp"]
                        .as_str()
                        .expect("text")
                        .parse::<i64>()
                        .expect("whole")
                });
        assert_eq!(
            Some(whole.to_string()),
            vector["fp"].as_str().map(str::to_string),
            "vector {} of the file",
            number + 1
        );
    }
}

/// A sold-out copy and an inactive one are counted; a listing that is gone is not, and leaves the
/// moment it goes (2.6, 4.1). Nothing here filters by status.
#[tokio::test]
async fn a_sold_out_and_an_inactive_copy_stay_in_the_digest() {
    let Some(env) = database("statuses").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let ids = [
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Uuid::new_v4(),
    ];
    for (place, (id, status)) in ids
        .iter()
        .zip(["active", "sold_out", "inactive", "paused"])
        .enumerate()
    {
        plant(&env.pool, SELLER, *id, 1 + place as i64, status).await;
    }
    let want = digest_of(&env.pool, SELLER, 8).await;
    let answer = env.digest(json!(8)).await.1;
    assert_eq!(
        answer["total"].as_i64(),
        Some(4),
        "the four rows of the shelf"
    );
    assert_digest(&answer, &want, 8);
    // The inactive copy is the one a `listings` read hides without `includeInactive` — it is gone
    // from that read and stays in this digest, because it can come back (4.4).
    let gone = ids[2];
    sqlx::query("delete from public.marketplace_user_listings where id = $1")
        .bind(gone)
        .execute(&env.pool)
        .await
        .expect("a listing that is gone");
    let after = env.digest(json!(8)).await.1;
    assert_eq!(
        after["total"].as_i64(),
        Some(3),
        "and one of them is no longer there"
    );
    assert_digest(&after, &digest_of(&env.pool, SELLER, 8).await, 8);
}

/// Another seller's shelf is in none of this: not in a bucket's members, not among the listings, not
/// in `missing` and not in `hidden` — an id of theirs is no listing of this one, which is what
/// `missing` means, and `hidden` speaks only of rows this read kept back.
#[tokio::test]
async fn another_sellers_rows_are_in_none_of_the_three_lists() {
    let Some(env) = database("other_seller").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    // Deliberately in the same buckets: a bucket is the head of an id and nothing else, so only
    // `seller_uid` separates these two shelves.
    let mine = [ident(0x1122, 1), ident(0x3344, 1)];
    let theirs = [ident(0x1122, 2), ident(0x3344, 2)];
    let held = mine.iter().map(ToString::to_string).collect::<Vec<_>>();
    for id in mine {
        plant(&env.pool, SELLER, id, 3, "active").await;
    }
    for id in theirs {
        let status = if id == theirs[0] {
            "active"
        } else {
            "inactive"
        };
        plant(&env.pool, OTHER, id, 4, status).await;
    }

    let answer = env.digest(json!(8)).await.1;
    assert_eq!(answer["total"].as_i64(), Some(2), "two rows of mine");
    assert_digest(&answer, &digest_of(&env.pool, SELLER, 8).await, 8);
    for bucket in answer["buckets"].as_array().expect("buckets") {
        let at = bucket["b"].as_i64().expect("a bucket");
        let members = env.members(8, json!(at)).await.1;
        for id in member_ids(&members) {
            assert!(
                held.contains(&id),
                "bucket {at} named {id}, which is not mine"
            );
        }
    }

    let unknown = Uuid::new_v4();
    let asked = json!([
        id(mine[0]),
        id(theirs[0]),
        id(mine[1]),
        id(theirs[1]),
        id(unknown)
    ]);
    let page = env
        .ok(json!({"action": "listings", "ids": asked.clone()}))
        .await;
    let shown = listing_ids(&page);
    assert_eq!(shown, held, "and only my rows come back");
    assert_eq!(
        page["missing"],
        json!([
            theirs[0].to_string(),
            theirs[1].to_string(),
            unknown.to_string()
        ]),
        "theirs are no listings of mine, in the order asked"
    );
    assert_eq!(
        page["hidden"],
        json!([]),
        "not even the inactive one of them"
    );
}

/// A uuid as the connector takes it: 36 lower-case characters of text.
fn id(id: Uuid) -> String {
    id.to_string()
}

/// The `listingId` of every entry of a page, in the order the answer gives them.
fn listing_ids(page: &Value) -> Vec<String> {
    page["listings"]
        .as_array()
        .expect("a list of listings")
        .iter()
        .map(|listing| {
            listing["listingId"]
                .as_str()
                .expect("an id of text")
                .to_string()
        })
        .collect()
}

/// A write to one listing moves the fingerprint of one bucket and of no other, which is what makes
/// 4.1 a thing to run hourly: the repair reads one bucket rather than the whole shelf (4.3).
#[tokio::test]
async fn one_write_moves_exactly_one_bucket() {
    let Some(env) = database("one_bucket").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let ids = [
        ident(0x1100, 1),
        ident(0x2200, 1),
        ident(0x3300, 1),
        ident(0x4400, 1),
    ];
    for (place, id) in ids.iter().enumerate() {
        plant(&env.pool, SELLER, *id, 10 + place as i64, "active").await;
    }
    let before = env.digest(json!(8)).await.1;
    let moved = ids[1];
    let planted = revision_of(&env.pool, moved).await;
    sqlx::query("update public.marketplace_user_listings set quantity_available = 7 where id = $1")
        .bind(moved)
        .execute(&env.pool)
        .await
        .expect("a write that changes what a buyer sees");
    assert!(
        revision_of(&env.pool, moved).await > planted,
        "and the write took a higher number than the row held (1.2: higher, never next)"
    );
    let after = env.digest(json!(8)).await.1;

    let (before, after) = (read_buckets(&before), read_buckets(&after));
    assert_eq!(
        before.keys().collect::<Vec<_>>(),
        after.keys().collect::<Vec<_>>()
    );
    let changed: Vec<i64> = before
        .keys()
        .filter(|at| before[*at] != after[*at])
        .copied()
        .collect();
    assert_eq!(
        changed,
        vec![bucket_of(&moved.to_string(), 8)],
        "one bucket, that one"
    );
    assert_eq!(before.len(), after.len(), "no bucket arrived or left");
}

/// 4.1's general form at four widths: the same shelf, the same rows, and a narrower cut that is
/// always the wider one with its low bits dropped — which is what lets both sides keep one
/// `bucketBits` per cycle and compare.
#[tokio::test]
async fn the_widths_1_5_8_and_16_cut_the_same_shelf() {
    let Some(env) = database("widths").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let heads = [0x0000u16, 0x0b00, 0x7fff, 0x8000, 0xf400, 0xffff];
    for (place, head) in heads.iter().enumerate() {
        plant(
            &env.pool,
            SELLER,
            ident(*head, place as u8),
            20 + place as i64,
            "active",
        )
        .await;
    }
    for bits in [1i64, 5, 8, 16] {
        let answer = env.digest(json!(bits)).await.1;
        assert_digest(
            &answer,
            &digest_of(&env.pool, SELLER, bits as u32).await,
            bits,
        );
        assert_eq!(
            answer["total"].as_i64(),
            Some(6),
            "every width counts the whole shelf"
        );
        for at in read_buckets(&answer).keys() {
            assert!(at < &(1 << bits), "bucket {at} stands outside {bits} bits");
            if bits > 1 {
                let narrow = read_buckets(&env.digest(json!(1)).await.1);
                assert!(
                    narrow.contains_key(&(at >> (bits - 1))),
                    "bucket {at} at {bits} bits falls in no bucket of the one-bit cut"
                );
            }
        }
    }
    // Sixteen bits is the whole head of the id, so a bucket of that width holds one listing and
    // `more` is never true of it.
    let members = env.members(16, json!(0xf400)).await.1;
    assert_eq!(member_ids(&members), vec![ident(0xf400, 4).to_string()]);
    assert_eq!(members["more"], json!(false));
    assert_eq!(members["bucketBits"], json!(16));
    // The member's number is the row's, as text (4.1): compared with the table rather than with a
    // count of writes, since one sequence is shared by every listing and the numbers are not
    // consecutive.
    let held = revision_of(&env.pool, ident(0xf400, 4)).await;
    assert_eq!(
        members["members"][0]["revision"].as_str(),
        Some(held.to_string().as_str()),
        "of text, and the number the row holds"
    );
}

/// Form two's members come in id order, at most 5,000 of them, and `more` says when the bucket held
/// past that — a tool cannot tell a full bucket from an empty one otherwise.
#[tokio::test]
async fn a_bucket_names_its_members_and_cuts_at_the_limit() {
    let Some(env) = database("members").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    // One bucket of the widest possible kind: every id below starts with the hex digit 7, so its
    // leading bit is 0 and `bucketBits` 1 puts all five thousand and one of them in bucket 0.
    sqlx::raw_sql(
        "insert into public.marketplace_user_listings (id, card_id, seller_uid, seller_name, \
            price_pkn, quantity_available, card_name) \
         select ('7' || lpad(to_hex(gsn), 7, '0') || '-0000-4000-8000-000000000000')::uuid, \
                '220962', 'seller-1', 'alice', 400, 2, 'Espurr' \
           from generate_series(1, 5001) as gsn",
    )
    .execute(&env.pool)
    .await
    .expect("a bucket of five thousand and one rows");

    let answer = env.digest(json!(1)).await.1;
    assert_eq!(answer["total"].as_i64(), Some(5_001));
    assert_eq!(
        read_buckets(&answer).keys().copied().collect::<Vec<_>>(),
        vec![0],
        "one bucket holds them all"
    );

    let members = env.members(1, json!(0)).await.1;
    assert_eq!(members["bucket"].as_i64(), Some(0));
    assert_eq!(
        members["members"].as_array().expect("members").len(),
        MEMBER_LIMIT as usize,
        "and the answer is cut at the limit"
    );
    assert_eq!(members["more"], json!(true), "which the answer says");
    let ids = member_ids(&members);
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted, "in id order");
    assert_eq!(
        ids.first().map(String::as_str),
        Some("70000001-0000-4000-8000-000000000000")
    );
    assert_eq!(
        ids.last().map(String::as_str),
        Some("70001388-0000-4000-8000-000000000000"),
        "5,000 of them, and 5,001 remain to ask about"
    );
    let revision = members["members"][0]["revision"].as_str().expect("text");
    assert!(
        revision.parse::<i64>().is_ok(),
        "a number of text: {revision}"
    );

    // A bucket of one row answers whole, with nothing held back.
    plant(&env.pool, SELLER, ident(0xa000, 1), 30, "active").await;
    let single = env.members(1, json!(1)).await.1;
    assert_eq!(member_ids(&single), vec![ident(0xa000, 1).to_string()]);
    assert_eq!(single["more"], json!(false));
}

/// A transaction of this case's own pool that stays open, holding one row of this seller's shelf:
/// its id is what the horizon must still stand below.
async fn open_shelf(env: &Env) -> (sqlx::pool::PoolConnection<sqlx::Postgres>, String) {
    let mut held = env.pool.acquire().await.expect("a second connection");
    sqlx::raw_sql("begin")
        .execute(&mut *held)
        .await
        .expect("a transaction that stays open");
    sqlx::raw_sql(
        "insert into public.marketplace_user_listings (id, card_id, seller_uid, seller_name, \
            price_pkn, quantity_available, card_name) \
         values ('12000000-0000-4000-8000-000000000000', '220962', 'seller-1', 'alice', 400, 2, \
            'Espurr')",
    )
    .execute(&mut *held)
    .await
    .expect("a row inside it");
    let open: String = sqlx::query_scalar("select pg_current_xact_id()::text")
        .fetch_one(&mut *held)
        .await
        .expect("the id of the open transaction");
    (held, open)
}

/// 4.1's `horizon` is the newest *finished* position, so an open transaction of any kind holds it
/// back: a reader that took the digest is sure that everything below it is settled and that nothing
/// it names has been read past.
/// `horizon` names a point the log has *finished* reaching: a transaction that is still open is
/// neither on the shelf nor past the horizon, and its rows arrive at both together when it commits.
/// A tool needs this, because a mismatch whose members all stand above the horizon is movement and
/// not divergence, and is re-checked next cycle rather than repaired (4.1).
#[tokio::test]
async fn the_horizon_waits_for_an_open_transaction() {
    let Some(env) = database("horizon").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let empty = env.digest(json!(8)).await.1;
    assert_eq!(
        empty["buckets"],
        json!([]),
        "a shelf of nothing names no bucket"
    );
    assert_eq!(empty["total"], json!(0));
    assert_eq!(
        empty["horizon"],
        json!(["0", "0"]),
        "and no position at all"
    );

    // The horizon has to be up past the ids of this case before one is opened on purpose: it moves
    // forward only, and a transaction of another case holds it down beside this one.
    let ours: String = sqlx::query_scalar("select pg_current_xact_id()::text")
        .fetch_one(&env.pool)
        .await
        .expect("an id of this case");
    past(&env.pool, &ours).await;

    plant(&env.pool, SELLER, ident(0x1000, 1), 5, "active").await;
    let (first, first_id) = newest_position(&env.pool).await.expect("its event");
    past(&env.pool, &first).await;
    let answer = env.digest(json!(8)).await.1;
    assert_eq!(
        answer["horizon"],
        json!([first.clone(), first_id.to_string()]),
        "the newest finished position of this seller's log"
    );

    let (mut held, open) = open_shelf(&env).await;
    let during = env.digest(json!(8)).await.1;
    assert_eq!(
        during["total"].as_i64(),
        Some(1),
        "the row of an open transaction is not on the shelf yet"
    );
    assert_eq!(
        during["horizon"],
        json!([first, first_id.to_string()]),
        "and it moves the horizon not"
    );
    let below: bool = sqlx::query_scalar("select $1::xid8 < $2::xid8")
        .bind(during["horizon"][0].as_str().expect("a position"))
        .bind(&open)
        .fetch_one(&env.pool)
        .await
        .expect("the horizon against the open transaction");
    assert!(
        below,
        "the horizon stands below a transaction that has not finished"
    );

    sqlx::raw_sql("commit")
        .execute(&mut *held)
        .await
        .expect("and then it finishes");
    drop(held);
    past(&env.pool, &open).await;
    let (second, second_id) = newest_position(&env.pool).await.expect("both events");
    let after = env.digest(json!(8)).await.1;
    assert_eq!(after["total"].as_i64(), Some(2), "the row is on the shelf");
    assert_eq!(
        after["horizon"],
        json!([second, second_id.to_string()]),
        "and past it"
    );
}

/// 4.4 with `ids`: my rows, a row this read keeps back, a row of another seller, a row that is no
/// row, and the same id twice.
#[tokio::test]
async fn mixed_ids_are_answered_missing_or_hidden() {
    let Some(env) = database("mixed_ids").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let mine = ident(0x1000, 1);
    let doze = ident(0x2000, 1);
    let stranger = ident(0x3000, 1);
    let unknown = Uuid::new_v4();
    plant(&env.pool, SELLER, mine, 6, "active").await;
    plant(&env.pool, SELLER, doze, 7, "inactive").await;
    plant(&env.pool, OTHER, stranger, 8, "active").await;

    let asked = json!([id(mine), id(stranger), id(doze), id(mine), id(unknown)]);
    let page = env
        .ok(json!({"action": "listings", "ids": asked.clone()}))
        .await;
    assert_eq!(
        listing_ids(&page),
        vec![mine.to_string()],
        "the one row this read may show"
    );
    assert_eq!(
        page["missing"],
        json!([stranger.to_string(), unknown.to_string()]),
        "in the order asked, asked once"
    );
    assert_eq!(
        page["hidden"],
        json!([doze.to_string()]),
        "mine, and kept back by this read rather than by the shelf"
    );
    // An id list is a comparison and not a page: no cursor to carry on with, and no paging (4.4).
    assert!(page["cursor"].is_null(), "{page}");
    assert!(page.get("next").is_none(), "and no second half of a page");

    let whole = env
        .ok(json!({"action": "listings", "ids": asked, "includeInactive": true}))
        .await;
    assert_eq!(
        listing_ids(&whole),
        vec![mine.to_string(), doze.to_string()]
    );
    assert_eq!(
        whole["missing"],
        json!([stranger.to_string(), unknown.to_string()]),
        "the same answer to the same question"
    );
    assert_eq!(
        whole["hidden"],
        json!([]),
        "nothing is hidden from a read that hides nothing"
    );
    let doze_held = revision_of(&env.pool, doze).await.to_string();
    assert_eq!(
        whole["listings"][1]["revision"].as_str(),
        Some(doze_held.as_str()),
        "and the number is the row's"
    );
    assert_eq!(doze_held, "7", "the number this case planted, by name");
}

/// Two hundred ids are a full answer; two hundred and one is refused rather than cut, and so is an
/// entry that is no uuid — a repair that silently dropped half a bucket would report it as a
/// deletion.
#[tokio::test]
async fn two_hundred_ids_are_answered_and_two_hundred_and_one_is_not() {
    let Some(env) = database("id_limit").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let mut asked: Vec<String> = Vec::new();
    for place in 0..200usize {
        let id = Uuid::new_v4();
        if place % 2 == 0 {
            plant(&env.pool, SELLER, id, 3 + place as i64, "active").await;
        }
        asked.push(id.to_string());
    }
    let page = env
        .ok(json!({"action": "listings", "ids": asked.clone()}))
        .await;
    assert_eq!(listing_ids(&page).len(), 100, "every row that exists");
    assert_eq!(page["missing"].as_array().expect("the rest").len(), 100);

    asked.push(Uuid::new_v4().to_string());
    let (status, answer) = env.ask(json!({"action": "listings", "ids": asked})).await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "one more than 200: {answer}"
    );

    let (status, _) = env
        .ask(json!({"action": "listings", "ids": ["not-a-uuid"]}))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "an entry that is no uuid");
    let (status, _) = env
        .ask(json!({"action": "listings", "ids": Uuid::new_v4().to_string()}))
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "and an `ids` that is no list"
    );
}

/// 4.4's one form: an id is asked as this action answers it. `Uuid::parse_str` is more generous than the
/// contract — it takes braces, a `urn:uuid:` prefix, the 32-character hyphenless form and space padding —
/// and a generous form that reached the store would come back in neither `listings` nor `missing` nor
/// `hidden`: the tool would read a listing it asked for as one that never existed. Upper or lower case is
/// the single difference that survives the round trip, so it is taken and answered in lower case.
#[tokio::test]
async fn an_id_is_asked_in_the_form_this_action_answers() {
    let Some(env) = database("id_form").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let mine = ident(0x4000, 1);
    plant(&env.pool, SELLER, mine, 9, "active").await;
    let canonical = id(mine);

    let page = env
        .ok(json!({"action": "listings", "ids": [canonical.to_uppercase()]}))
        .await;
    assert_eq!(
        listing_ids(&page),
        vec![canonical.clone()],
        "an id asked in capitals is answered in the shelf's own text: {page}"
    );
    assert_eq!(
        page["missing"],
        json!([]),
        "and the row is found, not reported gone: {page}"
    );

    for shape in [
        format!("{{{canonical}}}"),
        format!("urn:uuid:{canonical}"),
        canonical.replace('-', ""),
        format!(" {canonical} "),
        "0".repeat(36),
        "not-a-uuid".to_string(),
        String::new(),
    ] {
        let (status, answer) = env
            .ask(json!({"action": "listings", "ids": [shape.clone()]}))
            .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "`{shape}` is no id of this contract: {answer}"
        );
    }
    let (status, answer) = env
        .ask(json!({"action": "listings", "ids": [json!(42)]}))
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "and an entry that is no text: {answer}"
    );
}

/// The keys one entry of `listings` carries: 6.1's `revision` is the only addition to what the
/// action answered before, so a consumer written against the old shape reads the same fields.
const ENTRY_KEYS: [&str; 28] = [
    "altered",
    "cardId",
    "collectorNumber",
    "condition",
    "ctProductId",
    "externalKey",
    "firstEdition",
    "foilState",
    "game",
    "language",
    "lastSoldMinEurCents",
    "listingId",
    "location",
    "name",
    "priceEurCents",
    "pricePkn",
    "pricingAutoDaily",
    "pricingGroupId",
    "pricingGroupName",
    "pricingStrategyId",
    "pricingStrategyName",
    "quantity",
    "reverse",
    "revision",
    "setName",
    "signed",
    "status",
    "updatedAt",
];

/// Without `ids` the listing read is what it always was: the same two keys, the same keyset paging,
/// the same rows and the same shape, and 6.1's number on each of them.
#[tokio::test]
async fn a_page_without_ids_is_todays_answer_plus_revision() {
    let Some(env) = database("page_shape").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let ids = [ident(0x1000, 1), ident(0x2000, 1), ident(0x3000, 1)];
    for (place, id) in ids.iter().enumerate() {
        plant(&env.pool, SELLER, *id, 3 + place as i64, "active").await;
    }
    plant(&env.pool, SELLER, ident(0x4000, 1), 9, "inactive").await;

    let first = env.ok(json!({"action": "listings", "limit": 2})).await;
    // The keys of the answer, sorted: which order an object carries its keys in is not a property
    // of the reply, and a serialiser may change it without changing what the tool is told.
    let mut keys = first
        .as_object()
        .expect("an object")
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    keys.sort();
    assert_eq!(
        keys,
        vec!["cursor".to_string(), "listings".to_string()],
        "{keys:?}"
    );
    assert_eq!(
        listing_ids(&first),
        vec![ids[0].to_string(), ids[1].to_string()]
    );
    assert_eq!(
        first["cursor"].as_str(),
        Some(ids[1].to_string().as_str()),
        "the last row of the page"
    );
    for (place, listing) in first["listings"]
        .as_array()
        .expect("a page")
        .iter()
        .enumerate()
    {
        let mut entry = listing
            .as_object()
            .expect("an object")
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        entry.sort();
        assert_eq!(entry, ENTRY_KEYS, "the shape of one listing");
        // Compared with the row, not with a count of writes: the numbers of one seller's listings
        // are not consecutive, because one sequence is shared by every listing (1.2, 6.1).
        let held = revision_of(&env.pool, ids[place]).await.to_string();
        assert_eq!(
            listing["revision"].as_str(),
            Some(held.as_str()),
            "and its number, as text, is the row's"
        );
    }

    // The page runs in id order, so the second call answers the third row and nothing else.
    let held_last = revision_of(&env.pool, ids[2]).await.to_string();
    let second = env
        .ok(json!({"action": "listings", "limit": 2, "cursor": first["cursor"]}))
        .await;
    assert_eq!(
        listing_ids(&second),
        vec![ids[2].to_string()],
        "the third row, and no fourth"
    );
    assert_eq!(
        second["listings"][0]["revision"].as_str(),
        Some(held_last.as_str()),
        "carrying the same number the row holds"
    );
    assert!(
        second["cursor"].is_null(),
        "so there is nowhere left to page to"
    );
}

/// 4.4: `includeInactive` is a switch of the `ids` comparison and of nothing else. A paged read keeps an
/// off-sale row back whether the caller asked for it or not, which is why a repair reads a bucket's
/// members, where the row is named, and asks for it by `ids`.
#[tokio::test]
async fn an_inactive_row_stays_behind_a_page_whatever_was_asked() {
    let Some(env) = database("inactive_page").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    let ids = [ident(0x1000, 1), ident(0x2000, 1), ident(0x3000, 1)];
    for id in ids {
        plant(&env.pool, SELLER, id, 3, "active").await;
    }
    let off = ident(0x4000, 1);
    plant(&env.pool, SELLER, off, 9, "inactive").await;
    let on_shelf = ids.iter().map(|i| i.to_string()).collect::<Vec<_>>();

    for width in [10, 500] {
        let widened = env
            .ok(json!({"action": "listings", "limit": width, "includeInactive": true}))
            .await;
        assert_eq!(
            listing_ids(&widened),
            on_shelf,
            "asked for by name, and still kept back: {widened}"
        );
        let plain = env.ok(json!({"action": "listings", "limit": width})).await;
        assert_eq!(
            listing_ids(&plain),
            on_shelf,
            "the same page as it is without the ask"
        );
    }
}

/// A width outside 1 to 16 and a bucket outside the range that width cuts are both a 400: either one
/// changes the buckets on both sides of a comparison, so guessing one is worse than refusing it.
#[tokio::test]
async fn the_width_and_the_bucket_are_checked() {
    let Some(env) = database("checked").await else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set");
        return;
    };
    plant(&env.pool, SELLER, ident(0x1000, 1), 3, "active").await;
    for bad in [
        json!(0),
        json!(17),
        json!(-1),
        json!(8.5),
        json!(true),
        json!("eight"),
        json!(""),
        json!([8]),
    ] {
        let (status, answer) = env.digest(bad.clone()).await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "bucketBits {bad}: {answer}"
        );
    }
    let (status, answer) = env
        .ask(json!({"action": "reconcile", "bucketBits": 3, "bucket": 8}))
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "a bucket of ten at three bits: {answer}"
    );
    let (status, answer) = env
        .ask(json!({"action": "reconcile", "bucketBits": 3, "bucket": -1}))
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "and a negative one: {answer}"
    );
    let (status, answer) = env
        .ask(json!({"action": "reconcile", "bucketBits": 3, "bucket": true}))
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "and a shape that is no number: {answer}"
    );

    // The default width, and a number sent as its text, which is how a tool that read the reply
    // sends it back.
    let named = env.ok(json!({"action": "reconcile"})).await;
    let text = env.digest(json!("8")).await.1;
    assert_eq!(named["bucketBits"], json!(8), "8 when none is named");
    assert_eq!(
        named["buckets"], text["buckets"],
        "and the same answer either way"
    );
    let bucket = read_buckets(&text)
        .into_keys()
        .next()
        .expect("the one bucket");
    let members = env
        .ask(json!({"action": "reconcile", "bucketBits": "8", "bucket": bucket.to_string()}))
        .await;
    assert_eq!(members.0, StatusCode::OK, "{:?}", members.1);
    assert_eq!(member_ids(&members.1), vec![ident(0x1000, 1).to_string()]);
}
