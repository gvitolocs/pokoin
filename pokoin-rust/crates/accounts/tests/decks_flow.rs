mod common;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use common::*;
use http_body_util::BodyExt;
use pokoin_accounts::domain::decks::deck_id_for_key;
use pokoin_accounts::http::{HttpRequest, HttpResponse, HttpTransport, TransportError};
use pokoin_accounts::state::Clock;
use pokoin_accounts::{router, DomainState};
use serde_json::{json, Value};
use tower::ServiceExt;

const DOC_ROOT: &str = "projects/pokoin-test/databases/(default)/documents";

struct FixedClock(AtomicI64);

impl FixedClock {
    fn new(millis: i64) -> Arc<Self> {
        Arc::new(Self(AtomicI64::new(millis)))
    }

    fn set(&self, millis: i64) {
        self.0.store(millis, Ordering::SeqCst);
    }
}

impl Clock for FixedClock {
    fn now(&self) -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::from_timestamp_millis(self.0.load(Ordering::SeqCst)).unwrap()
    }
}

#[derive(Clone)]
struct StoredDoc {
    fields: Value,
    version: u64,
}

#[derive(Default)]
struct StoreState {
    docs: HashMap<String, StoredDoc>,
    txs: HashMap<String, TxState>,
    version: u64,
    next_tx: u64,
    collection_versions: HashMap<String, u64>,
}

struct TxState {
    start_version: u64,
    read_docs: HashSet<String>,
    read_collections: HashSet<String>,
}

type ReadBarrier = (usize, Arc<tokio::sync::Notify>, Arc<AtomicU64>);

struct MockFirestore {
    state: Mutex<StoreState>,
    /// Counts `:batchGet` calls during transactions so tests can synchronize
    /// two concurrent transactions right between their read and their commit.
    tx_get_barrier: Mutex<Option<ReadBarrier>>,
}

impl MockFirestore {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(StoreState::default()),
            tx_get_barrier: Mutex::new(None),
        })
    }

    fn install_read_barrier(&self, count: usize) {
        *self.tx_get_barrier.lock().unwrap() = Some((
            count,
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(AtomicU64::new(0)),
        ));
    }

    fn clear_read_barrier(&self) {
        *self.tx_get_barrier.lock().unwrap() = None;
    }

    fn doc_count(&self, collection: &str) -> usize {
        let prefix = format!("{DOC_ROOT}/{collection}/");
        self.state
            .lock()
            .unwrap()
            .docs
            .keys()
            .filter(|name| name.starts_with(&prefix))
            .count()
    }

    fn seed_doc(&self, rel_path: &str, fields: Value) {
        let name = format!("{DOC_ROOT}/{rel_path}");
        let collection = rel_path.split('/').next().unwrap_or("").to_string();
        let mut st = self.state.lock().unwrap();
        st.version += 1;
        let ver = st.version;
        st.docs.insert(
            name,
            StoredDoc {
                fields,
                version: ver,
            },
        );
        st.collection_versions.insert(collection, ver);
    }

    fn handle_begin_tx(&self) -> HttpResponse {
        let mut st = self.state.lock().unwrap();
        st.next_tx += 1;
        let id = format!("tx-{}", st.next_tx);
        let start_version = st.version;
        st.txs.insert(
            id.clone(),
            TxState {
                start_version,
                read_docs: HashSet::new(),
                read_collections: HashSet::new(),
            },
        );
        HttpResponse::json(200, json!({ "transaction": id }))
    }

    fn handle_batch_get(&self, body: &Value) -> HttpResponse {
        let tx_id = body.get("transaction").and_then(Value::as_str);
        let names = body
            .get("documents")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut st = self.state.lock().unwrap();
        let mut results = Vec::new();
        for name_val in names {
            let Some(name) = name_val.as_str() else {
                continue;
            };
            if let Some(tx_id) = tx_id {
                if let Some(tx) = st.txs.get_mut(tx_id) {
                    tx.read_docs.insert(name.to_string());
                }
            }
            match st.docs.get(name) {
                Some(doc) => results.push(json!({
                    "found": {
                        "name": name,
                        "fields": doc.fields.clone()
                    }
                })),
                None => results.push(json!({ "missing": name })),
            }
        }
        HttpResponse::json(200, Value::Array(results))
    }

    fn handle_get_doc(&self, url: &str) -> HttpResponse {
        let Some(pos) = url.find(DOC_ROOT) else {
            return HttpResponse::json(
                404,
                json!({ "error": { "code": 5, "message": "not found" } }),
            );
        };
        let name = url[pos..].split('?').next().unwrap_or("");
        let st = self.state.lock().unwrap();
        match st.docs.get(name) {
            Some(doc) => HttpResponse::json(
                200,
                json!({
                    "name": name,
                    "fields": doc.fields.clone()
                }),
            ),
            None => HttpResponse::json(
                404,
                json!({ "error": { "code": 5, "status": "NOT_FOUND", "message": "not found" } }),
            ),
        }
    }

    fn handle_run_query(&self, body: &Value) -> HttpResponse {
        let tx_id = body.get("transaction").and_then(Value::as_str);
        let sq = body.get("structuredQuery").cloned().unwrap_or(json!({}));
        let col = sq
            .get("from")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|entry| entry.get("collectionId"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let limit = sq.get("limit").and_then(Value::as_i64).unwrap_or(i64::MAX) as usize;
        let filter = sq.get("where").and_then(|w| w.get("fieldFilter")).cloned();

        let mut st = self.state.lock().unwrap();
        if let Some(tx_id) = tx_id {
            if let Some(tx) = st.txs.get_mut(tx_id) {
                tx.read_collections.insert(col.clone());
            }
        }
        let prefix = format!("{DOC_ROOT}/{col}/");
        let mut matched: Vec<Value> = Vec::new();
        for (name, doc) in &st.docs {
            if !name.starts_with(&prefix) {
                continue;
            }
            if let Some(ref f) = filter {
                let field = f
                    .get("field")
                    .and_then(|x| x.get("fieldPath"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let expected = f.get("value");
                let actual = doc.fields.get(field);
                if actual != expected {
                    continue;
                }
            }
            matched.push(json!({
                "document": {
                    "name": name,
                    "fields": doc.fields.clone()
                }
            }));
            if matched.len() >= limit {
                break;
            }
        }
        if matched.is_empty() {
            matched.push(json!({ "readTime": "2027-01-01T00:00:00Z" }));
        }
        HttpResponse::json(200, Value::Array(matched))
    }

    fn handle_commit(&self, body: &Value) -> HttpResponse {
        let tx_id = body.get("transaction").and_then(Value::as_str);
        let writes = body
            .get("writes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();

        let mut st = self.state.lock().unwrap();
        if let Some(tx_id) = tx_id {
            let Some(tx) = st.txs.remove(tx_id) else {
                return HttpResponse::json(
                    409,
                    json!({ "error": { "code": 10, "status": "ABORTED", "message": "unknown transaction" } }),
                );
            };
            for doc_name in &tx.read_docs {
                if let Some(doc) = st.docs.get(doc_name) {
                    if doc.version > tx.start_version {
                        return HttpResponse::json(
                            409,
                            json!({ "error": { "code": 10, "status": "ABORTED", "message": "contention on document" } }),
                        );
                    }
                }
            }
            for col in &tx.read_collections {
                if st.collection_versions.get(col).copied().unwrap_or(0) > tx.start_version {
                    return HttpResponse::json(
                        409,
                        json!({ "error": { "code": 10, "status": "ABORTED", "message": "contention on query" } }),
                    );
                }
            }
        }

        // Check preconditions before mutating anything.
        for write in &writes {
            let target = write
                .get("update")
                .and_then(|u| u.get("name"))
                .and_then(Value::as_str)
                .or_else(|| write.get("delete").and_then(Value::as_str));
            let Some(name) = target else {
                continue;
            };
            if let Some(cond) = write.get("currentDocument") {
                let exists = st.docs.contains_key(name);
                if cond.get("exists").and_then(Value::as_bool) == Some(false) && exists {
                    return HttpResponse::json(
                        409,
                        json!({ "error": { "code": 10, "status": "ABORTED", "message": "document already exists" } }),
                    );
                }
                if cond.get("exists").and_then(Value::as_bool) == Some(true) && !exists {
                    return HttpResponse::json(
                        409,
                        json!({ "error": { "code": 10, "status": "ABORTED", "message": "document missing" } }),
                    );
                }
            }
        }

        st.version += 1;
        let ver = st.version;
        let mut results = Vec::new();
        for write in &writes {
            if let Some(update) = write.get("update") {
                let name = update["name"].as_str().unwrap_or("").to_string();
                let fields = update["fields"].clone();
                let rel = name.strip_prefix(&format!("{DOC_ROOT}/")).unwrap_or(&name);
                let col = rel.split('/').next().unwrap_or("").to_string();
                st.docs.insert(
                    name,
                    StoredDoc {
                        fields,
                        version: ver,
                    },
                );
                st.collection_versions.insert(col, ver);
            } else if let Some(delete_name) = write.get("delete").and_then(Value::as_str) {
                let rel = delete_name
                    .strip_prefix(&format!("{DOC_ROOT}/"))
                    .unwrap_or(delete_name);
                let col = rel.split('/').next().unwrap_or("").to_string();
                st.docs.remove(delete_name);
                st.collection_versions.insert(col, ver);
            }
            results.push(json!({}));
        }
        HttpResponse::json(200, json!({ "writeResults": results }))
    }

    fn handle_rollback(&self, body: &Value) -> HttpResponse {
        if let Some(tx_id) = body.get("transaction").and_then(Value::as_str) {
            self.state.lock().unwrap().txs.remove(tx_id);
        }
        HttpResponse::json(200, json!({}))
    }
}

struct MockTransport {
    db: Arc<MockFirestore>,
}

#[async_trait::async_trait]
impl HttpTransport for MockTransport {
    async fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        if request.url.contains("https://test.local/oauth") {
            return Ok(oauth_response("test-token", 3600));
        }
        if request.url.contains("https://test.local/jwks") {
            return Ok(jwks_response());
        }
        let body: Value = if request.body.is_empty() {
            json!({})
        } else {
            serde_json::from_slice(&request.body).unwrap_or(json!({}))
        };
        if request.url.ends_with(":beginTransaction") {
            return Ok(self.db.handle_begin_tx());
        }
        if request.url.ends_with(":batchGet") {
            let response = self.db.handle_batch_get(&body);
            let barrier = { self.db.tx_get_barrier.lock().unwrap().clone() };
            if let Some((target, notify, arrived)) = barrier {
                let n = arrived.fetch_add(1, Ordering::SeqCst) + 1;
                if n as usize == target {
                    self.db.clear_read_barrier();
                    notify.notify_waiters();
                } else if (n as usize) < target {
                    let _ =
                        tokio::time::timeout(std::time::Duration::from_secs(2), notify.notified())
                            .await;
                }
            }
            return Ok(response);
        }
        if request.url.ends_with(":runQuery") {
            return Ok(self.db.handle_run_query(&body));
        }
        if request.url.ends_with(":commit") {
            return Ok(self.db.handle_commit(&body));
        }
        if request.url.ends_with(":rollback") {
            return Ok(self.db.handle_rollback(&body));
        }
        if request.method == "GET" && request.url.contains("/documents/") {
            return Ok(self.db.handle_get_doc(&request.url));
        }
        Ok(HttpResponse::json(
            599,
            json!({ "error": { "message": format!("unmocked: {} {}", request.method, request.url) } }),
        ))
    }
}

fn harness(now_ms: i64) -> (axum::Router, Arc<MockFirestore>, Arc<FixedClock>) {
    let db = MockFirestore::new();
    let clock = FixedClock::new(now_ms);
    let transport = Arc::new(MockTransport { db: db.clone() });
    let state = DomainState::with_transport(test_config(), transport).with_clock(clock.clone());
    (router(state), db, clock)
}

fn token_for(uid: &str, email: &str) -> String {
    let now = chrono::Utc::now().timestamp();
    sign_id_token(id_token_claims(uid, email, now))
}

async fn call_raw(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Vec<u8>>,
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = match body {
        Some(bytes) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(bytes))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = app.clone().oneshot(request).await.expect("router responds");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json, headers)
}

async fn call_json(
    app: &axum::Router,
    method: &str,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value, axum::http::HeaderMap) {
    let bytes = body.map(|b| serde_json::to_vec(&b).unwrap());
    call_raw(app, method, uri, token, bytes).await
}

fn sample_item(card_id: &str, key: &str, qty: i64) -> Value {
    json!({
        "key": key,
        "cardId": card_id,
        "name": format!("Card {key}"),
        "number": key,
        "set": "Sample Set",
        "section": "main",
        "qty": qty
    })
}

fn sample_deck(game: &str, name: &str, items: Vec<Value>) -> Value {
    json!({
        "game": game,
        "name": name,
        "format": "standard",
        "note": "line 1\nline 2",
        "cover": null,
        "items": items
    })
}

#[tokio::test]
async fn create_read_list_order_and_idempotent_key() {
    let base_ms = 1_790_000_000_000_i64;
    let (app, db, clock) = harness(base_ms);
    let tok = token_for("alice", "alice@example.com");

    // Unauthenticated list and read are rejected.
    let (status, _, headers) = call_json(&app, "GET", "/api/marketplace-decks", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");

    // Create first deck.
    let first_body = json!({
        "key": "client-key-1",
        "deck": sample_deck(
            "one-piece",
            "Red Straw Hats",
            vec![
                sample_item("1001", "OP01-001", 1),
                sample_item("1002", "OP01-016", 4),
                sample_item("1003", "OP01-025", 4),
                sample_item("1004", "OP01-051", 4),
            ],
        )
    });
    let (status, created1, headers) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&tok),
        Some(first_body.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    let d1 = &created1["deck"];
    let d1_id = d1["id"].as_str().unwrap().to_string();
    assert_eq!(d1_id, deck_id_for_key("alice", "client-key-1"));
    assert_eq!(d1["rev"], 1);
    assert_eq!(d1["game"], "one_piece");
    assert_eq!(d1["name"], "Red Straw Hats");
    assert_eq!(d1["note"], "line 1\nline 2");
    assert!(d1["shareId"].is_null());
    assert!(d1.get("uid").is_none());
    assert!(d1.get("email").is_none());

    // Exact replay with same key and content returns the same deck, rev still 1.
    clock.set(base_ms + 1_000);
    let (status, replay, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&tok),
        Some(first_body),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay["deck"], *d1);
    assert_eq!(db.doc_count("user_decks"), 1);

    // Same key with different content answers 409 deck_changed with stored deck.
    let (status, conflict, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&tok),
        Some(json!({
            "key": "client-key-1",
            "deck": sample_deck("one_piece", "Different Name", vec![])
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(conflict["code"], "deck_changed");
    assert_eq!(conflict["deck"], *d1);

    // Create second deck later so it sorts first.
    clock.set(base_ms + 5_000);
    let (status, created2, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&tok),
        Some(json!({
            "key": "client-key-2",
            "deck": sample_deck("pokemon", "Charizard ex", vec![sample_item("2001", "OBF-125", 3)])
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let d2_id = created2["deck"]["id"].as_str().unwrap().to_string();

    // List returns summaries, newest change first, without items or note.
    let (status, list_body, headers) =
        call_json(&app, "GET", "/api/marketplace-decks", Some(&tok), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    let decks = list_body["decks"].as_array().unwrap();
    assert_eq!(decks.len(), 2);
    assert_eq!(decks[0]["id"], d2_id);
    assert_eq!(decks[0]["count"], 3);
    assert_eq!(decks[0]["unique"], 1);
    assert_eq!(decks[0]["fan"], json!(["2001"]));
    assert!(decks[0].get("items").is_none());
    assert!(decks[0].get("note").is_none());

    assert_eq!(decks[1]["id"], d1_id);
    assert_eq!(decks[1]["count"], 13);
    assert_eq!(decks[1]["unique"], 4);
    assert_eq!(decks[1]["fan"], json!(["1001", "1002", "1003"]));

    // Updating deck 1 moves it to the front of the list.
    clock.set(base_ms + 9_000);
    let (status, updated1, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&tok),
        Some(json!({
            "id": d1_id,
            "rev": 1,
            "deck": sample_deck("one_piece", "Red Straw Hats v2", vec![sample_item("1001", "OP01-001", 1)])
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated1["deck"]["rev"], 2);
    assert_eq!(updated1["deck"]["createdAt"], d1["createdAt"]);
    assert_ne!(updated1["deck"]["updatedAt"], d1["updatedAt"]);

    let (status, read1, _) = call_json(
        &app,
        "GET",
        &format!("/api/marketplace-decks?id={d1_id}"),
        Some(&tok),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(read1["deck"], updated1["deck"]);

    let (_, list_after, _) =
        call_json(&app, "GET", "/api/marketplace-decks", Some(&tok), None).await;
    assert_eq!(list_after["decks"][0]["id"], d1_id);
    assert_eq!(list_after["decks"][1]["id"], d2_id);
}

#[tokio::test]
async fn rev_conflicts_and_concurrent_saves_cannot_both_win() {
    let base_ms = 1_790_000_010_000_i64;
    let (app, db, clock) = harness(base_ms);
    let tok = token_for("alice", "alice@example.com");

    // Two simultaneous creates with the same key produce exactly one deck.
    db.install_read_barrier(2);
    let body_a = json!({
        "key": "race-key",
        "deck": sample_deck("magic", "Mono Red", vec![sample_item("500", "Bolt", 4)])
    });
    let (res_a, res_b) = tokio::join!(
        call_json(
            &app,
            "POST",
            "/api/marketplace-decks?action=save",
            Some(&tok),
            Some(body_a.clone()),
        ),
        call_json(
            &app,
            "POST",
            "/api/marketplace-decks?action=save",
            Some(&tok),
            Some(body_a),
        ),
    );
    assert_eq!(res_a.0, StatusCode::OK);
    assert_eq!(res_b.0, StatusCode::OK);
    assert_eq!(res_a.1["deck"]["id"], res_b.1["deck"]["id"]);
    assert_eq!(db.doc_count("user_decks"), 1);

    let deck_id = res_a.1["deck"]["id"].as_str().unwrap().to_string();

    // Two simultaneous updates at rev 1: exactly one wins, the other gets 409 deck_changed.
    clock.set(base_ms + 1_000);
    db.install_read_barrier(2);
    let upd_a = json!({
        "id": deck_id,
        "rev": 1,
        "deck": sample_deck("magic", "Mono Red A", vec![sample_item("500", "Bolt", 4)])
    });
    let upd_b = json!({
        "id": deck_id,
        "rev": 1,
        "deck": sample_deck("magic", "Mono Red B", vec![sample_item("501", "Shock", 4)])
    });
    let (r1, r2) = tokio::join!(
        call_json(
            &app,
            "POST",
            "/api/marketplace-decks?action=save",
            Some(&tok),
            Some(upd_a),
        ),
        call_json(
            &app,
            "POST",
            "/api/marketplace-decks?action=save",
            Some(&tok),
            Some(upd_b),
        ),
    );
    let statuses = [r1.0, r2.0];
    assert!(
        statuses.contains(&StatusCode::OK) && statuses.contains(&StatusCode::CONFLICT),
        "expected one 200 and one 409, got {statuses:?}"
    );
    let (winner, loser) = if r1.0 == StatusCode::OK {
        (r1, r2)
    } else {
        (r2, r1)
    };
    assert_eq!(winner.1["deck"]["rev"], 2);
    assert_eq!(loser.1["code"], "deck_changed");
    assert_eq!(loser.1["deck"], winner.1["deck"]);

    // Old rev is rejected with 409 deck_changed and stored deck.
    let (status, stale, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&tok),
        Some(json!({
            "id": deck_id,
            "rev": 1,
            "deck": sample_deck("magic", "Stale", vec![])
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(stale["code"], "deck_changed");
    assert_eq!(stale["deck"], winner.1["deck"]);

    // Missing rev on update is refused.
    let (status, missing_rev, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&tok),
        Some(json!({
            "id": deck_id,
            "deck": sample_deck("magic", "No Rev", vec![])
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(missing_rev["code"], "deck_rev_required");
}

#[tokio::test]
async fn ownership_delete_reuse_key_and_share_lifecycle() {
    let base_ms = 1_790_000_020_000_i64;
    let (app, db, clock) = harness(base_ms);
    let alice = token_for("alice", "alice@example.com");
    let bob = token_for("bob", "bob@example.com");

    // Alice creates a deck.
    let (status, created, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(json!({
            "key": "reusable-key",
            "deck": sample_deck("pokemon", "Pikachu Deck", vec![sample_item("42", "SVI-25", 4)])
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let id = created["deck"]["id"].as_str().unwrap().to_string();

    // Bob cannot read, update, share, or delete Alice's deck.
    let (status, body, _) = call_json(
        &app,
        "GET",
        &format!("/api/marketplace-decks?id={id}"),
        Some(&bob),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "deck_not_found");

    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&bob),
        Some(json!({
            "id": id,
            "rev": 1,
            "deck": sample_deck("pokemon", "Hijack", vec![])
        })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "deck_not_found");

    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=share",
        Some(&bob),
        Some(json!({ "id": id, "shared": true })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "deck_not_found");

    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=delete",
        Some(&bob),
        Some(json!({ "id": id })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "deck_not_found");

    // Share produces a 128-bit random hex token (32 lowercase hex chars).
    clock.set(base_ms + 1_000);
    let (status, shared1, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=share",
        Some(&alice),
        Some(json!({ "id": id, "shared": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token1 = shared1["deck"]["shareId"].as_str().unwrap().to_string();
    assert_eq!(token1.len(), 32);
    assert!(token1
        .bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));

    // Public share read needs no auth, caches publicly, and exposes no owner fields.
    let (status, pub_body, pub_headers) = call_json(
        &app,
        "GET",
        &format!("/api/marketplace-decks?share={token1}"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(pub_headers[header::CACHE_CONTROL], "public, max-age=60");
    let pub_deck = pub_body["deck"].as_object().unwrap();
    let expected_keys: HashSet<&str> = [
        "id",
        "rev",
        "game",
        "name",
        "format",
        "note",
        "cover",
        "items",
        "shareId",
        "createdAt",
        "updatedAt",
    ]
    .into_iter()
    .collect();
    let actual_keys: HashSet<&str> = pub_deck.keys().map(String::as_str).collect();
    assert_eq!(actual_keys, expected_keys);
    let serialized = pub_body.to_string();
    assert!(!serialized.contains("alice"));
    assert!(!serialized.contains("alice@example.com"));

    // Sharing again while already shared keeps the same token.
    let (status, shared_again, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=share",
        Some(&alice),
        Some(json!({ "id": id, "shared": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(shared_again["deck"]["shareId"], token1);

    // Un-share clears the token; old token gives the same 404 as wrong and malformed tokens.
    clock.set(base_ms + 2_000);
    let (status, unshared, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=share",
        Some(&alice),
        Some(json!({ "id": id, "shared": false })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(unshared["deck"]["shareId"].is_null());

    let (s_old, b_old, _) = call_json(
        &app,
        "GET",
        &format!("/api/marketplace-decks?share={token1}"),
        None,
        None,
    )
    .await;
    let (s_wrong, b_wrong, _) = call_json(
        &app,
        "GET",
        "/api/marketplace-decks?share=00000000000000000000000000000000",
        None,
        None,
    )
    .await;
    let (s_bad, b_bad, _) = call_json(
        &app,
        "GET",
        "/api/marketplace-decks?share=not-a-token",
        None,
        None,
    )
    .await;
    assert_eq!(s_old, StatusCode::NOT_FOUND);
    assert_eq!(s_wrong, StatusCode::NOT_FOUND);
    assert_eq!(s_bad, StatusCode::NOT_FOUND);
    assert_eq!(b_old, b_wrong);
    assert_eq!(b_wrong, b_bad);

    // Sharing again generates a brand new token.
    clock.set(base_ms + 3_000);
    let (status, shared2, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=share",
        Some(&alice),
        Some(json!({ "id": id, "shared": true })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let token2 = shared2["deck"]["shareId"].as_str().unwrap().to_string();
    assert_eq!(token2.len(), 32);
    assert_ne!(token2, token1);

    // Deleting removes the deck; reusing the deleted deck's key makes a new deck again.
    let (status, del_body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=delete",
        Some(&alice),
        Some(json!({ "id": id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(del_body, json!({ "ok": true }));
    assert_eq!(db.doc_count("user_decks"), 0);

    let (status, _, _) = call_json(
        &app,
        "GET",
        &format!("/api/marketplace-decks?id={id}"),
        Some(&alice),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Reusing the deleted deck's key creates a fresh deck (rev 1, no shareId).
    clock.set(base_ms + 4_000);
    let (status, recreated, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(json!({
            "key": "reusable-key",
            "deck": sample_deck("pokemon", "Brand New", vec![])
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(recreated["deck"]["rev"], 1);
    assert_eq!(recreated["deck"]["name"], "Brand New");
    assert!(recreated["deck"]["shareId"].is_null());
}

#[tokio::test]
async fn limits_field_types_and_http_contract() {
    let base_ms = 1_790_000_030_000_i64;
    let (app, db, _) = harness(base_ms);
    let alice = token_for("alice", "alice@example.com");

    // Unsupported methods answer 405 with Allow: GET, POST.
    for method in ["PUT", "DELETE", "OPTIONS"] {
        let (status, _, headers) =
            call_json(&app, method, "/api/marketplace-decks", None, None).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{method}");
        assert_eq!(headers[header::ALLOW], "GET, POST");
        assert_eq!(headers[header::CACHE_CONTROL], "private, no-store");
    }

    // Invalid JSON body answers 400.
    let (status, body, _) = call_raw(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(b"{\"key\":".to_vec()),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "Invalid JSON request body.");

    // Missing and invalid keys.
    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(json!({ "deck": sample_deck("magic", "No Key", vec![]) })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "deck_key_required");

    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(json!({ "key": "bad key!", "deck": sample_deck("magic", "Bad Key", vec![]) })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "deck_key_invalid");

    // Name limits: empty and 61 chars refused, 60 chars accepted.
    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(json!({ "key": "k-name-0", "deck": sample_deck("magic", "   ", vec![]) })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "deck_name_required");

    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(json!({ "key": "k-name-61", "deck": sample_deck("magic", &"a".repeat(61), vec![]) })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "deck_name_too_long");

    // Note limits: 4001 chars refused, 4000 accepted.
    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(json!({
            "key": "k-note-4001",
            "deck": {
                "game": "magic",
                "name": "Note Test",
                "note": "n".repeat(4001),
                "items": []
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "deck_note_too_long");

    // Bad game, format, cover, unknown action.
    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(json!({ "key": "k-game", "deck": sample_deck("not_a_game", "Test", vec![]) })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "deck_game_invalid");

    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(json!({
            "key": "k-fmt",
            "deck": { "game": "magic", "name": "Test", "format": "f".repeat(41), "items": [] }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "deck_format_invalid");

    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(json!({
            "key": "k-cov",
            "deck": { "game": "magic", "name": "Test", "cover": "bad cover!", "items": [] }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "deck_cover_invalid");

    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=bogus",
        Some(&alice),
        Some(json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "unknown_action");

    // Line limits: 401 lines refused.
    let too_many: Vec<Value> = (0..401)
        .map(|i| sample_item(&format!("{}", i + 1), &format!("K-{i}"), 1))
        .collect();
    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(json!({ "key": "k-401", "deck": sample_deck("magic", "Huge", too_many) })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "deck_items_limit");

    // Line-level errors name the line by 1-based position.
    let cases = [
        (
            vec![sample_item("1", "OK", 1), json!("not-an-obj")],
            "deck_item_invalid",
            "line 2",
        ),
        (
            vec![sample_item("1", "OK", 1), sample_item("2", "A", 0)],
            "deck_item_qty_invalid",
            "line 2",
        ),
        (
            vec![sample_item("1", "OK", 1), sample_item("2", "A", 100)],
            "deck_item_qty_invalid",
            "line 2",
        ),
        (
            vec![json!({ "key": "A", "cardId": "1", "section": "main", "qty": "4" })],
            "deck_item_type_invalid",
            "line 1",
        ),
        (
            vec![json!({ "key": "A", "cardId": "abc", "section": "main", "qty": 1 })],
            "deck_item_card_id_invalid",
            "line 1",
        ),
        (
            vec![json!({ "key": "", "cardId": "1", "section": "main", "qty": 1 })],
            "deck_item_key_invalid",
            "line 1",
        ),
        (
            vec![json!({ "key": "A", "cardId": "1", "section": "bad section!", "qty": 1 })],
            "deck_item_section_invalid",
            "line 1",
        ),
    ];
    for (items, expected_code, expected_pos) in cases {
        let (status, body, _) = call_json(
            &app,
            "POST",
            "/api/marketplace-decks?action=save",
            Some(&alice),
            Some(json!({ "key": "k-line", "deck": sample_deck("magic", "Lines", items) })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{expected_code}");
        assert_eq!(body["code"], expected_code);
        assert!(
            body["error"].as_str().unwrap_or("").contains(expected_pos),
            "expected {expected_pos} in {}",
            body["error"]
        );
    }

    // Valid deck at exact max name/note/lines/qty boundaries succeeds.
    let exact_items: Vec<Value> = (0..400)
        .map(|i| {
            sample_item(
                &format!("{}", i + 1),
                &format!("K-{i}"),
                if i == 0 { 99 } else { 1 },
            )
        })
        .collect();
    let (status, ok_boundary, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&alice),
        Some(json!({
            "key": "k-exact",
            "deck": {
                "game": "magic",
                "name": "a".repeat(60),
                "format": "commander",
                "note": "n".repeat(4000),
                "items": exact_items
            }
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{ok_boundary}");

    // Deck cap: seed up to 200 decks for bob, verify 201st is refused with deck_limit.
    let bob = token_for("bob", "bob@example.com");
    for i in 0..200 {
        db.seed_doc(
            &format!("user_decks/seed-{i}"),
            json!({
                "uid": { "stringValue": "bob" },
                "rev": { "integerValue": "1" },
                "game": { "stringValue": "pokemon" },
                "name": { "stringValue": format!("Deck {i}") },
                "format": { "stringValue": "standard" },
                "note": { "stringValue": "" },
                "cover": { "nullValue": null },
                "items": { "arrayValue": {} },
                "shareId": { "nullValue": null },
                "createdAt": { "timestampValue": "2027-01-01T00:00:00.000Z" },
                "updatedAt": { "timestampValue": "2027-01-01T00:00:00.000Z" }
            }),
        );
    }
    let (status, body, _) = call_json(
        &app,
        "POST",
        "/api/marketplace-decks?action=save",
        Some(&bob),
        Some(json!({
            "key": "deck-201",
            "deck": sample_deck("pokemon", "One Too Many", vec![])
        })),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "deck_limit");
}
