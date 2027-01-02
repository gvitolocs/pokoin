//! Scan Connect persistence — native port of the Postgres half of
//! `_scan_store.js`.
//!
//! Every read and write goes to the **writer** pool (a replica would miss the
//! row it was just told about). SQL is transcribed from the reference; rows are
//! returned as `serde_json::Value` in snake_case so [`crate::scan_connect`]
//! view builders can serialize them.

#![allow(clippy::result_large_err)]
use serde_json::{json, Value};
use sqlx::{PgPool, Row};
use time::OffsetDateTime;

use crate::db::DbPools;
use crate::error::{ApiError, ApiResult};
use crate::scan_connect as rules;

fn row_value(row: &sqlx::postgres::PgRow) -> Value {
    crate::db::rows_to_json(std::slice::from_ref(row))
        .into_iter()
        .next()
        .unwrap_or(Value::Null)
}

async fn writer(db: &DbPools) -> ApiResult<PgPool> {
    db.writer()
}

fn window_start(now_ms: i64, window_ms: i64) -> OffsetDateTime {
    let window = window_ms.max(1);
    let start = (now_ms / window) * window;
    OffsetDateTime::from_unix_timestamp_nanos(start as i128 * 1_000_000)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

fn retry_after(limit: rules::Limit, now_ms: i64) -> u64 {
    let window = limit.window_ms.max(1);
    let start = (now_ms / window) * window;
    let remaining = start + window - now_ms;
    ((remaining.max(0) as f64 / 1000.0).ceil() as u64).max(1)
}

fn too_many(limit: rules::Limit, now_ms: i64) -> ApiError {
    let mut error = ApiError::new(429, "Too many attempts. Wait a moment and try again.")
        .with_code("rate_limited");
    error.retry_after_sec = Some(retry_after(limit, now_ms));
    error
}

async fn limit_hits(
    conn: &mut sqlx::PgConnection,
    bucket: &str,
    limit: rules::Limit,
    now_ms: i64,
) -> ApiResult<i64> {
    let row = sqlx::query(
        "select hits from public.scan_rate_limits where bucket = $1 and window_start = $2",
    )
    .bind(bucket)
    .bind(window_start(now_ms, limit.window_ms))
    .fetch_optional(&mut *conn)
    .await?;
    // `hits` is integer: try_get::<i64> read it as 0 and no limit ever tripped.
    Ok(row
        .and_then(|row| pokoin_api_common::pg::number_i64(&row, "hits"))
        .unwrap_or(0))
}

async fn limit_increment(
    conn: &mut sqlx::PgConnection,
    bucket: &str,
    limit: rules::Limit,
    now_ms: i64,
) -> ApiResult<i64> {
    let row = sqlx::query(
        "insert into public.scan_rate_limits (bucket, window_start, hits)
         values ($1, $2, 1)
         on conflict (bucket, window_start) do update set hits = public.scan_rate_limits.hits + 1
         returning hits",
    )
    .bind(bucket)
    .bind(window_start(now_ms, limit.window_ms))
    .fetch_one(&mut *conn)
    .await?;
    Ok(pokoin_api_common::pg::number_i64(&row, "hits").unwrap_or(0))
}

async fn enforce_limit(
    conn: &mut sqlx::PgConnection,
    bucket: &str,
    limit: rules::Limit,
    now_ms: i64,
) -> ApiResult<()> {
    let hits = limit_increment(conn, bucket, limit, now_ms).await?;
    if hits > limit.max {
        return Err(too_many(limit, now_ms));
    }
    Ok(())
}

/// Bucket of a scan Connect limit. Every identity goes through the shared
/// hashed/versioned builder: `scan_rate_limits.bucket` is readable by anything
/// with SELECT on the table, so it must never hold a client IP (or any other
/// raw identity) as text.
fn bucket(scope: &str, identity: &str) -> String {
    pokoin_api_common::limits::rate_limit_bucket(scope, identity)
}

/// Who a pairing claim is limited by: the caller's IP and, when the edge
/// resolved none (`""` / `"unknown"`), the one-time code it is claiming. Keying
/// the missing IP on its own would give every IP-less caller the same bucket, so
/// one flood of anonymous claims would lock the pairing feature out for
/// everyone; a per-code bucket still bounds the guesses against that code.
fn pairing_identity(ip: &str, pin: &str, qr: &str) -> String {
    let ip = ip.trim();
    if !ip.is_empty() && ip != "unknown" {
        return ip.to_string();
    }
    if !pin.is_empty() {
        return format!("pin:{pin}");
    }
    if !qr.is_empty() {
        return format!("qr:{qr}");
    }
    "pair-without-identity".to_string()
}

/// `createPairing` — 20 attempts at a free 4-digit PIN.
pub async fn create_pairing(
    conn: &mut sqlx::PgConnection,
    session_id: &str,
    now: OffsetDateTime,
) -> ApiResult<Value> {
    sqlx::query("delete from public.scan_pairings where session_id = $1::uuid")
        .bind(session_id)
        .execute(&mut *conn)
        .await?;
    let expires_at = now + time::Duration::milliseconds(rules::PAIRING_TTL_MS);
    for _ in 0..20 {
        let pin = rules::random_pin();
        let qr_secret = rules::random_secret(24);
        sqlx::query("delete from public.scan_pairings where pin = $1 and expires_at <= now()")
            .bind(&pin)
            .execute(&mut *conn)
            .await?;
        let inserted = sqlx::query(
            "insert into public.scan_pairings (pin, session_id, qr_secret, expires_at)
             values ($1, $2::uuid, $3, $4)
             on conflict (pin) do nothing
             returning pin, qr_secret, expires_at",
        )
        .bind(&pin)
        .bind(session_id)
        .bind(&qr_secret)
        .bind(expires_at)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(row) = inserted {
            let value = row_value(&row);
            return Ok(json!({
                "pin": value.get("pin").cloned().unwrap_or(json!(pin)),
                "qrSecret": value.get("qr_secret").cloned().unwrap_or(json!(qr_secret)),
                "expiresAt": value.get("expires_at").cloned().unwrap_or(json!(crate::time_util::iso_from_offset(expires_at))),
            }));
        }
    }
    Err(ApiError::unavailable("No free pairing code. Try again.").with_code("pin_exhausted"))
}

/// `pairingForSession`.
pub async fn pairing_for_session(
    conn: &mut sqlx::PgConnection,
    session_id: &str,
) -> ApiResult<Option<Value>> {
    let row = sqlx::query(
        "select pin, qr_secret, expires_at from public.scan_pairings where session_id = $1::uuid and expires_at > now()",
    )
    .bind(session_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|row| {
        let value = row_value(&row);
        json!({
            "pin": value.get("pin"),
            "qrSecret": value.get("qr_secret"),
            "expiresAt": value.get("expires_at"),
        })
    }))
}

/// `endSessionRow`.
pub async fn end_session_row(
    conn: &mut sqlx::PgConnection,
    session_id: &str,
    reason: &str,
) -> ApiResult<Option<Value>> {
    sqlx::query("delete from public.scan_pairings where session_id = $1::uuid")
        .bind(session_id)
        .execute(&mut *conn)
        .await?;
    let row = sqlx::query(
        "update public.scan_sessions
           set status = 'ended', end_reason = $2, ended_at = now(), phone_token_hash = null, version = version + 1
         where id = $1::uuid and status <> 'ended'
         returning *",
    )
    .bind(session_id)
    .bind(reason)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.as_ref().map(row_value))
}

/// `disconnectPhoneRow` — drop the phone credential, keep the session + batch.
pub async fn disconnect_phone_row(
    conn: &mut sqlx::PgConnection,
    session_id: &str,
    now: OffsetDateTime,
) -> ApiResult<Option<Value>> {
    let row = sqlx::query(
        "update public.scan_sessions
           set status = 'waiting', phone_token_hash = null, phone_label = '', phone_connected_at = null,
               phone_last_seen_at = null, last_scan_at = null, last_activity_at = now(), version = version + 1
         where id = $1::uuid and status = 'connected'
         returning *",
    )
    .bind(session_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else { return Ok(None) };
    let value = row_value(&row);
    let _ = create_pairing(conn, session_id, now).await?;
    Ok(Some(value))
}

/// One phone, one live session. Housekeeping is the same as the per-batch rule
/// — a session with no scan for `SCAN_IDLE_MS` loses its phone, an idle one ends
/// — but it runs over every tab of the seller, so a session left behind on
/// another tab is retired instead of keeping the pairing. A connected session
/// wins over a waiting one: that is the one holding the phone's credential.
pub async fn live_session_for_seller(
    conn: &mut sqlx::PgConnection,
    seller_uid: &str,
    now_ms: i64,
    now: OffsetDateTime,
) -> ApiResult<Option<Value>> {
    let rows = sqlx::query(
        "select * from public.scan_sessions
         where seller_uid = $1 and status <> 'ended'
         order by created_at desc
         for update",
    )
    .bind(seller_uid)
    .fetch_all(&mut *conn)
    .await?;
    let mut best: Option<Value> = None;
    let mut retired: Vec<String> = Vec::new();
    for row in rows {
        let value = row_value(&row);
        let id = session_id_of(&value);
        let candidate = if rules::is_scan_idle_expired(&value, now_ms) {
            disconnect_phone_row(conn, &id, now).await?.unwrap_or(value)
        } else if rules::is_idle_expired(&value, now_ms) {
            let _ = end_session_row(conn, &id, "expired").await?;
            continue;
        } else {
            value
        };
        let kept_is_better = best
            .as_ref()
            .is_some_and(|kept| session_rank(kept) >= session_rank(&candidate));
        if kept_is_better {
            retired.push(id);
        } else {
            if let Some(kept) = best.replace(candidate) {
                retired.push(session_id_of(&kept));
            }
        }
    }
    for id in retired {
        let _ = end_session_row(conn, &id, "replaced").await?;
    }
    Ok(best)
}

fn session_id_of(value: &Value) -> String {
    value
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Connected beats waiting: the desk must not drop a phone that is paired.
fn session_rank(value: &Value) -> u8 {
    u8::from(value.get("status").and_then(Value::as_str) == Some("connected"))
}

/// Point a live session at another open batch tab. The phone credential and the
/// pairing stay: the seller keeps scanning without pairing again, and every read
/// that resolves the batch through the session (`heartbeat`, `scan`, defaults)
/// follows the new tab from the next request on.
///
/// `public.scan_sessions` has no `updated_at` — writing one here was the bug
/// that made every tab switch answer a 500 — so the statement is a const the
/// tests below hold to the columns of the live dump.
const RETARGET_SESSION_SQL: &str = "update public.scan_sessions
            set batch_id = $2::uuid,
                version = version + 1,
                last_activity_at = now()
          where id = $1::uuid and status in ('waiting', 'connected')
          returning *";

async fn retarget_session(
    conn: &mut sqlx::PgConnection,
    session_id: &str,
    batch_id: &str,
) -> ApiResult<Option<Value>> {
    let updated = sqlx::query(RETARGET_SESSION_SQL)
        .bind(session_id)
        .bind(batch_id)
        .fetch_optional(&mut *conn)
        .await?;
    Ok(updated.as_ref().map(row_value))
}

/// `startSession` — resume or create the open batch + session (+ pairing).
pub async fn start_session(db: &DbPools, seller_uid: &str, batch_id: &str) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let now = OffsetDateTime::now_utc();
    let now_ms = crate::time_util::now_ms();

    let batch: Option<Value> = if !batch_id.is_empty() {
        if !rules::is_uuid(batch_id) {
            return Err(ApiError::not_found("Batch not found."));
        }
        let row = sqlx::query(
            "select * from public.scan_batches where id = $1::uuid and seller_uid = $2 for update",
        )
        .bind(batch_id)
        .bind(seller_uid)
        .fetch_optional(&mut *tx)
        .await?;
        let value = row.as_ref().map(row_value);
        match value {
            None => return Err(ApiError::not_found("Batch not found.")),
            Some(value) if value.get("status").and_then(Value::as_str) != Some("open") => {
                return Err(ApiError::conflict("This batch is closed.").with_code("batch_closed"));
            }
            other => other,
        }
    } else {
        let row = sqlx::query(
            "select * from public.scan_batches where seller_uid = $1 and status = 'open'
             order by updated_at desc limit 1 for update",
        )
        .bind(seller_uid)
        .fetch_optional(&mut *tx)
        .await?;
        row.as_ref().map(row_value)
    };

    let batch = match batch {
        Some(batch) => batch,
        None => {
            let previous = sqlx::query(
                "select defaults from public.scan_batches
                  where seller_uid = $1 and coalesce(defaults->>'location', '') <> ''
                  order by updated_at desc limit 1",
            )
            .bind(seller_uid)
            .fetch_optional(&mut *tx)
            .await?;
            let last = previous
                .map(|row| row_value(&row))
                .and_then(|value| value.get("defaults").cloned());
            let defaults = match last {
                Some(last) => rules::normalize_defaults(
                    &json!({"location": last.get("location"), "stackSize": last.get("stackSize")}),
                    &rules::default_batch_defaults(),
                ),
                None => rules::default_batch_defaults(),
            };
            let history = rules::append_defaults(&json!([]), &defaults, 1, now_ms, 500);
            let created = sqlx::query(
                "insert into public.scan_batches (seller_uid, defaults, defaults_history)
                 values ($1, $2, $3) returning *",
            )
            .bind(seller_uid)
            .bind(sqlx::types::Json(&defaults))
            .bind(sqlx::types::Json(&history))
            .fetch_one(&mut *tx)
            .await?;
            row_value(&created)
        }
    };

    let target_batch = batch["id"].as_str().unwrap_or_default();
    let mut session = live_session_for_seller(&mut tx, seller_uid, now_ms, now).await?;
    // Resuming a tab the phone is not on yet: retarget the live session instead
    // of creating a second one, or the orphan `waiting` row keeps the pairing and
    // every scan lands in the tab the seller left.
    if let Some(ref row) = session {
        if row
            .get("batch_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            != target_batch
        {
            session = retarget_session(&mut tx, &session_id_of(row), target_batch).await?;
        }
    }
    if session.is_none() {
        enforce_limit(
            &mut tx,
            &bucket("scan-session-start", seller_uid),
            rules::LIMIT_SESSION_START_PER_SELLER,
            now_ms,
        )
        .await?;
        let inserted = sqlx::query(
            "insert into public.scan_sessions (seller_uid, batch_id) values ($1, $2::uuid) returning *",
        )
        .bind(seller_uid)
        .bind(target_batch)
        .fetch_one(&mut *tx)
        .await?;
        session = Some(row_value(&inserted));
    }
    let session = session.expect("session created above");
    let mut pairing = Value::Null;
    if session.get("status").and_then(Value::as_str) == Some("waiting") {
        let session_id = session["id"].as_str().unwrap_or_default();
        pairing = match pairing_for_session(&mut tx, session_id).await? {
            Some(pairing) => pairing,
            None => create_pairing(&mut tx, session_id, now).await?,
        };
    }
    tx.commit().await?;
    Ok(json!({
        "session": rules::session_view(&session, now_ms),
        "batch": rules::batch_view(&batch),
        "pairing": pairing,
        "serverTime": now_ms,
    }))
}

/// `lockSession`.
pub async fn lock_session(
    conn: &mut sqlx::PgConnection,
    seller_uid: &str,
    session_id: &str,
) -> ApiResult<Value> {
    if !rules::is_uuid(session_id) {
        return Err(ApiError::not_found("Session not found."));
    }
    let row = sqlx::query(
        "select * from public.scan_sessions where id = $1::uuid and seller_uid = $2 for update",
    )
    .bind(session_id)
    .bind(seller_uid)
    .fetch_optional(&mut *conn)
    .await?;
    row.as_ref()
        .map(row_value)
        .ok_or_else(|| ApiError::not_found("Session not found."))
}

/// `regeneratePairing`.
pub async fn regenerate_pairing(
    db: &DbPools,
    seller_uid: &str,
    session_id: &str,
) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let now = OffsetDateTime::now_utc();
    let now_ms = crate::time_util::now_ms();
    let session = lock_session(&mut tx, seller_uid, session_id).await?;
    if session.get("status").and_then(Value::as_str) != Some("waiting") {
        return Err(
            ApiError::conflict("A phone is already connected. Disconnect it first.")
                .with_code("not_waiting"),
        );
    }
    if rules::is_idle_expired(&session, now_ms) {
        let _ = end_session_row(&mut tx, session_id, "expired").await?;
        tx.commit().await?;
        return Err(ApiError::new(410, "Session expired.").with_code("session_expired"));
    }
    enforce_limit(
        &mut tx,
        &bucket("scan-pairing-regen", session_id),
        rules::LIMIT_PAIRING_REGEN_PER_SESSION,
        now_ms,
    )
    .await?;
    sqlx::query("update public.scan_sessions set last_activity_at = now() where id = $1::uuid")
        .bind(session_id)
        .execute(&mut *tx)
        .await?;
    let pairing = create_pairing(&mut tx, session_id, now).await?;
    tx.commit().await?;
    Ok(json!({ "pairing": pairing, "serverTime": now_ms }))
}

/// `getSession`.
pub async fn get_session(db: &DbPools, seller_uid: &str, session_id: &str) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let now = OffsetDateTime::now_utc();
    let now_ms = crate::time_util::now_ms();
    let session = lock_session(&mut tx, seller_uid, session_id).await?;
    let mut row = session.clone();
    let mut just_expired = false;
    let mut just_idle_disconnected = false;
    if rules::is_scan_idle_expired(&session, now_ms) {
        row = disconnect_phone_row(&mut tx, session_id, now)
            .await?
            .unwrap_or(session);
        just_idle_disconnected = true;
    } else if rules::is_idle_expired(&session, now_ms) {
        row = end_session_row(&mut tx, session_id, "expired")
            .await?
            .unwrap_or(session);
        just_expired = true;
    }
    let pairing = if row.get("status").and_then(Value::as_str) == Some("waiting") {
        pairing_for_session(&mut tx, row["id"].as_str().unwrap_or_default()).await?
    } else {
        None
    };
    tx.commit().await?;
    let _ = just_expired;
    Ok(json!({
        "session": rules::session_view(&row, now_ms),
        "pairing": pairing,
        "serverTime": now_ms,
        "justIdleDisconnected": just_idle_disconnected,
    }))
}

/// `updateSession` — pause / disconnect / end, then return the fresh session.
pub async fn update_session(
    db: &DbPools,
    seller_uid: &str,
    session_id: &str,
    action: &str,
    reason: &str,
    paused: bool,
) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let now = OffsetDateTime::now_utc();
    let session = lock_session(&mut tx, seller_uid, session_id).await?;
    if session.get("status").and_then(Value::as_str) == Some("ended") {
        tx.commit().await?;
        return get_session(db, seller_uid, session_id).await;
    }
    match action {
        "end" => {
            let clean = if reason == "completed" || reason == "logout" {
                reason
            } else {
                "completed"
            };
            let _ = end_session_row(&mut tx, session_id, clean).await?;
        }
        "disconnect" => {
            sqlx::query(
                "update public.scan_sessions
                   set status = 'waiting', phone_token_hash = null, phone_label = '', phone_connected_at = null,
                       phone_last_seen_at = null, last_scan_at = null, last_activity_at = now(), version = version + 1
                 where id = $1::uuid",
            )
            .bind(session_id)
            .execute(&mut *tx)
            .await?;
            let _ = create_pairing(&mut tx, session_id, now).await?;
        }
        "pause" => {
            sqlx::query(
                "update public.scan_sessions set paused = $2, last_activity_at = now(), version = version + 1
                 where id = $1::uuid",
            )
            .bind(session_id)
            .bind(paused)
            .execute(&mut *tx)
            .await?;
        }
        _ => return Err(ApiError::bad_request("Unknown session action.")),
    }
    tx.commit().await?;
    get_session(db, seller_uid, session_id).await
}

async fn session_for_token(
    conn: &mut sqlx::PgConnection,
    token: &str,
    lock: bool,
) -> ApiResult<Option<Value>> {
    if token.len() < 30 || token.len() > 64 {
        return Ok(None);
    }
    let sql = format!(
        "select s.*, b.status as batch_status, b.defaults as batch_defaults, b.defaults_version as batch_defaults_version
         from public.scan_sessions s join public.scan_batches b on b.id = s.batch_id
         where s.phone_token_hash = $1 {}",
        if lock { "for update of s" } else { "" }
    );
    let row = sqlx::query(&sql)
        .bind(rules::sha256(token))
        .fetch_optional(&mut *conn)
        .await?;
    Ok(row.as_ref().map(row_value))
}

fn session_gone(idle: bool) -> ApiError {
    if idle {
        ApiError::new(
            401,
            "Session expired after 10 minutes without a scan. Pair again.",
        )
        .with_code("session_idle")
    } else {
        ApiError::new(401, "This scanner is no longer connected.").with_code("session_ended")
    }
}

/// The candidate pairing with its session, locked but **not** consumed: the
/// session gates run on the row it returns, and only a claim that passes them
/// deletes the pairing by id. Reads through the open batch, newest pairing first,
/// so an expired sibling row for the same PIN cannot eat a live claim.
const CLAIM_PAIRING_SQL: &str = "select p.id::text as pairing_id, s.*
                                   from public.scan_pairings p
                                   join public.scan_sessions s on s.id = p.session_id
                                   join public.scan_batches b on b.id = s.batch_id and b.status = 'open'
                                  where p.expires_at > now()
                                    and (
                                      ($1 <> '' and $2 <> '' and p.pin = $1 and p.qr_secret = $2)
                                      or ($1 <> '' and $2 = '' and p.pin = $1)
                                      or ($1 = '' and $2 <> '' and p.qr_secret = $2)
                                    )
                                  order by p.created_at desc
                                  limit 1
                                  for update of s, p";

/// Consumes the one pairing row a validated claim matched.
const CONSUME_PAIRING_SQL: &str = "delete from public.scan_pairings where id = $1::uuid";

/// `claimPairing` — phone claims PIN/QR and receives a phone token.
pub async fn claim_pairing(
    db: &DbPools,
    pin: &str,
    qr: &str,
    ip: &str,
    user_agent: &str,
    device: &str,
) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let now_ms = crate::time_util::now_ms();
    let code = if rules::is_pin(pin) {
        pin.to_string()
    } else {
        String::new()
    };
    let secret = if qr.len() >= 20
        && qr.len() <= 64
        && qr
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        qr.to_string()
    } else {
        String::new()
    };

    // Pairing buckets hold no raw IP: the identity is hashed by the shared
    // builder, which also folds IPv6 to its /64 so a guesser gets no fresh
    // budget per address.
    let pair_identity = pairing_identity(ip, &code, &secret);
    let ip_bucket = bucket("scan-pair-fail-ip", &pair_identity);
    let global_bucket = bucket("scan-pair-fail-global", "all");
    let try_bucket = bucket("scan-pair-try-ip", &pair_identity);
    if limit_hits(
        &mut tx,
        &global_bucket,
        rules::LIMIT_PAIR_FAIL_GLOBAL,
        now_ms,
    )
    .await?
        >= rules::LIMIT_PAIR_FAIL_GLOBAL.max
    {
        return Err(too_many(rules::LIMIT_PAIR_FAIL_GLOBAL, now_ms));
    }
    if limit_hits(&mut tx, &ip_bucket, rules::LIMIT_PAIR_FAIL_PER_IP, now_ms).await?
        >= rules::LIMIT_PAIR_FAIL_PER_IP.max
    {
        return Err(too_many(rules::LIMIT_PAIR_FAIL_PER_IP, now_ms));
    }
    let tries = limit_increment(&mut tx, &try_bucket, rules::LIMIT_PAIR_TRY_PER_IP, now_ms).await?;
    if tries > rules::LIMIT_PAIR_TRY_PER_IP.max {
        return Err(too_many(rules::LIMIT_PAIR_TRY_PER_IP, now_ms));
    }

    let mut session: Option<Value> = None;
    let mut claimed_pairing: Option<String> = None;
    if !code.is_empty() || !secret.is_empty() {
        let row = sqlx::query(CLAIM_PAIRING_SQL)
            .bind(&code)
            .bind(&secret)
            .fetch_optional(&mut *tx)
            .await?;
        if let Some(row) = row {
            let value = row_value(&row);
            let ok = value.get("status").and_then(Value::as_str) == Some("waiting")
                && !rules::is_idle_expired(&value, now_ms);
            if ok {
                claimed_pairing = value
                    .get("pairing_id")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                session = Some(value);
            }
        }
    }

    let Some(session) = session else {
        limit_increment(&mut tx, &ip_bucket, rules::LIMIT_PAIR_FAIL_PER_IP, now_ms).await?;
        limit_increment(
            &mut tx,
            &global_bucket,
            rules::LIMIT_PAIR_FAIL_GLOBAL,
            now_ms,
        )
        .await?;
        tx.commit().await?;
        return Err(ApiError::bad_request("Code not valid or expired.").with_code("invalid_code"));
    };

    // Consume the code now that the claim is proven, and by id so a sibling
    // pairing for the same PIN stays available to its own session.
    if let Some(pairing_id) = &claimed_pairing {
        sqlx::query(CONSUME_PAIRING_SQL)
            .bind(pairing_id)
            .execute(&mut *tx)
            .await?;
    }

    let phone_token = rules::random_secret(32);
    let label = rules::device_label(user_agent, device);
    let session_id = session["id"].as_str().unwrap_or_default().to_string();
    let updated = sqlx::query(
        "update public.scan_sessions
           set status = 'connected', phone_token_hash = $2, phone_label = $3, phone_connected_at = now(),
               phone_last_seen_at = now(), last_scan_at = null, last_activity_at = now(), version = version + 1
         where id = $1::uuid returning *",
    )
    .bind(&session_id)
    .bind(rules::sha256(&phone_token))
    .bind(&label)
    .fetch_one(&mut *tx)
    .await?;
    let updated = row_value(&updated);
    let batch_id = updated["batch_id"].as_str().unwrap_or_default().to_string();
    let batch_row = sqlx::query(
        "select defaults, defaults_version,
                (select count(*) from public.scan_items where batch_id = $1::uuid and status = 'active') as active_cards
           from public.scan_batches where id = $1::uuid and seller_uid = $2",
    )
    .bind(&batch_id)
    .bind(updated["seller_uid"].as_str().unwrap_or_default())
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;

    let batch_value = batch_row.map(|row| row_value(&row)).unwrap_or(Value::Null);
    let defaults = batch_value
        .get("defaults")
        .cloned()
        .unwrap_or_else(rules::default_batch_defaults);
    let normalized = rules::normalize_defaults(&defaults, &rules::default_batch_defaults());
    let game = normalized
        .get("game")
        .and_then(Value::as_str)
        .unwrap_or("pokemon")
        .to_string();
    Ok(json!({
        "phoneToken": phone_token,
        "sessionId": updated["id"],
        "serverTime": now_ms,
        "label": "Pokoin Dashboard",
        "defaultsLabel": rules::defaults_label(&defaults),
        "game": game,
        "scanCatalog": rules::scan_phone_catalog(&game),
        "defaults": normalized,
        "defaultsVersion": rules::row_i64(&batch_value, "defaults_version").unwrap_or(1),
        "activeCards": rules::row_i64(&batch_value, "active_cards").unwrap_or(0),
    }))
}

/// `heartbeat`.
pub async fn heartbeat(db: &DbPools, token: &str) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let now = OffsetDateTime::now_utc();
    let now_ms = crate::time_util::now_ms();
    let Some(session) = session_for_token(&mut tx, token, true).await? else {
        tx.commit().await?;
        return Err(session_gone(false));
    };
    if rules::is_scan_idle_expired(&session, now_ms) {
        let _ =
            disconnect_phone_row(&mut tx, session["id"].as_str().unwrap_or_default(), now).await?;
        tx.commit().await?;
        return Err(session_gone(true));
    }
    if rules::is_idle_expired(&session, now_ms) {
        let _ = end_session_row(
            &mut tx,
            session["id"].as_str().unwrap_or_default(),
            "expired",
        )
        .await?;
        tx.commit().await?;
        return Err(session_gone(false));
    }
    let last_seen = session
        .get("phone_last_seen_at")
        .and_then(Value::as_str)
        .and_then(crate::time_util::ms_from_iso)
        .unwrap_or(0);
    let was_lost = last_seen == 0 || now_ms - last_seen >= rules::PHONE_LOST_MS;
    sqlx::query("update public.scan_sessions set phone_last_seen_at = now() where id = $1::uuid")
        .bind(session["id"].as_str().unwrap_or_default())
        .execute(&mut *tx)
        .await?;
    let active_cards = sqlx::query(
        "select count(*) as active_cards from public.scan_items where batch_id = $1::uuid and status = 'active'",
    )
    .bind(session["batch_id"].as_str().unwrap_or_default())
    .fetch_optional(&mut *tx)
    .await?
    .as_ref()
    .and_then(|row| rules::row_i64(&row_value(row), "active_cards"))
    .unwrap_or(0);
    tx.commit().await?;
    let batch_defaults = session
        .get("batch_defaults")
        .cloned()
        .unwrap_or_else(rules::default_batch_defaults);
    let normalized = rules::normalize_defaults(&batch_defaults, &rules::default_batch_defaults());
    let game = normalized
        .get("game")
        .and_then(Value::as_str)
        .unwrap_or("pokemon")
        .to_string();
    Ok(json!({
        "sessionId": session["id"],
        "batchId": session["batch_id"],
        "status": session["status"],
        "paused": session.get("paused") == Some(&Value::Bool(true)),
        "serverTime": now_ms,
        "defaultsLabel": rules::defaults_label(&batch_defaults),
        "game": game,
        "scanCatalog": rules::scan_phone_catalog(&game),
        "received": session.get("phone_scans").and_then(Value::as_i64).unwrap_or(0),
        "wasLost": was_lost,
        "defaults": normalized,
        "defaultsVersion": rules::row_i64(&session, "batch_defaults_version").unwrap_or(1),
        "activeCards": active_cards,
    }))
}

/// `leave`.
pub async fn leave(db: &DbPools, token: &str) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let now = OffsetDateTime::now_utc();
    let Some(session) = session_for_token(&mut tx, token, true).await? else {
        tx.commit().await?;
        return Ok(json!({ "ok": true }));
    };
    let session_id = session["id"].as_str().unwrap_or_default().to_string();
    sqlx::query(
        "update public.scan_sessions
           set status = 'waiting', phone_token_hash = null, phone_label = '', phone_connected_at = null,
               phone_last_seen_at = null, last_scan_at = null, version = version + 1
         where id = $1::uuid",
    )
    .bind(&session_id)
    .execute(&mut *tx)
    .await?;
    let _ = create_pairing(&mut tx, &session_id, now).await?;
    tx.commit().await?;
    Ok(json!({ "ok": true }))
}

/// `readBatchSnapshot` style: batch row + its items ordered by seq.
pub async fn read_batch_snapshot(
    db: &DbPools,
    seller_uid: &str,
    batch_id: &str,
) -> ApiResult<Value> {
    if !rules::is_uuid(batch_id) {
        return Err(ApiError::not_found("Batch not found."));
    }
    let pool = writer(db).await?;
    let batch =
        sqlx::query("select * from public.scan_batches where id = $1::uuid and seller_uid = $2")
            .bind(batch_id)
            .bind(seller_uid)
            .fetch_optional(&pool)
            .await?
            .map(|row| row_value(&row))
            .ok_or_else(|| ApiError::not_found("Batch not found."))?;
    let items = sqlx::query(&format!("select {ITEM_COLUMNS} from public.scan_items where batch_id = $1::uuid order by seq asc limit 10000"))
        .bind(batch_id)
        .fetch_all(&pool)
        .await?;
    let items: Vec<Value> = items
        .iter()
        .map(|row| rules::item_view(&row_value(row)))
        .collect();
    let now_ms = crate::time_util::now_ms();
    let session = latest_session(db, batch_id)
        .await?
        .map(|row| rules::session_view(&row, now_ms))
        .unwrap_or(Value::Null);
    Ok(json!({
        "batch": rules::batch_view(&batch),
        "items": items,
        "session": session,
        "serverTime": now_ms,
        "cursor": rules::row_i64(&batch, "item_seq").unwrap_or(0),
    }))
}

/// `batchForStream`: the seller's batch row, without its items.
pub async fn batch_for_stream(db: &DbPools, seller_uid: &str, batch_id: &str) -> ApiResult<Value> {
    if !rules::is_uuid(batch_id) {
        return Err(ApiError::not_found("Batch not found."));
    }
    let pool = writer(db).await?;
    sqlx::query("select * from public.scan_batches where id = $1::uuid and seller_uid = $2")
        .bind(batch_id)
        .bind(seller_uid)
        .fetch_optional(&pool)
        .await?
        .map(|row| row_value(&row))
        .ok_or_else(|| ApiError::not_found("Batch not found."))
}

/// Items changed after `cursor` (stream replay).
pub async fn items_after(
    db: &DbPools,
    batch_id: &str,
    cursor: i64,
    limit: i64,
) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let rows = sqlx::query(&format!(
        "select {ITEM_COLUMNS} from public.scan_items where batch_id = $1::uuid and seq > $2 order by seq asc limit $3",
    ))
    .bind(batch_id)
    .bind(cursor)
    .bind(limit.clamp(1, 500))
    .fetch_all(&pool)
    .await?;
    Ok(Value::Array(
        rows.iter()
            .map(|row| rules::item_view(&row_value(row)))
            .collect(),
    ))
}

/// `latestSession` for a batch (stream header). A live session wins over an
/// older ended one: a tab the phone was retargeted to keeps the session it was
/// born with on another tab, so ordering by `created_at` alone would report a
/// dead session for the tab that is actually being scanned into.
pub async fn latest_session(db: &DbPools, batch_id: &str) -> ApiResult<Option<Value>> {
    let pool = writer(db).await?;
    let row = sqlx::query(
        "select * from public.scan_sessions where batch_id = $1::uuid
         order by (status = 'ended') asc, created_at desc limit 1",
    )
    .bind(batch_id)
    .fetch_optional(&pool)
    .await?;
    Ok(row.as_ref().map(row_value))
}

/// `listOpenBatches` — includes active row/card counts for multi-batch scan tabs.
pub async fn list_open_batches(db: &DbPools, seller_uid: &str) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let rows = sqlx::query(
        "select b.*,
                coalesce(c.active_count, 0)::bigint as active_count,
                coalesce(c.card_count, 0)::bigint as card_count
           from public.scan_batches b
           left join (
             select batch_id, count(*)::bigint as active_count, coalesce(sum(quantity), 0)::bigint as card_count
               from public.scan_items
              where seller_uid = $1 and status = 'active'
              group by batch_id
           ) c on c.batch_id = b.id
          where b.seller_uid = $1 and b.status = 'open'
          order by b.created_at asc
          limit 20",
    )
    .bind(seller_uid)
    .fetch_all(&pool)
    .await?;
    Ok(Value::Array(
        rows.iter()
            .map(|row| rules::batch_view(&row_value(row)))
            .collect(),
    ))
}

/// How many scan tabs one seller may hold open at once.
const MAX_OPEN_BATCHES: i64 = 20;

/// The per-seller lock that makes the open-tab cap and its insert one step
/// (S-P2-5). Keyed by the seller's uid, so one seller never queues behind
/// another's.
const CREATE_BATCH_LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtext('scan_batch_create:' || $1))";

/// Create a fresh open scan batch ("+ New tab").
pub async fn create_batch(
    db: &DbPools,
    seller_uid: &str,
    title: &str,
    defaults: &Value,
) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let clean_title = rules::clean_scan_text(title, 60);
    let normalized = rules::normalize_defaults(defaults, &rules::default_batch_defaults());
    let now_ms = crate::time_util::now_ms();
    let mut tx = pool.begin().await?;
    // The cap and the insert are one step under a per-seller advisory lock: two
    // tabs opened together used to both count 19 and both land, so the cap only
    // held for one seller at a time by luck. The key is the seller's own uid, so
    // one seller never queues behind another's.
    sqlx::query(CREATE_BATCH_LOCK_SQL)
        .bind(seller_uid)
        .execute(&mut *tx)
        .await?;
    let open_count: i64 = sqlx::query_scalar(
        "select count(*) from public.scan_batches where seller_uid = $1 and status = 'open'",
    )
    .bind(seller_uid)
    .fetch_one(&mut *tx)
    .await?;
    if open_count >= MAX_OPEN_BATCHES {
        return Err(ApiError::conflict(format!(
            "You already have {MAX_OPEN_BATCHES} open scan tabs. Close or submit one first."
        ))
        .with_code("too_many_tabs"));
    }
    let row = sqlx::query(
        "insert into public.scan_batches (seller_uid, status, title, defaults, defaults_version, defaults_history)
         values ($1, 'open', $2, $3::jsonb, 1, jsonb_build_array(jsonb_build_object('version', 1, 'defaults', $3::jsonb, 'changedAt', $4)))
         returning *",
    )
    .bind(seller_uid)
    .bind(&clean_title)
    .bind(&normalized)
    .bind(now_ms)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    let mut val = row_value(&row);
    if let Some(obj) = val.as_object_mut() {
        obj.insert("active_count".into(), json!(0));
        obj.insert("card_count".into(), json!(0));
    }
    Ok(json!({ "ok": true, "batch": rules::batch_view(&val) }))
}

/// Rename an open scan batch tab.
pub async fn rename_batch(
    db: &DbPools,
    seller_uid: &str,
    batch_id: &str,
    title: &str,
) -> ApiResult<Value> {
    if !rules::is_uuid(batch_id) {
        return Err(ApiError::bad_request("Valid batchId is required."));
    }
    let clean_title = rules::clean_scan_text(title, 60);
    let pool = writer(db).await?;
    let row = sqlx::query(
        "update public.scan_batches
            set title = $3, updated_at = now()
          where id = $1::uuid and seller_uid = $2 and status = 'open'
          returning *",
    )
    .bind(batch_id)
    .bind(seller_uid)
    .bind(&clean_title)
    .fetch_optional(&pool)
    .await?;
    let Some(row) = row else {
        return Err(ApiError::not_found("Scan tab not found."));
    };
    Ok(json!({ "ok": true, "batch": rules::batch_view(&row_value(&row)) }))
}

/// Retarget an active phone scan session to a different open batch tab so
/// switching tabs automatically routes subsequent phone scans to the active tab.
pub async fn switch_session_batch(
    db: &DbPools,
    seller_uid: &str,
    session_id: &str,
    batch_id: &str,
) -> ApiResult<Value> {
    if !rules::is_uuid(session_id) || !rules::is_uuid(batch_id) {
        return Err(ApiError::bad_request(
            "Valid sessionId and batchId are required.",
        ));
    }
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let batch = lock_batch(&mut tx, seller_uid, batch_id, false).await?;
    if batch.get("status").and_then(Value::as_str) != Some("open") {
        return Err(ApiError::conflict("Target scan tab is not open.").with_code("batch_closed"));
    }
    // Ownership first, so an id that is not the seller's is a 404 and not a
    // silent no-op; the retarget itself only touches a live session.
    let session = lock_session(&mut tx, seller_uid, session_id).await?;
    let updated = if session.get("status").and_then(Value::as_str) == Some("ended") {
        None
    } else {
        retarget_session(&mut tx, session_id, batch_id).await?
    };
    let Some(updated) = updated else {
        return Err(ApiError::conflict("Session is no longer active.").with_code("session_ended"));
    };
    let pairing = pairing_for_session(&mut tx, session_id).await?;
    tx.commit().await?;
    let now = crate::time_util::now_ms();
    Ok(json!({
        "ok": true,
        "session": rules::session_view(&updated, now),
        "batch": rules::batch_view(&batch),
        "pairing": pairing,
        "serverTime": now,
    }))
}

/// `readImage` — raw scan JPEG for a batch item owned by the seller.
pub async fn read_image(
    db: &DbPools,
    seller_uid: &str,
    item_id: &str,
) -> ApiResult<Option<Vec<u8>>> {
    if !rules::is_uuid(item_id) {
        return Ok(None);
    }
    let pool = writer(db).await?;
    let row =
        sqlx::query("select image from public.scan_items where id = $1::uuid and seller_uid = $2")
            .bind(item_id)
            .bind(seller_uid)
            .fetch_optional(&pool)
            .await?;
    Ok(row.and_then(|row| row.try_get::<Option<Vec<u8>>, _>("image").ok().flatten()))
}

/// `bumpBatch` — item_seq / item_position counters.
pub async fn bump_batch(
    conn: &mut sqlx::PgConnection,
    batch_id: &str,
    positions: i64,
) -> ApiResult<(i64, i64)> {
    let row = sqlx::query(
        "update public.scan_batches
           set item_seq = item_seq + 1, item_position = item_position + $2, updated_at = now()
         where id = $1::uuid
         returning item_seq, item_position",
    )
    .bind(batch_id)
    .bind(positions)
    .fetch_one(&mut *conn)
    .await?;
    Ok((
        pokoin_api_common::pg::number_i64(&row, "item_seq").unwrap_or(0),
        pokoin_api_common::pg::number_i64(&row, "item_position").unwrap_or(0),
    ))
}

/// `purgeExpired` — old pairings/rate-limit windows.
pub async fn purge_expired(db: &DbPools) -> ApiResult<()> {
    let pool = writer(db).await?;
    sqlx::query("delete from public.scan_pairings where expires_at < now() - interval '5 minutes'")
        .execute(&pool)
        .await?;
    sqlx::query(
        "delete from public.scan_rate_limits where window_start < now() - interval '1 hour'",
    )
    .execute(&pool)
    .await?;
    Ok(())
}

/// `_scan_store.js` ITEM_COLUMNS — the returning list shared by ingest/merge.
pub const ITEM_COLUMNS: &str = "id, batch_id, seller_uid, scan_event_id, session_id, client_sequence, captured_at, received_at, \
recognition_state, recognition, defaults_version, defaults_snapshot, (image is not null) as has_image, timings, seq, position, \
status, merged_into, reviewed, card_id, card_name, set_name, collector_number, image_url, nationality, condition, language, \
foil_state, first_edition, signed, altered, graded, grading_company, grade, certification_id, location, quantity, price_pkn, \
price_suggested, seller_comment, photo_urls, pricing, listing_id, updated_at";

const ITEM_COLUMNS_I: &str = "i.id, i.batch_id, i.seller_uid, i.scan_event_id, i.session_id, i.client_sequence, i.captured_at, i.received_at, \
i.recognition_state, i.recognition, i.defaults_version, i.defaults_snapshot, (i.image is not null) as has_image, i.timings, i.seq, i.position, \
i.status, i.merged_into, i.reviewed, i.card_id, i.card_name, i.set_name, i.collector_number, i.image_url, i.nationality, i.condition, i.language, \
i.foil_state, i.first_edition, i.signed, i.altered, i.graded, i.grading_company, i.grade, i.certification_id, i.location, i.quantity, i.price_pkn, \
i.price_suggested, i.seller_comment, i.photo_urls, i.pricing, i.listing_id, i.updated_at";

const MAX_BATCH_ROWS: i64 = 10_000;

fn ms_to_time(ms: i64) -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp_nanos(ms as i128 * 1_000_000)
        .unwrap_or(OffsetDateTime::UNIX_EPOCH)
}

/// `lookupCardsFromCatalog` — candidate metadata for the recognition hits.
async fn query_satellite_catalog(
    db: &DbPools,
    sat_game: &str,
    sat_ids: &[i64],
    map: &mut std::collections::HashMap<String, Value>,
) {
    if sat_ids.is_empty() || sat_game.is_empty() || sat_game == "pokemon" {
        return;
    }
    let sp = [json!(sat_ids)];
    if let Ok(sat_rows) = db
        .query(
            sat_game,
            "select card_id::text as card_id,
                    coalesce(nullif(name, ''), '') as name,
                    coalesce(nullif(set_name, ''), nullif(expansion_name, ''), '') as set_name,
                    coalesce(nullif(card_number, ''), '') as number,
                    coalesce(nullif(cdn_image_url, ''), nullif(preview_image_url, ''), nullif(image_url, ''), '') as image_url
             from public.marketplace_search_candidates
             where card_id = any($1::bigint[])",
            &sp,
        )
        .await
    {
        for sr in sat_rows {
            let key = sr
                .get("card_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if key.is_empty() {
                continue;
            }
            map.insert(
                key,
                json!({
                    "name": sr.get("name").cloned().unwrap_or(json!("")),
                    "setName": sr.get("set_name").cloned().unwrap_or(json!("")),
                    "number": sr.get("number").cloned().unwrap_or(json!("")),
                    "imageUrl": sr.get("image_url").cloned().unwrap_or(json!("")),
                    "nationality": "",
                    "game": sat_game,
                }),
            );
        }
    }
}

pub async fn lookup_cards_from_catalog(
    db: &DbPools,
    card_ids: &[String],
) -> ApiResult<std::collections::HashMap<String, Value>> {
    lookup_cards_from_catalog_for_game(db, card_ids, None).await
}

pub async fn lookup_cards_from_catalog_for_game(
    db: &DbPools,
    card_ids: &[String],
    preferred_game: Option<&str>,
) -> ApiResult<std::collections::HashMap<String, Value>> {
    let mut ids: Vec<i64> = Vec::new();
    for id in card_ids {
        let clean = rules::clean_card_id(id);
        if clean.is_empty() {
            continue;
        }
        if let Ok(number) = clean.parse::<i64>() {
            if !ids.contains(&number) {
                ids.push(number);
            }
        }
    }
    let mut map = std::collections::HashMap::new();
    if ids.is_empty() {
        return Ok(map);
    }
    let preferred = preferred_game
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .map(crate::db::normalize_game);
    // When the caller names a non-Pokemon TCG (e.g. Riftbound, Weiss Schwarz,
    // Magic), query that game's catalog FIRST so numeric card_ids never collide
    // with Pokemon and Cardmarket-only or unlisted cards resolve immediately.
    if let Some(ref sat) = preferred {
        if sat != "pokemon" {
            query_satellite_catalog(db, sat, &ids, &mut map).await;
            if ids.iter().all(|id| map.contains_key(&id.to_string())) {
                return Ok(map);
            }
        }
    }
    let remaining_for_pokemon: Vec<i64> = ids
        .iter()
        .copied()
        .filter(|id| !map.contains_key(&id.to_string()))
        .collect();
    if !remaining_for_pokemon.is_empty() {
        let pool = writer(db).await?;
        let rows = sqlx::query(
            "select v.card_id::text as card_id, v.name, v.expansion_name, v.expansion_number,
                    coalesce(nullif(v.cdn_image_url, ''), nullif(v.image_url, ''), '') as image_url,
                    coalesce(e.nationality, '') as nationality
             from public.marketplace_card_versions v
             left join public.pokoin_pokemon_expansions e on lower(e.name) = lower(v.expansion_name)
             where v.card_id = any($1::bigint[])",
        )
        .bind(&remaining_for_pokemon)
        .fetch_all(&pool)
        .await?;
        for row in rows {
            let value = row_value(&row);
            let key = value
                .get("card_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            map.insert(
                key,
                json!({
                    "name": value.get("name").cloned().unwrap_or(json!("")),
                    "setName": value.get("expansion_name").cloned().unwrap_or(json!("")),
                    "number": value.get("expansion_number").cloned().unwrap_or(json!("")),
                    "imageUrl": value.get("image_url").cloned().unwrap_or(json!("")),
                    "nationality": value.get("nationality").and_then(Value::as_str).unwrap_or("").to_lowercase(),
                    "game": "pokemon",
                }),
            );
        }
    }
    let missing: Vec<i64> = ids
        .iter()
        .copied()
        .filter(|id| !map.contains_key(&id.to_string()))
        .collect();
    if !missing.is_empty() {
        let p = [json!(missing)];
        let mut by_game: std::collections::HashMap<String, Vec<i64>> =
            std::collections::HashMap::new();
        if let Ok(game_rows) = db
            .query(
                "pokemon",
                "select distinct card_id, game from public.cardtrader_facet_prices where card_id = any($1::bigint[])",
                &p,
            )
            .await
        {
            for gr in game_rows {
                let cid = gr
                    .get("card_id")
                    .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
                let g = gr
                    .get("game")
                    .and_then(Value::as_str)
                    .map(crate::db::normalize_game)
                    .unwrap_or_default();
                if let (Some(cid), true) = (cid, !g.is_empty() && g != "pokemon") {
                    by_game.entry(g).or_default().push(cid);
                }
            }
        }
        for (sat_game, sat_ids) in by_game {
            query_satellite_catalog(db, &sat_game, &sat_ids, &mut map).await;
        }
        // Final fallback for Cardmarket-only or unpriced satellite cards when no
        // game hint was provided (e.g. phone scan or legacy client).
        let still_missing: Vec<i64> = ids
            .iter()
            .copied()
            .filter(|id| !map.contains_key(&id.to_string()))
            .collect();
        if !still_missing.is_empty() && still_missing.len() <= 20 {
            for (sat_game, _, _) in crate::db::INGEST_GAMES {
                let rem: Vec<i64> = still_missing
                    .iter()
                    .copied()
                    .filter(|id| !map.contains_key(&id.to_string()))
                    .collect();
                if rem.is_empty() {
                    break;
                }
                if preferred.as_deref() == Some(sat_game) {
                    continue;
                }
                query_satellite_catalog(db, sat_game, &rem, &mut map).await;
            }
        }
    }
    Ok(map)
}

/// `ingestScan` — phone scan event → one `scan_items` row (merge-aware).
///
/// The printing-choice layer (`resolvePrintings`) is not ported yet, so the
/// reference's `printingRows.length ? … : null` fallback path is used: one
/// printing per artwork, exactly like the pre-printing-choice rule.
pub async fn ingest_scan(db: &DbPools, token: &str, body: &Value) -> ApiResult<Value> {
    let received_at_ms = crate::time_util::now_ms();
    let event = rules::parse_scan_event(body)?;
    let recognition = rules::classify_recognition(&event.hits);
    let candidate_ids: Vec<String> = recognition
        .get("candidates")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    row.get("cardId")
                        .and_then(Value::as_str)
                        .map(|s| s.to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    let meta = lookup_cards_from_catalog(db, &candidate_ids)
        .await
        .unwrap_or_default();
    let candidates: Vec<Value> = recognition
        .get("candidates")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|candidate| {
            let card_id = candidate
                .get("cardId")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let mut merged = candidate.clone();
            if let Some(extra) = meta.get(&card_id) {
                merged["name"] = extra.get("name").cloned().unwrap_or(merged["name"].clone());
                merged["setName"] = extra.get("setName").cloned().unwrap_or(json!(""));
                merged["number"] = extra.get("number").cloned().unwrap_or(json!(""));
                merged["imageUrl"] = extra.get("imageUrl").cloned().unwrap_or(json!(""));
                merged["nationality"] = extra.get("nationality").cloned().unwrap_or(json!(""));
            } else {
                merged["setName"] = json!("");
                merged["number"] = json!("");
                merged["imageUrl"] = json!("");
                merged["nationality"] = json!("");
            }
            merged
        })
        .collect();

    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;

    let Some((session, batch)) = lock_phone_session(&mut tx, token).await? else {
        tx.commit().await?;
        return Err(session_gone(false));
    };

    let prior = sqlx::query(
        "select id, seller_uid, status, merged_into from public.scan_items where scan_event_id = $1::uuid",
    )
    .bind(&event.scan_event_id)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(prior) = prior {
        let prior = row_value(&prior);
        let prior_seller = prior
            .get("seller_uid")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let session_seller = session
            .get("seller_uid")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if prior_seller != session_seller {
            return Err(ApiError::conflict("Scan id already used.").with_code("scan_id_conflict"));
        }
        tx.commit().await?;
        return Ok(json!({
            "duplicate": true,
            "itemId": prior.get("id"),
            "merged": prior.get("status").and_then(Value::as_str) == Some("merged"),
            "serverTime": received_at_ms,
        }));
    }

    let connected_at_ms = session
        .get("phone_connected_at")
        .and_then(Value::as_str)
        .and_then(crate::time_util::ms_from_iso)
        .unwrap_or(0);
    let captured_ms = rules::captured_at_server(
        event.captured_at,
        event.clock_offset_ms,
        received_at_ms,
        if connected_at_ms > 0 {
            connected_at_ms - 5_000
        } else {
            0
        },
    );
    let activity_ms = rules::scan_idle_activity_ms(&session);
    let expiry_ms = match activity_ms {
        Some(activity) => activity + rules::SCAN_IDLE_MS,
        None => {
            session
                .get("last_activity_at")
                .and_then(Value::as_str)
                .and_then(crate::time_util::ms_from_iso)
                .unwrap_or(received_at_ms)
                + rules::SESSION_IDLE_MS
        }
    };
    let in_grace =
        captured_ms <= expiry_ms && received_at_ms - expiry_ms <= rules::EXPIRY_UPLOAD_GRACE_MS;
    match session.get("status").and_then(Value::as_str) {
        Some("ended") => {
            if session.get("end_reason").and_then(Value::as_str) != Some("expired") || !in_grace {
                tx.commit().await?;
                return Err(session_gone(false));
            }
        }
        Some("connected") => {
            if received_at_ms >= expiry_ms && !in_grace {
                let _ = disconnect_phone_row(
                    &mut tx,
                    session["id"].as_str().unwrap_or_default(),
                    ms_to_time(received_at_ms),
                )
                .await?;
                tx.commit().await?;
                return Err(session_gone(true));
            }
        }
        _ => {
            tx.commit().await?;
            return Err(session_gone(false));
        }
    }
    if session.get("paused") == Some(&Value::Bool(true)) {
        return Err(ApiError::conflict("Scanning is paused on the dashboard.").with_code("paused"));
    }
    let scan_bucket = bucket("scan-ingest", session["id"].as_str().unwrap_or_default());
    if limit_hits(
        &mut tx,
        &scan_bucket,
        rules::LIMIT_SCAN_PER_SESSION,
        received_at_ms,
    )
    .await?
        >= rules::LIMIT_SCAN_PER_SESSION.max
    {
        tx.commit().await?;
        return Err(too_many(rules::LIMIT_SCAN_PER_SESSION, received_at_ms));
    }
    limit_increment(
        &mut tx,
        &scan_bucket,
        rules::LIMIT_SCAN_PER_SESSION,
        received_at_ms,
    )
    .await?;
    let batch_id = session["batch_id"].as_str().unwrap_or_default().to_string();
    // `batch` is the row this transaction locked, ahead of the session
    // (`lock_phone_session`), so open or closed is decided by what was committed
    // at that moment. The `batch_status` joined with the session is the value
    // that was committed before the lock, so a submit that closed the batch in
    // between stayed invisible there.
    if batch
        .get("item_position")
        .and_then(Value::as_i64)
        .unwrap_or(0)
        >= MAX_BATCH_ROWS
    {
        return Err(ApiError::conflict(
            "This batch is full. Add it to inventory and start a new one.",
        )
        .with_code("batch_full"));
    }
    let history = batch.get("defaults_history").cloned().unwrap_or(json!([]));
    let picked = rules::pick_defaults(&history, captured_ms);
    let snapshot = picked
        .get("defaults")
        .cloned()
        .unwrap_or_else(rules::default_batch_defaults);

    let scoped = rules::scope_candidates_to_print_family(
        &candidates,
        snapshot
            .get("language")
            .and_then(Value::as_str)
            .unwrap_or("EN"),
    );
    let scoped_hits: Vec<Value> = scoped
        .iter()
        .map(|candidate| {
            json!({
                "public_id": candidate.get("cardId"),
                "score": candidate.get("score"),
                "name": candidate.get("name"),
            })
        })
        .collect();
    let scoped_recognition = rules::classify_recognition(&scoped_hits);
    let decided = scoped_recognition.clone();
    let top: Option<Value> = match decided.get("state").and_then(Value::as_str) {
        Some("ambiguous") => rules::provisional_candidate(
            &scoped,
            snapshot
                .get("language")
                .and_then(Value::as_str)
                .unwrap_or("EN"),
        ),
        Some("matched") => scoped.first().cloned(),
        _ => None,
    };
    let listing_language = snapshot
        .get("language")
        .and_then(Value::as_str)
        .unwrap_or("EN")
        .to_string();
    let mut listing_snapshot = snapshot.clone();
    listing_snapshot["language"] = json!(listing_language);
    let scanned_game = body
        .get("game")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(crate::db::normalize_game)
        .or_else(|| {
            body.get("catalog")
                .and_then(Value::as_str)
                .and_then(rules::game_from_catalog)
        })
        .or_else(|| {
            top.as_ref()
                .and_then(|c| c.get("cardId"))
                .and_then(Value::as_str)
                .and_then(|cid| meta.get(cid))
                .and_then(|m| m.get("game"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(crate::db::normalize_game)
        });
    if let Some(ref g) = scanned_game {
        listing_snapshot["game"] = json!(g);
    }

    let last_row = sqlx::query(&format!(
        "select {ITEM_COLUMNS} from public.scan_items where batch_id = $1::uuid and status <> 'removed'
         order by position desc limit 1",
    ))
    .bind(&batch_id)
    .fetch_optional(&mut *tx)
    .await?
    .map(|row| row_value(&row));
    let mut head: Option<Value> = None;
    if let Some(last) = &last_row {
        match last.get("status").and_then(Value::as_str) {
            Some("active") => head = Some(last.clone()),
            Some("merged") => {
                if let Some(merged_into) = last.get("merged_into").and_then(Value::as_str) {
                    head = sqlx::query(&format!("select {ITEM_COLUMNS} from public.scan_items where id = $1::uuid and status = $2 for update"))
                        .bind(merged_into)
                        .bind("active")
                        .fetch_optional(&mut *tx)
                        .await?
                        .map(|row| row_value(&row));
                }
            }
            _ => {}
        }
    }
    let last_event_id = sqlx::query("select id::text as id from public.scan_items where batch_id = $1::uuid order by position desc limit 1")
        .bind(&batch_id)
        .fetch_optional(&mut *tx)
        .await?
        .and_then(|row| row.try_get::<String, _>("id").ok());
    let consecutive = head.is_some()
        && last_event_id.is_some()
        && last_row
            .as_ref()
            .and_then(|row| row.get("id").and_then(Value::as_str))
            .map(|id| Some(id.to_string()) == last_event_id)
            .unwrap_or(false);
    let head_quantity = head
        .as_ref()
        .and_then(|row| row.get("quantity").and_then(Value::as_i64))
        .unwrap_or(0);
    let quantity = snapshot
        .get("quantity")
        .and_then(Value::as_i64)
        .unwrap_or(1);
    let merge = consecutive
        && top.is_some()
        && head
            .as_ref()
            .map(|head| {
                rules::should_merge(
                    head,
                    decided.get("state").and_then(Value::as_str).unwrap_or(""),
                    top.as_ref()
                        .and_then(|t| t.get("cardId"))
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                    &listing_snapshot,
                )
            })
            .unwrap_or(false)
        && head_quantity + quantity <= 99;

    let (seq, position) = bump_batch(&mut tx, &batch_id, 1).await?;
    let card_id = top
        .as_ref()
        .and_then(|t| t.get("cardId"))
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .unwrap_or_default();
    let card_meta = meta.get(&card_id).cloned().unwrap_or(json!({}));
    let recognition_json = json!({
        "state": decided.get("state"),
        "catalog": event.catalog,
        "topScore": decided.get("topScore"),
        "margin": decided.get("margin"),
        "candidates": decided.get("candidates"),
    });
    let inserted = sqlx::query(&format!(
        "insert into public.scan_items (
           batch_id, seller_uid, scan_event_id, session_id, client_sequence, captured_at, received_at,
           recognition_state, recognition, defaults_version, defaults_snapshot, image, timings,
           seq, position, status, merged_into, card_id, card_name, set_name, collector_number, image_url,
           nationality, condition, language, foil_state, first_edition, signed, altered, location, quantity
         ) values (
           $1::uuid,$2,$3::uuid,$4::uuid,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17::uuid,$18,$19,$20,$21,$22,$23,$24,$25,$26,$27,$28,$29,$30,$31
         ) returning {ITEM_COLUMNS}"
    ))
    .bind(&batch_id)
    .bind(session.get("seller_uid").and_then(Value::as_str).unwrap_or_default())
    .bind(&event.scan_event_id)
    .bind(session.get("id").and_then(Value::as_str).unwrap_or_default())
    .bind(event.client_sequence)
    .bind(ms_to_time(captured_ms))
    .bind(ms_to_time(received_at_ms))
    .bind(decided.get("state").and_then(Value::as_str).unwrap_or("unmatched"))
    .bind(sqlx::types::Json(&recognition_json))
    .bind(picked.get("version").and_then(Value::as_i64).unwrap_or(1))
    .bind(sqlx::types::Json(&snapshot))
    .bind(event.image.clone())
    .bind(sqlx::types::Json(&event.timings))
    .bind(seq)
    .bind(position)
    .bind(if merge { "merged" } else { "active" })
    .bind(if merge { head.as_ref().and_then(|h| h.get("id")).and_then(Value::as_str).map(|s| s.to_string()) } else { None })
    .bind(if card_id.is_empty() { None } else { Some(card_id.clone()) })
    .bind(card_meta.get("name").and_then(Value::as_str).unwrap_or(""))
    .bind(card_meta.get("setName").and_then(Value::as_str).unwrap_or(""))
    .bind(card_meta.get("number").and_then(Value::as_str).unwrap_or(""))
    .bind(card_meta.get("imageUrl").and_then(Value::as_str).unwrap_or(""))
    .bind(card_meta.get("nationality").and_then(Value::as_str).unwrap_or(""))
    .bind(snapshot.get("condition").and_then(Value::as_str).unwrap_or("NM"))
    .bind(&listing_language)
    .bind(snapshot.get("foilState").and_then(Value::as_str).unwrap_or("standard"))
    .bind(snapshot.get("firstEdition") == Some(&Value::Bool(true)))
    .bind(snapshot.get("signed") == Some(&Value::Bool(true)))
    .bind(snapshot.get("altered") == Some(&Value::Bool(true)))
    .bind(snapshot.get("location").and_then(Value::as_str).unwrap_or(""))
    .bind(quantity)
    .fetch_one(&mut *tx)
    .await?;
    let inserted = row_value(&inserted);

    let mut head_row: Option<Value> = None;
    if merge {
        let head_id = head
            .as_ref()
            .and_then(|h| h.get("id"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let (head_seq, _) = bump_batch(&mut tx, &batch_id, 0).await?;
        let updated = sqlx::query(&format!(
            "update public.scan_items set quantity = quantity + $2, seq = $3, updated_at = now()
             where id = $1::uuid returning {ITEM_COLUMNS}"
        ))
        .bind(&head_id)
        .bind(quantity)
        .bind(head_seq)
        .fetch_one(&mut *tx)
        .await?;
        head_row = Some(row_value(&updated));
    }
    sqlx::query(
        "update public.scan_sessions
           set phone_last_seen_at = now(), last_scan_at = now(), last_activity_at = now(),
               phone_scans = phone_scans + 1, version = version + 1
         where id = $1::uuid",
    )
    .bind(
        session
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    )
    .execute(&mut *tx)
    .await?;
    let active_rows = sqlx::query(
        "select id, location, quantity, defaults_snapshot
           from public.scan_items
          where batch_id = $1::uuid and status = 'active'
          order by position",
    )
    .bind(&batch_id)
    .fetch_all(&mut *tx)
    .await?;
    let active: Vec<Value> = active_rows.iter().map(row_value).collect();
    let slots = rules::box_slots(&active);
    let target_id = head_row
        .as_ref()
        .and_then(|row| row.get("id"))
        .or_else(|| inserted.get("id"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let stack_full = slots
        .get(&target_id)
        .and_then(|slot| slot.get("filledStack"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    tx.commit().await?;

    Ok(json!({
        "duplicate": false,
        "itemId": inserted.get("id"),
        "recognitionState": decided.get("state"),
        "merged": head_row.is_some(),
        "stackFull": stack_full,
        "headId": head_row.as_ref().and_then(|row| row.get("id")),
        "headQuantity": head_row.as_ref().and_then(|row| row.get("quantity")),
        "serverTime": received_at_ms,
        "received": session.get("phone_scans").and_then(Value::as_i64).unwrap_or(0) + 1,
    }))
}

// ---------------------------------------------------------------------------
// Batch mutations
// ---------------------------------------------------------------------------

/// Ownership seam: the accounts crate owns the Firestore collection writer.
/// Production must supply a real implementation; the default fails closed.
#[derive(Clone, Debug)]
pub struct ScanOwnershipArgs {
    pub uid: String,
    pub row: Value,
    pub batch_id: String,
    pub listing_id: Option<String>,
}

pub trait ScanOwnership: Send + Sync {
    fn upsert<'a>(
        &'a self,
        args: ScanOwnershipArgs,
    ) -> futures_util::future::BoxFuture<'a, ApiResult<Value>>;

    /// Batch ownership upsert; production overrides with Firestore `get_all` + `commit_batch`
    /// so 150-card batches complete in ~2 HTTP roundtrips instead of 300.
    fn upsert_batch<'a>(
        &'a self,
        items: Vec<ScanOwnershipArgs>,
    ) -> futures_util::future::BoxFuture<'a, ApiResult<usize>> {
        Box::pin(async move {
            const CHUNK: usize = 16;
            let mut count = 0usize;
            for chunk in items.chunks(CHUNK) {
                let futs: Vec<_> = chunk.iter().cloned().map(|a| self.upsert(a)).collect();
                let done = futures_util::future::try_join_all(futs).await?;
                count += done.len();
            }
            Ok(count)
        })
    }
}

/// Default: no ownership writer wired → submit fails closed (503).
pub struct UnconfiguredOwnership;

impl ScanOwnership for UnconfiguredOwnership {
    fn upsert<'a>(
        &'a self,
        _args: ScanOwnershipArgs,
    ) -> futures_util::future::BoxFuture<'a, ApiResult<Value>> {
        Box::pin(async {
            Err(
                ApiError::new(503, "Collection ownership write is not configured.")
                    .with_code("ownership_write_failed"),
            )
        })
    }
}

/// Test double: records ownership writes without Firestore.
#[derive(Default)]
pub struct MemoryScanOwnership {
    pub writes: std::sync::Mutex<Vec<Value>>,
}

impl ScanOwnership for MemoryScanOwnership {
    fn upsert<'a>(
        &'a self,
        args: ScanOwnershipArgs,
    ) -> futures_util::future::BoxFuture<'a, ApiResult<Value>> {
        let mut writes = self.writes.lock().expect("ownership lock");
        writes.push(json!({
            "uid": args.uid,
            "batchId": args.batch_id,
            "listingId": args.listing_id,
            "itemId": args.row.get("id"),
            "cardId": args.row.get("card_id"),
        }));
        Box::pin(async { Ok(json!({"ok": true})) })
    }
}

/// A batch is only ever read or locked through its owner: a session's `batch_id`
/// is data, and two sellers' rows share one id space.
const LOCK_OWN_BATCH_SQL: &str =
    "select * from public.scan_batches where id = $1::uuid and seller_uid = $2 for update";

async fn lock_batch(
    conn: &mut sqlx::PgConnection,
    seller_uid: &str,
    batch_id: &str,
    open: bool,
) -> ApiResult<Value> {
    if !rules::is_uuid(batch_id) {
        return Err(ApiError::not_found("Batch not found."));
    }
    let row = sqlx::query(LOCK_OWN_BATCH_SQL)
        .bind(batch_id)
        .bind(seller_uid)
        .fetch_optional(&mut *conn)
        .await?;
    let value = row
        .as_ref()
        .map(row_value)
        .ok_or_else(|| ApiError::not_found("Batch not found."))?;
    if open && value.get("status").and_then(Value::as_str) != Some("open") {
        return Err(ApiError::conflict("This batch is closed.").with_code("batch_closed"));
    }
    Ok(value)
}

/// The phone's session and its batch, locked in the one canonical order: the
/// batch first, then the session. `switch_session_batch` locks the two rows the
/// same way, so a phone scan crossing a tab switch cannot take them in the
/// opposite order and deadlock (S-P1-2).
///
/// The session is read unlocked to learn its batch, the batch is locked, then the
/// session is locked and re-read. A tab switch that landed in between retargeted
/// the session to another batch, so the pair is retried once on the new batch;
/// if it moved again the scan is refused rather than written to a batch the
/// seller is not looking at.
async fn lock_phone_session(
    conn: &mut sqlx::PgConnection,
    token: &str,
) -> ApiResult<Option<(Value, Value)>> {
    for _ in 0..2 {
        let Some(probed) = session_for_token(conn, token, false).await? else {
            return Ok(None);
        };
        let batch_id = probed["batch_id"].as_str().unwrap_or_default().to_string();
        let seller_uid = probed["seller_uid"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let batch = lock_batch(conn, &seller_uid, &batch_id, true).await?;
        let Some(session) = session_for_token(conn, token, true).await? else {
            return Ok(None);
        };
        if session["batch_id"].as_str().unwrap_or_default() == batch_id {
            return Ok(Some((session, batch)));
        }
    }
    Err(
        ApiError::conflict("This scan tab moved to another batch mid-scan. Pair again.")
            .with_code("session_retargeted"),
    )
}

async fn touch_sessions(conn: &mut sqlx::PgConnection, batch_id: &str) -> ApiResult<()> {
    sqlx::query("update public.scan_sessions set last_activity_at = now() where batch_id = $1::uuid and status <> 'ended'")
        .bind(batch_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

async fn lock_item(
    conn: &mut sqlx::PgConnection,
    seller_uid: &str,
    item_id: &str,
) -> ApiResult<(Value, String)> {
    if !rules::is_uuid(item_id) {
        return Err(ApiError::not_found("Row not found."));
    }
    let row = sqlx::query(&format!(
        "select {ITEM_COLUMNS_I}, b.status as batch_status from public.scan_items i
         join public.scan_batches b on b.id = i.batch_id
         where i.id = $1::uuid and i.seller_uid = $2 for update of i, b",
    ))
    .bind(item_id)
    .bind(seller_uid)
    .fetch_optional(&mut *conn)
    .await?;
    let value = row
        .as_ref()
        .map(row_value)
        .ok_or_else(|| ApiError::not_found("Row not found."))?;
    let batch_id = value
        .get("batch_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Ok((value, batch_id))
}

fn require_open_batch(row: &Value) -> ApiResult<()> {
    if row.get("batch_status").and_then(Value::as_str) != Some("open") {
        return Err(ApiError::conflict("This batch is closed.").with_code("batch_closed"));
    }
    Ok(())
}

/// `setDefaults` — bump defaults_version. A default speeds up the cards added
/// after the change; the rows already in the batch keep what they were scanned
/// with, so changing one never rewrites them.
pub async fn set_defaults(
    db: &DbPools,
    seller_uid: &str,
    batch_id: &str,
    defaults: &Value,
) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let now_ms = crate::time_util::now_ms();
    let locked = lock_batch(&mut tx, seller_uid, batch_id, true).await?;
    let prev = rules::normalize_defaults(
        locked
            .get("defaults")
            .unwrap_or(&rules::default_batch_defaults()),
        &rules::default_batch_defaults(),
    );
    let next = rules::normalize_defaults(defaults, &prev);
    let version = locked
        .get("defaults_version")
        .and_then(Value::as_i64)
        .unwrap_or(1)
        + 1;
    let history = rules::append_defaults(
        locked.get("defaults_history").unwrap_or(&json!([])),
        &next,
        version,
        now_ms,
        500,
    );
    let updated = sqlx::query(
        "update public.scan_batches
           set defaults = $2, defaults_version = $3, defaults_history = $4, updated_at = now()
         where id = $1::uuid returning *",
    )
    .bind(batch_id)
    .bind(sqlx::types::Json(&next))
    .bind(version)
    .bind(sqlx::types::Json(&history))
    .fetch_one(&mut *tx)
    .await?;
    touch_sessions(&mut tx, batch_id).await?;

    tx.commit().await?;
    Ok(json!({
        "batch": rules::batch_view(&row_value(&updated)),
        "items": [],
        "serverTime": now_ms,
    }))
}

/// `phoneSetDefaults` — the phone answers the defaults question with its own
/// scope: `new_only` leaves the cards already scanned alone (the desktop
/// default), `all` rewrites every active row of the batch in one write. The
/// session gates are the heartbeat's, so a phone that lost its connection can
/// never move a batch.
pub async fn phone_set_defaults(db: &DbPools, token: &str, body: &Value) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let now = OffsetDateTime::now_utc();
    let now_ms = crate::time_util::now_ms();
    let Some((session, batch)) = lock_phone_session(&mut tx, token).await? else {
        tx.commit().await?;
        return Err(session_gone(false));
    };
    if rules::is_scan_idle_expired(&session, now_ms) {
        let _ =
            disconnect_phone_row(&mut tx, session["id"].as_str().unwrap_or_default(), now).await?;
        tx.commit().await?;
        return Err(session_gone(true));
    }
    if rules::is_idle_expired(&session, now_ms) {
        let _ = end_session_row(
            &mut tx,
            session["id"].as_str().unwrap_or_default(),
            "expired",
        )
        .await?;
        tx.commit().await?;
        return Err(session_gone(false));
    }
    let session_id = session["id"].as_str().unwrap_or_default().to_string();
    let batch_id = session["batch_id"].as_str().unwrap_or_default().to_string();

    if batch.get("id").is_none() {
        return Err(ApiError::not_found("Batch not found."));
    }
    if batch.get("status").and_then(Value::as_str) != Some("open") {
        return Err(ApiError::new(409, "This batch is already closed.").with_code("batch_closed"));
    }

    let defaults_input = body.get("defaults").unwrap_or(body);
    let patch = rules::phone_defaults_patch(defaults_input);
    if patch.as_object().is_none_or(|map| map.is_empty()) {
        return Err(ApiError::bad_request("Nothing to change."));
    }
    let scope = body
        .get("scope")
        .and_then(Value::as_str)
        .unwrap_or("new_only");
    if scope != "new_only" && scope != "all" {
        return Err(ApiError::bad_request("Invalid scope."));
    }

    let prev = rules::normalize_defaults(
        batch
            .get("defaults")
            .unwrap_or(&rules::default_batch_defaults()),
        &rules::default_batch_defaults(),
    );
    let next = rules::normalize_defaults(&patch, &prev);
    let version = rules::row_i64(&batch, "defaults_version").unwrap_or(1) + 1;
    let history = rules::append_defaults(
        batch.get("defaults_history").unwrap_or(&json!([])),
        &next,
        version,
        now_ms,
        500,
    );
    sqlx::query(
        "update public.scan_batches
           set defaults = $2, defaults_version = $3, defaults_history = $4, updated_at = now()
         where id = $1::uuid",
    )
    .bind(&batch_id)
    .bind(sqlx::types::Json(&next))
    .bind(version)
    .bind(sqlx::types::Json(&history))
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "update public.scan_sessions set phone_last_seen_at = now(), last_activity_at = now()
         where id = $1::uuid",
    )
    .bind(&session_id)
    .execute(&mut *tx)
    .await?;
    touch_sessions(&mut tx, &batch_id).await?;

    let mut updated_cards = 0i64;
    if scope == "all" {
        let changes = rules::parse_item_patch(&rules::phone_row_patch(&patch))
            .map_err(|error| ApiError::bad_request(error.message))?;
        if !changes.is_empty() {
            sqlx::query(
                "select id from public.scan_items where batch_id = $1::uuid and status = 'active' for update",
            )
            .bind(&batch_id)
            .fetch_all(&mut *tx)
            .await?;
            // One seq for the whole write, like `bulk_patch_items`: the phone's
            // stream cursor is that seq, so a row left behind it never replays.
            let (seq, _) = bump_batch(&mut tx, &batch_id, 0).await?;
            let mut sets: Vec<String> = vec!["seq = $2".into(), "updated_at = now()".into()];
            let mut values: Vec<Value> = vec![json!(batch_id.as_str()), json!(seq)];
            for (column, value) in &changes {
                values.push(value.clone());
                if column == "defaults_snapshot_patch" {
                    sets.push(format!(
                        "defaults_snapshot = coalesce(defaults_snapshot, '{{}}'::jsonb) || ${}::jsonb",
                        values.len()
                    ));
                    continue;
                }
                let cast = match column.as_str() {
                    "price_pkn" => "::numeric",
                    "pricing" => "::jsonb",
                    _ => "",
                };
                sets.push(format!("{column} = ${}{cast}", values.len()));
            }
            let sql = format!(
                "update public.scan_items set {} where batch_id = $1::uuid and status = 'active'",
                sets.join(", ")
            );
            updated_cards = i64::try_from(
                crate::db::bound_query(&sql, &values)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected(),
            )
            .unwrap_or(0);
        }
    }

    let active_cards = sqlx::query(
        "select count(*) as active_cards from public.scan_items where batch_id = $1::uuid and status = 'active'",
    )
    .bind(&batch_id)
    .fetch_one(&mut *tx)
    .await?;
    let active_cards = rules::row_i64(&row_value(&active_cards), "active_cards").unwrap_or(0);

    tx.commit().await?;
    let game = next
        .get("game")
        .and_then(Value::as_str)
        .unwrap_or("pokemon")
        .to_string();
    let label = rules::defaults_label(&next);
    Ok(json!({
        "ok": true,
        "defaults": next.clone(),
        "defaultsVersion": version,
        "defaultsLabel": label,
        "game": game,
        "activeCards": active_cards,
        "updatedCards": updated_cards,
        "serverTime": now_ms,
    }))
}

/// `bulkPatchItems` — several desk row edits in one request, written in one
/// transaction. The desk sends it for "apply to all cards in this batch": every
/// row is named, so the whole write can be sent back as one undo.
///
/// The error is boxed because an unboxed `ApiError` makes this signature result
/// large enough for clippy's `result_large_err`; every call site unboxes it.
pub async fn bulk_patch_items(
    db: &DbPools,
    seller_uid: &str,
    batch_id: &str,
    edits: &Value,
) -> Result<Value, Box<ApiError>> {
    let edits = edits.as_array().cloned().unwrap_or_default();
    if edits.is_empty() {
        return Err(ApiError::bad_request("Nothing to change.")
            .with_code("bulk_invalid")
            .into());
    }
    if edits.len() as i64 > MAX_BATCH_ROWS {
        return Err(ApiError::bad_request("Too many rows in one change.")
            .with_code("bulk_invalid")
            .into());
    }
    let mut named = std::collections::HashSet::new();
    for edit in &edits {
        let item_id = edit
            .get("itemId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !named.insert(item_id.to_string()) {
            return Err(ApiError::bad_request("A row is named twice.")
                .with_code("bulk_invalid")
                .into());
        }
    }
    let pool = writer(db).await?;
    let mut tx = pool.begin().await.map_err(ApiError::from)?;
    lock_batch(&mut tx, seller_uid, batch_id, true).await?;
    let mut problems: Vec<Value> = Vec::new();
    let mut wanted: Vec<(String, Vec<(String, Value)>)> = Vec::new();
    for edit in &edits {
        let item_id = edit
            .get("itemId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        // An id that is not a uuid must not reach the ::uuid cast: that fails the
        // whole request with a database error instead of naming the row.
        if !rules::is_uuid(&item_id) {
            problems.push(json!({ "itemId": item_id, "reason": "not_in_batch" }));
            continue;
        }
        let found = sqlx::query(&format!(
            "select {ITEM_COLUMNS_I} from public.scan_items i
              where i.id = $1::uuid and i.seller_uid = $2 and i.batch_id = $3::uuid
              for update of i",
        ))
        .bind(&item_id)
        .bind(seller_uid)
        .bind(batch_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(ApiError::from)?;
        let Some(row) = found.as_ref().map(row_value) else {
            problems.push(json!({ "itemId": item_id, "reason": "not_in_batch" }));
            continue;
        };
        if row.get("status").and_then(Value::as_str) != Some("active") {
            problems.push(json!({ "itemId": item_id, "reason": "not_active" }));
            continue;
        }
        match rules::parse_item_patch(edit.get("patch").unwrap_or(&Value::Null)) {
            Ok(changes) => {
                // A bulk edit never changes which card a row is.
                if changes.iter().any(|(column, _)| column == "card_id") {
                    problems.push(json!({ "itemId": item_id, "reason": "card_change" }));
                    continue;
                }
                wanted.push((item_id, changes));
            }
            Err(error) => problems.push(json!({ "itemId": item_id, "reason": error.message })),
        }
    }
    if !problems.is_empty() {
        return Err(bulk_refused(problems).into());
    }
    // One seq for the whole write: the desk cursor is that seq, so a row left
    // behind it would never replay on the stream.
    let (seq, _) = bump_batch(&mut tx, batch_id, 0).await?;
    let mut items: Vec<Value> = Vec::new();
    for (item_id, changes) in wanted {
        if changes.is_empty() {
            continue;
        }
        let mut sets: Vec<String> = vec!["seq = $2".into(), "updated_at = now()".into()];
        let mut values: Vec<Value> = vec![json!(item_id.as_str()), json!(seq)];
        for (column, value) in &changes {
            let bound = if column == "price_pkn" {
                match value {
                    Value::Number(n) => Value::String(n.to_string()),
                    other => other.clone(),
                }
            } else {
                value.clone()
            };
            values.push(bound);
            if column == "defaults_snapshot_patch" {
                sets.push(format!(
                    "defaults_snapshot = coalesce(defaults_snapshot, '{{}}'::jsonb) || ${}::jsonb",
                    values.len()
                ));
                continue;
            }
            // A NULL from the desk has to be cast to the column's type: an untyped
            // jsonb null has no assignment cast to numeric/jsonb.
            let cast = match column.as_str() {
                "price_pkn" => "::numeric",
                "pricing" => "::jsonb",
                "photo_urls" => "::text[]",
                _ => "",
            };
            sets.push(format!("{column} = ${}{cast}", values.len()));
        }
        let sql = format!(
            "update public.scan_items set {} where id = $1::uuid returning {}",
            sets.join(", "),
            ITEM_COLUMNS
        );
        let updated = crate::db::bound_query(&sql, &values)
            .fetch_one(&mut *tx)
            .await
            .map_err(ApiError::from)?;
        items.push(rules::item_view(&row_value(&updated)));
    }
    touch_sessions(&mut tx, batch_id).await?;
    tx.commit().await.map_err(ApiError::from)?;
    Ok(json!({ "items": items }))
}

/// One refused bulk write: every row that could not take its patch, by id.
fn bulk_refused(problems: Vec<Value>) -> ApiError {
    let mut error = ApiError::conflict(format!("{} row(s) could not be changed.", problems.len()))
        .with_code("bulk_invalid");
    error.problems = Some(Value::Array(problems));
    error
}

/// `patchItem` — one desk row edit.
pub async fn patch_item(
    db: &DbPools,
    seller_uid: &str,
    item_id: &str,
    patch: &Value,
    only_if_empty_price: bool,
) -> ApiResult<Value> {
    let mut changes = rules::parse_item_patch(patch)?;
    let card_change = changes
        .iter()
        .find(|(column, _)| column == "card_id")
        .map(|(_, value)| value.as_str().unwrap_or_default().to_string());
    let requested_game = patch
        .get("game")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .map(crate::db::normalize_game);
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let (row, batch_id) = lock_item(&mut tx, seller_uid, item_id).await?;
    let target_game = requested_game
        .clone()
        .or_else(|| rules::row_explicit_game(&row));
    let meta = match &card_change {
        Some(card_id) => lookup_cards_from_catalog_for_game(
            db,
            std::slice::from_ref(card_id),
            target_game.as_deref(),
        )
        .await
        .unwrap_or_default(),
        None => std::collections::HashMap::new(),
    };
    require_open_batch(&row)?;
    if row.get("status").and_then(Value::as_str) != Some("active") {
        return Err(ApiError::conflict("Only active rows can be edited.").with_code("not_active"));
    }
    if only_if_empty_price
        && row
            .get("price_pkn")
            .map(|value| !value.is_null())
            .unwrap_or(false)
    {
        changes.retain(|(column, _)| column != "price_pkn" && column != "price_suggested");
    }
    if let Some(card_id) = &card_change {
        changes.retain(|(column, _)| column != "card_id");
        let extra = meta.get(card_id).cloned().unwrap_or(json!({}));
        changes.push(("card_id".into(), json!(card_id)));
        changes.push((
            "card_name".into(),
            extra.get("name").cloned().unwrap_or(json!("")),
        ));
        changes.push((
            "set_name".into(),
            extra.get("setName").cloned().unwrap_or(json!("")),
        ));
        changes.push((
            "collector_number".into(),
            extra.get("number").cloned().unwrap_or(json!("")),
        ));
        changes.push((
            "image_url".into(),
            extra.get("imageUrl").cloned().unwrap_or(json!("")),
        ));
        changes.push((
            "nationality".into(),
            extra.get("nationality").cloned().unwrap_or(json!("")),
        ));
        changes.push(("reviewed".into(), json!(true)));
        let resolved_game = extra
            .get("game")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|g| !g.is_empty())
            .map(crate::db::normalize_game)
            .or_else(|| target_game.clone());
        if let Some(g) = resolved_game {
            if let Some((_, Value::Object(snap))) = changes
                .iter_mut()
                .find(|(column, _)| column == "defaults_snapshot_patch")
            {
                snap.insert("game".into(), json!(g));
            } else {
                let mut snap = serde_json::Map::new();
                snap.insert("game".into(), json!(g));
                changes.push(("defaults_snapshot_patch".into(), Value::Object(snap)));
            }
        }
        let has_price = changes.iter().any(|(column, _)| column == "price_pkn");
        if !has_price && row.get("card_id").and_then(Value::as_str) != Some(card_id.as_str()) {
            changes.push(("price_pkn".into(), Value::Null));
            changes.push(("price_suggested".into(), json!(false)));
        }
    }
    if changes.is_empty() {
        tx.commit().await?;
        return Ok(json!({ "items": [rules::item_view(&row)] }));
    }
    let (seq, _) = bump_batch(&mut tx, &batch_id, 0).await?;
    let mut sets: Vec<String> = vec!["seq = $2".into(), "updated_at = now()".into()];
    let mut values: Vec<Value> = vec![json!(item_id), json!(seq)];
    for (column, value) in &changes {
        let bound = if column == "price_pkn" {
            match value {
                Value::Number(n) => Value::String(n.to_string()),
                other => other.clone(),
            }
        } else {
            value.clone()
        };
        values.push(bound);
        if column == "defaults_snapshot_patch" {
            sets.push(format!(
                "defaults_snapshot = coalesce(defaults_snapshot, '{{}}'::jsonb) || ${}::jsonb",
                values.len()
            ));
            continue;
        }
        // A NULL from the desk has to be cast to the column's type: an untyped
        // jsonb null has no assignment cast to numeric/jsonb.
        let cast = match column.as_str() {
            "price_pkn" => "::numeric",
            "pricing" => "::jsonb",
            "photo_urls" => "::text[]",
            _ => "",
        };
        sets.push(format!("{column} = ${}{cast}", values.len()));
    }
    let sql = format!(
        "update public.scan_items set {} where id = $1::uuid returning {}",
        sets.join(", "),
        ITEM_COLUMNS
    );
    let updated = crate::db::bound_query(&sql, &values)
        .fetch_one(&mut *tx)
        .await?;
    touch_sessions(&mut tx, &batch_id).await?;
    tx.commit().await?;
    Ok(json!({ "items": [rules::item_view(&row_value(&updated))] }))
}

/// `setStatus` — remove / restore.
pub async fn set_status(
    db: &DbPools,
    seller_uid: &str,
    item_id: &str,
    from: &str,
    to: &str,
) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let (row, batch_id) = lock_item(&mut tx, seller_uid, item_id).await?;
    require_open_batch(&row)?;
    if row.get("status").and_then(Value::as_str) != Some(from) {
        let current = row
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        return Err(ApiError::conflict(format!("Row is {current}.")).with_code("wrong_status"));
    }
    let (seq, _) = bump_batch(&mut tx, &batch_id, 0).await?;
    let updated = sqlx::query(&format!(
        "update public.scan_items set status = $2, seq = $3, updated_at = now() where id = $1::uuid returning {}",
        ITEM_COLUMNS
    ))
    .bind(item_id)
    .bind(to)
    .bind(seq)
    .fetch_one(&mut *tx)
    .await?;
    touch_sessions(&mut tx, &batch_id).await?;
    tx.commit().await?;
    Ok(json!({ "items": [rules::item_view(&row_value(&updated))] }))
}

/// `duplicateItem`.
pub async fn duplicate_item(db: &DbPools, seller_uid: &str, item_id: &str) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let (row, batch_id) = lock_item(&mut tx, seller_uid, item_id).await?;
    require_open_batch(&row)?;
    if row.get("status").and_then(Value::as_str) != Some("active") {
        return Err(ApiError::conflict("Only active rows can be copied.").with_code("not_active"));
    }
    let position = row.get("position").and_then(Value::as_f64).unwrap_or(0.0);
    let next = sqlx::query(
        "select position from public.scan_items where batch_id = $1::uuid and position > $2 order by position limit 1",
    )
    .bind(&batch_id)
    .bind(position)
    .fetch_optional(&mut *tx)
    .await?
    .and_then(|row| row.try_get::<f64, _>("position").ok());
    let new_position = match next {
        Some(next) => (position + next) / 2.0,
        None => position + 0.5,
    };
    let (seq, _) = bump_batch(&mut tx, &batch_id, 0).await?;
    let inserted = sqlx::query(&format!(
        "insert into public.scan_items (
           batch_id, seller_uid, recognition_state, recognition, defaults_snapshot, seq, position, status,
           reviewed, card_id, card_name, set_name, collector_number, image_url, nationality, condition, language,
           foil_state, first_edition, signed, altered, graded, grading_company, grade, certification_id, location,
           quantity, price_pkn, price_suggested, seller_comment, pricing
         )
         select batch_id, seller_uid, 'manual', jsonb_build_object('copiedFrom', id), defaults_snapshot, $2, $3, 'active',
           true, card_id, card_name, set_name, collector_number, image_url, nationality, condition, language,
           foil_state, first_edition, signed, altered, graded, grading_company, grade, certification_id, location,
           1, price_pkn, price_suggested, seller_comment, pricing
         from public.scan_items where id = $1::uuid
         returning {}",
        ITEM_COLUMNS
    ))
    .bind(item_id)
    .bind(seq)
    .bind(new_position)
    .fetch_one(&mut *tx)
    .await?;
    touch_sessions(&mut tx, &batch_id).await?;
    tx.commit().await?;
    Ok(json!({ "items": [rules::item_view(&row_value(&inserted))] }))
}

/// `unmergeItem`.
pub async fn unmerge_item(db: &DbPools, seller_uid: &str, item_id: &str) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let (row, batch_id) = lock_item(&mut tx, seller_uid, item_id).await?;
    require_open_batch(&row)?;
    if row.get("status").and_then(Value::as_str) != Some("merged")
        || row
            .get("merged_into")
            .map(|value| value.is_null())
            .unwrap_or(true)
    {
        return Err(ApiError::conflict("Row is not merged.").with_code("not_merged"));
    }
    let mut out: Vec<Value> = Vec::new();
    let head_id = row
        .get("merged_into")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let head = sqlx::query(&format!(
        "select {ITEM_COLUMNS} from public.scan_items where id = $1::uuid for update"
    ))
    .bind(&head_id)
    .fetch_optional(&mut *tx)
    .await?
    .map(|row| row_value(&row));
    if let Some(head) = head {
        if head.get("status").and_then(Value::as_str) == Some("active") {
            let (head_seq, _) = bump_batch(&mut tx, &batch_id, 0).await?;
            let updated = sqlx::query(&format!(
                "update public.scan_items set quantity = greatest(1, quantity - $2), seq = $3, updated_at = now()
                 where id = $1::uuid returning {}",
                ITEM_COLUMNS
            ))
            .bind(&head_id)
            .bind(row.get("quantity").and_then(Value::as_i64).unwrap_or(1))
            .bind(head_seq)
            .fetch_one(&mut *tx)
            .await?;
            out.push(row_value(&updated));
        }
    }
    let (seq, _) = bump_batch(&mut tx, &batch_id, 0).await?;
    let updated = sqlx::query(&format!(
        "update public.scan_items set status = 'active', merged_into = null, seq = $2, updated_at = now()
         where id = $1::uuid returning {}",
        ITEM_COLUMNS
    ))
    .bind(item_id)
    .bind(seq)
    .fetch_one(&mut *tx)
    .await?;
    out.push(row_value(&updated));
    touch_sessions(&mut tx, &batch_id).await?;
    tx.commit().await?;
    Ok(json!({ "items": out.iter().map(rules::item_view).collect::<Vec<_>>() }))
}

/// `addManual`.
pub async fn add_manual(
    db: &DbPools,
    seller_uid: &str,
    batch_id: &str,
    body: &Value,
) -> ApiResult<Value> {
    let card_id = rules::clean_card_id(
        body.get("cardId")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    if card_id.is_empty() {
        return Err(ApiError::bad_request("cardId must be a public card id."));
    }
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let batch = lock_batch(&mut tx, seller_uid, batch_id, true).await?;
    let base = rules::normalize_defaults(
        batch
            .get("defaults")
            .unwrap_or(&rules::default_batch_defaults()),
        &rules::default_batch_defaults(),
    );
    let mut defaults = rules::normalize_defaults(body, &base);
    let requested_game = body
        .get("game")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|g| !g.is_empty())
        .map(crate::db::normalize_game)
        .or_else(|| {
            defaults
                .get("game")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|g| !g.is_empty())
                .map(crate::db::normalize_game)
        });
    let meta = lookup_cards_from_catalog_for_game(
        db,
        std::slice::from_ref(&card_id),
        requested_game.as_deref(),
    )
    .await
    .unwrap_or_default();
    let (seq, position) = bump_batch(&mut tx, batch_id, 1).await?;
    let extra = meta.get(&card_id).cloned().unwrap_or(json!({}));
    if let Some(card_game) = extra
        .get("game")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        defaults["game"] = json!(crate::db::normalize_game(card_game));
    } else if let Some(ref g) = requested_game {
        defaults["game"] = json!(g);
    }
    let pick_meta = |meta_key: &str, body_key: &str| -> String {
        extra
            .get(meta_key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .or_else(|| {
                body.get(body_key)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
            })
            .unwrap_or("")
            .to_string()
    };
    let card_name = pick_meta("name", "cardName");
    let set_name = pick_meta("setName", "setName");
    let collector_number = pick_meta("number", "collectorNumber");
    let image_url = pick_meta("imageUrl", "imageUrl");
    let inserted = sqlx::query(&format!(
        "insert into public.scan_items (
           batch_id, seller_uid, recognition_state, defaults_version, defaults_snapshot, seq, position, status, reviewed,
           card_id, card_name, set_name, collector_number, image_url, nationality,
           condition, language, foil_state, first_edition, signed, altered, location, quantity
         ) values ($1::uuid,$2,'manual',$3,$4,$5,$6,'active',true,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20)
         returning {}",
        ITEM_COLUMNS
    ))
    .bind(batch_id)
    .bind(seller_uid)
    .bind(batch.get("defaults_version").and_then(Value::as_i64).unwrap_or(1))
    .bind(sqlx::types::Json(&defaults))
    .bind(seq)
    .bind(position)
    .bind(&card_id)
    .bind(&card_name)
    .bind(&set_name)
    .bind(&collector_number)
    .bind(&image_url)
    .bind(extra.get("nationality").and_then(Value::as_str).unwrap_or(""))
    .bind(defaults.get("condition").and_then(Value::as_str).unwrap_or("NM"))
    .bind(defaults.get("language").and_then(Value::as_str).unwrap_or("EN"))
    .bind(defaults.get("foilState").and_then(Value::as_str).unwrap_or("standard"))
    .bind(defaults.get("firstEdition") == Some(&Value::Bool(true)))
    .bind(defaults.get("signed") == Some(&Value::Bool(true)))
    .bind(defaults.get("altered") == Some(&Value::Bool(true)))
    .bind(defaults.get("location").and_then(Value::as_str).unwrap_or(""))
    .bind(defaults.get("quantity").and_then(Value::as_i64).unwrap_or(1))
    .fetch_one(&mut *tx)
    .await?;
    touch_sessions(&mut tx, batch_id).await?;
    tx.commit().await?;
    Ok(json!({ "items": [rules::item_view(&row_value(&inserted))] }))
}

/// Every live session of one batch, as text ids: `end_session_row` binds a text
/// id while the column is a uuid, and a tab's discard or submit ends only its
/// own sessions — the other open tabs keep the phone.
const END_BATCH_SESSIONS_SQL: &str =
    "select id::text as id from public.scan_sessions where batch_id = $1::uuid and status <> 'ended'";

/// `discardBatch`.
pub async fn discard_batch(db: &DbPools, seller_uid: &str, batch_id: &str) -> ApiResult<Value> {
    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let _ = lock_batch(&mut tx, seller_uid, batch_id, true).await?;
    let sessions = sqlx::query(END_BATCH_SESSIONS_SQL)
        .bind(batch_id)
        .fetch_all(&mut *tx)
        .await?;
    for session in sessions {
        let id: String = session.try_get("id")?;
        let _ = end_session_row(&mut tx, &id, "discarded").await?;
    }
    let updated = sqlx::query(
        "update public.scan_batches set status = 'discarded', updated_at = now() where id = $1::uuid returning *",
    )
    .bind(batch_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(json!({ "batch": rules::batch_view(&row_value(&updated)) }))
}

/// Put the batch's created listings in the seller's pricing group, moving
/// them out of any other. Only a group of this seller, only this seller's
/// listings, and an existing membership changes group only when it is the
/// same seller's.
const GROUP_MEMBERS_SQL: &str = "
  insert into public.seller_pricing_group_members (listing_id, group_id, seller_uid)
  select l.id, g.id, $1
  from public.marketplace_user_listings l
  join public.seller_pricing_groups g on g.id = $2 and g.seller_uid = $1
  where l.id = any($3::uuid[]) and l.seller_uid = $1
  on conflict (listing_id) do update set group_id = excluded.group_id, added_at = now()
    where seller_pricing_group_members.seller_uid = excluded.seller_uid";

/// The seller's pricing group, locked against a delete until commit.
const GROUP_LOCK_SQL: &str =
    "select id from public.seller_pricing_groups where id = $1 and seller_uid = $2 for key share";

fn pricing_group_unknown() -> ApiError {
    ApiError::conflict("That pricing group no longer exists; pick another one for this batch.")
        .with_code("pricing_group_unknown")
}

/// The listings one submit call wrote, still pending activation and still the
/// scan row it names: everything else in the database is out of its reach. The
/// `ct:%` guard is what the insert's unique index is partial on, so naming it
/// here keeps the delete on that index instead of a sequential scan.
const ROLLBACK_LISTINGS_SQL: &str = "
  delete from public.marketplace_user_listings
   where id::text = any($1::text[])
     and status = 'inactive'
     and source = 'pokoin_scan_batch'
     and source_listing_id = any($2::text[])
     and source_listing_id not like 'ct:%'";

/// A submit that failed before the activating transaction must leave no
/// listing behind: the seller retries the same batch, and a retry re-inserts
/// them through the `scan:{itemId}` unique key. The rows and the batch stay
/// `active`/`open`, and the ownership documents written before the failure stay
/// too — they are keyed by document id, so the retry rewrites them.
async fn rollback_created_listings(pool: &PgPool, ids: &[String], sources: &[String]) {
    if ids.is_empty() {
        return;
    }
    let result = async {
        let mut tx = pool.begin().await?;
        sqlx::query(ROLLBACK_LISTINGS_SQL)
            .bind(ids.to_vec())
            .bind(sources.to_vec())
            .execute(&mut *tx)
            .await?;
        tx.commit().await
    }
    .await;
    if let Err(error) = result {
        tracing::error!(message = %error, "scan submit listing rollback failed");
    }
}

/// `submitBatch` — validate, upsert non-purchasable listings, ownership, then
/// activate + mark submitted in one transaction. When the batch defaults name
/// a pricing group or strategy, a row without a price is listed paused at 0
/// (priced after submit by `applyPricing`), and with a group every created
/// listing joins it in the activating transaction.
#[allow(clippy::too_many_arguments)]
pub async fn submit_batch(
    db: &DbPools,
    ownership: &dyn ScanOwnership,
    seller_uid: &str,
    batch_id: &str,
    submit_key: &str,
    seller_name: &str,
    intent: &str,
    targets: &Value,
) -> ApiResult<Value> {
    let intent = match intent {
        "collection" => "collection",
        "safe" => "safe",
        _ => "list",
    };
    let targets = if intent == "collection" || intent == "safe" {
        json!({"pokoin": true, "cardtrader": false})
    } else {
        normalize_targets(targets)
    };
    let write_pokoin = intent == "list" && targets.get("pokoin") == Some(&Value::Bool(true));
    let key = rules::clean_scan_text(submit_key, 80);

    let pool = writer(db).await?;
    let mut tx = pool.begin().await?;
    let batch = lock_batch(&mut tx, seller_uid, batch_id, false).await?;
    if batch.get("status").and_then(Value::as_str) == Some("submitted") {
        tx.commit().await?;
        return Ok(json!({
            "batch": rules::batch_view(&batch),
            "result": batch.get("submit_result").cloned().unwrap_or(Value::Null),
            "alreadySubmitted": true,
        }));
    }
    if batch.get("status").and_then(Value::as_str) != Some("open") {
        return Err(ApiError::conflict("This batch is closed.").with_code("batch_closed"));
    }
    let rows = sqlx::query(&format!("select {ITEM_COLUMNS} from public.scan_items where batch_id = $1::uuid and status = 'active' order by position for update"))
        .bind(batch_id)
        .fetch_all(&mut *tx)
        .await?;
    let rows: Vec<Value> = rows.iter().map(row_value).collect();
    if rows.is_empty() {
        return Err(ApiError::conflict("Nothing to add.").with_code("empty_batch"));
    }
    // Batch pricing only means something for listings written on Pokoin.
    let pricing = if write_pokoin {
        rules::batch_pricing(batch.get("defaults").unwrap_or(&Value::Null))
    } else {
        Value::Null
    };
    // Each row is priced by its own choice, else the batch's.
    let row_pricing = |row: &Value| {
        if write_pokoin {
            rules::row_pricing(row, &pricing)
        } else {
            Value::Null
        }
    };
    let mut pricing_groups: Vec<String> = rows
        .iter()
        .filter_map(|row| {
            row_pricing(row)
                .get("groupId")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    pricing_groups.sort();
    pricing_groups.dedup();
    for group_id in &pricing_groups {
        let found = sqlx::query(GROUP_LOCK_SQL)
            .bind(group_id)
            .bind(seller_uid)
            .fetch_optional(&mut *tx)
            .await?;
        if found.is_none() {
            return Err(pricing_group_unknown());
        }
    }
    let problems: Vec<Value> = rows
        .iter()
        .filter_map(|row| {
            let reason = rules::submit_problem(row, intent, !row_pricing(row).is_null());
            if reason.is_empty() {
                None
            } else {
                Some(json!({ "itemId": row.get("id"), "reason": reason }))
            }
        })
        .collect();
    if !problems.is_empty() {
        return Err(ApiError::conflict(format!(
            "{} row(s) need attention before adding.",
            problems.len()
        ))
        .with_code("not_ready"));
    }

    struct Created {
        item_id: String,
        listing_id: Option<String>,
        card_id: String,
        game: String,
        quantity: i64,
        row: Value,
    }
    // The listing ids and scan source keys phase 1 wrote, so a failed ownership
    // phase deletes exactly this call's rows again.
    let mut inserted_ids: Vec<String> = Vec::new();
    let mut inserted_sources: Vec<String> = Vec::new();
    let mut created: Vec<Created> = Vec::new();
    let batch_defaults = batch.get("defaults");
    let seller_label = if seller_name.trim().is_empty() {
        "Pokoin seller"
    } else {
        seller_name
    };
    // Compute all box slots ONCE in memory from `&rows` instead of querying
    // `scan_items` N times inside the loop.
    let batch_slots = rules::box_slots(&rows);

    let mut listing_by_source: std::collections::HashMap<String, (String, String)> =
        std::collections::HashMap::new();
    if write_pokoin && !rows.is_empty() {
        let mut v_card_id: Vec<String> = Vec::with_capacity(rows.len());
        let mut v_cond: Vec<String> = Vec::with_capacity(rows.len());
        let mut v_lang: Vec<String> = Vec::with_capacity(rows.len());
        let mut v_price: Vec<f64> = Vec::with_capacity(rows.len());
        let mut v_qty: Vec<i32> = Vec::with_capacity(rows.len());
        let mut v_signed: Vec<bool> = Vec::with_capacity(rows.len());
        let mut v_reverse: Vec<bool> = Vec::with_capacity(rows.len());
        let mut v_first_ed: Vec<bool> = Vec::with_capacity(rows.len());
        let mut v_foil: Vec<String> = Vec::with_capacity(rows.len());
        let mut v_graded: Vec<bool> = Vec::with_capacity(rows.len());
        let mut v_gcomp: Vec<Option<String>> = Vec::with_capacity(rows.len());
        let mut v_grade: Vec<Option<String>> = Vec::with_capacity(rows.len());
        let mut v_cert: Vec<Option<String>> = Vec::with_capacity(rows.len());
        let mut v_comment: Vec<String> = Vec::with_capacity(rows.len());
        let mut v_src_id: Vec<String> = Vec::with_capacity(rows.len());
        let mut v_cname: Vec<String> = Vec::with_capacity(rows.len());
        let mut v_cimg: Vec<String> = Vec::with_capacity(rows.len());
        let mut v_set: Vec<String> = Vec::with_capacity(rows.len());
        let mut v_cnum: Vec<String> = Vec::with_capacity(rows.len());
        let mut v_loc: Vec<String> = Vec::with_capacity(rows.len());
        let mut v_altered: Vec<bool> = Vec::with_capacity(rows.len());
        let mut v_game: Vec<String> = Vec::with_capacity(rows.len());
        let mut v_photo_urls: Vec<Value> = Vec::with_capacity(rows.len());

        for row in &rows {
            let row_game = rules::item_game(row, batch_defaults);
            let item_id = row
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let raw_loc = row
                .get("location")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let location = if raw_loc.is_empty() {
                raw_loc
            } else {
                match batch_slots.get(item_id.as_str()) {
                    Some(slot) => format!(
                        "{raw_loc}{}",
                        rules::slot_text(
                            slot,
                            slot.get("stackSize").and_then(Value::as_i64).unwrap_or(1)
                        )
                    ),
                    None => raw_loc,
                }
            };
            let foil = row
                .get("foil_state")
                .and_then(Value::as_str)
                .unwrap_or("standard");
            let raw_set = row.get("set_name").and_then(Value::as_str).unwrap_or("");
            let set_name = if raw_set.is_empty() {
                pokoin_api_common::game::ingest_game_config(&row_game)
                    .map(|g| g.display_name)
                    .unwrap_or("Pokemon")
                    .to_string()
            } else {
                raw_set.to_string()
            };
            let card_id = row
                .get("card_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let cnum_raw = row
                .get("collector_number")
                .and_then(Value::as_str)
                .unwrap_or("");
            let cnum = if cnum_raw.is_empty() {
                card_id.clone()
            } else {
                cnum_raw.to_string()
            };

            v_card_id.push(card_id);
            v_cond.push(
                row.get("condition")
                    .and_then(Value::as_str)
                    .unwrap_or("NM")
                    .to_string(),
            );
            v_lang.push(
                row.get("language")
                    .and_then(Value::as_str)
                    .unwrap_or("EN")
                    .to_string(),
            );
            v_price.push(if rules::row_priced(row) {
                rules::row_f64(row, "price_pkn").unwrap_or(0.0)
            } else {
                0.0
            });
            v_qty.push(
                row.get("quantity")
                    .and_then(Value::as_i64)
                    .unwrap_or(1)
                    .clamp(1, 100_000) as i32,
            );
            v_signed.push(row.get("signed") == Some(&Value::Bool(true)));
            v_reverse.push(foil == "reverse");
            v_first_ed.push(row.get("first_edition") == Some(&Value::Bool(true)));
            v_foil.push(foil.to_string());
            v_graded.push(row.get("graded") == Some(&Value::Bool(true)));
            v_gcomp.push(
                row.get("grading_company")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            );
            v_grade.push(row.get("grade").and_then(Value::as_str).map(str::to_string));
            v_cert.push(
                row.get("certification_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            );
            v_comment.push(
                row.get("seller_comment")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            );
            v_src_id.push(format!("scan:{item_id}"));
            v_cname.push(
                row.get("card_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            );
            v_cimg.push(
                row.get("image_url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            );
            v_set.push(set_name);
            v_cnum.push(cnum);
            v_loc.push(location);
            v_altered.push(row.get("altered") == Some(&Value::Bool(true)));
            v_game.push(row_game);
            v_photo_urls.push(json!(rules::row_photo_urls(row)));
        }

        let upserted = sqlx::query(
            "insert into public.marketplace_user_listings (
               card_id, seller_uid, seller_name, condition, language, price_pkn, quantity_available, signed, reverse,
               first_edition, foil_state, graded, grading_company, grade, certification_id, seller_comment, source,
               source_listing_id, card_name, card_image_url, set_name, collector_number, location, altered,
               marketplace_game, photo_urls, status
             )
             select u.card_id, $1, $2, u.condition, u.language, u.price_pkn, u.quantity_available, u.signed, u.reverse,
                    u.first_edition, u.foil_state, u.graded, u.grading_company, u.grade, u.certification_id, u.seller_comment,
                    'pokoin_scan_batch', u.source_listing_id, u.card_name, u.card_image_url, u.set_name, u.collector_number,
                    u.location, u.altered, u.marketplace_game,
                    coalesce(array(select jsonb_array_elements_text(u.photo_urls)), '{}'::text[]),
                    'inactive'
               from unnest(
                 $3::text[], $4::text[], $5::text[], $6::double precision[], $7::integer[], $8::boolean[], $9::boolean[],
                 $10::boolean[], $11::text[], $12::boolean[], $13::text[], $14::text[], $15::text[], $16::text[],
                 $17::text[], $18::text[], $19::text[], $20::text[], $21::text[], $22::text[], $23::boolean[], $24::text[], $25::jsonb[]
               ) as u(
                 card_id, condition, language, price_pkn, quantity_available, signed, reverse,
                 first_edition, foil_state, graded, grading_company, grade, certification_id, seller_comment,
                 source_listing_id, card_name, card_image_url, set_name, collector_number, location, altered, marketplace_game, photo_urls
               )
             on conflict (source_listing_id) where source = 'pokoin_scan_batch' and source_listing_id <> '' and source_listing_id not like 'ct:%'
             do update set
               card_id = excluded.card_id, seller_name = excluded.seller_name, condition = excluded.condition,
               language = excluded.language, price_pkn = excluded.price_pkn, quantity_available = excluded.quantity_available,
               signed = excluded.signed, reverse = excluded.reverse, first_edition = excluded.first_edition,
               foil_state = excluded.foil_state, graded = excluded.graded, grading_company = excluded.grading_company,
               grade = excluded.grade, certification_id = excluded.certification_id, seller_comment = excluded.seller_comment,
               card_name = excluded.card_name, card_image_url = excluded.card_image_url, set_name = excluded.set_name,
               collector_number = excluded.collector_number, location = excluded.location, altered = excluded.altered,
               marketplace_game = excluded.marketplace_game, photo_urls = excluded.photo_urls,
               status = case
                 when public.marketplace_user_listings.status in ('active', 'paused')
                   then public.marketplace_user_listings.status
                 else 'inactive'
               end,
               updated_at = now()
             where public.marketplace_user_listings.status in ('inactive', 'active', 'paused')
             returning id::text as id, source_listing_id, status",
        )
        .bind(seller_uid)
        .bind(seller_label)
        .bind(&v_card_id)
        .bind(&v_cond)
        .bind(&v_lang)
        .bind(&v_price)
        .bind(&v_qty)
        .bind(&v_signed)
        .bind(&v_reverse)
        .bind(&v_first_ed)
        .bind(&v_foil)
        .bind(&v_graded)
        .bind(&v_gcomp)
        .bind(&v_grade)
        .bind(&v_cert)
        .bind(&v_comment)
        .bind(&v_src_id)
        .bind(&v_cname)
        .bind(&v_cimg)
        .bind(&v_set)
        .bind(&v_cnum)
        .bind(&v_loc)
        .bind(&v_altered)
        .bind(&v_game)
        .bind(&v_photo_urls)
        .fetch_all(&mut *tx)
        .await?;

        for r in upserted {
            if let (Ok(id), Ok(src), Ok(status)) = (
                r.try_get::<String, _>("id"),
                r.try_get::<String, _>("source_listing_id"),
                r.try_get::<String, _>("status"),
            ) {
                listing_by_source.insert(src, (id, status));
            }
        }
        // Any row skipped by the `where status = 'inactive'` guard already exists in a
        // non-inactive state — look them up in one batch so conflict errors match verbatim.
        let missing: Vec<String> = v_src_id
            .iter()
            .filter(|src| !listing_by_source.contains_key(src.as_str()))
            .cloned()
            .collect();
        if !missing.is_empty() {
            let existing = sqlx::query(
                "select id::text as id, source_listing_id, status
                   from public.marketplace_user_listings
                  where source = 'pokoin_scan_batch' and source_listing_id = any($1::text[])",
            )
            .bind(&missing)
            .fetch_all(&mut *tx)
            .await?;
            for r in existing {
                if let (Ok(id), Ok(src), Ok(status)) = (
                    r.try_get::<String, _>("id"),
                    r.try_get::<String, _>("source_listing_id"),
                    r.try_get::<String, _>("status"),
                ) {
                    listing_by_source.insert(src, (id, status));
                }
            }
        }
    }

    for row in &rows {
        let item_id = row
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let mut listing_id: Option<String> = None;
        if write_pokoin {
            let source_listing_id = format!("scan:{item_id}");
            let (id, status) = match listing_by_source.get(&source_listing_id) {
                Some((id, status)) => (Some(id.clone()), Some(status.clone())),
                None => (None, None),
            };
            listing_id = id;
            if listing_id.is_none() {
                return Err(ApiError::new(500, "Listing insert did not return an id.")
                    .with_code("listing_missing"));
            }
            match status.as_deref() {
                // A CardTrader refusal reopens the scan row while its Pokoin
                // listing stays live: retry updates that listing in place.
                Some("active") | Some("inactive") | Some("paused") => {}
                other => {
                    return Err(ApiError::conflict(format!(
                        "Scan listing is {}; cannot finalize.",
                        other.unwrap_or("unknown")
                    ))
                    .with_code("listing_not_pending"))
                }
            }
            if let Some(id) = &listing_id {
                inserted_ids.push(id.clone());
                inserted_sources.push(source_listing_id);
            }
        }
        created.push(Created {
            item_id,
            listing_id,
            card_id: row
                .get("card_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            game: rules::item_game(row, batch_defaults),
            quantity: row.get("quantity").and_then(Value::as_i64).unwrap_or(0),
            row: row.clone(),
        });
    }
    tx.commit().await?;

    // Phase 2: ownership (Firestore) — accounts-owned writer via the seam.
    // Safe items live in Postgres `marketplace_safe_items` (written atomically in
    // Phase 3), keeping live-trade stock completely separate from Collection.
    let mut ownership_count = 0usize;
    if intent != "safe" && !created.is_empty() {
        let ownership_args: Vec<ScanOwnershipArgs> = created
            .iter()
            .map(|entry| ScanOwnershipArgs {
                uid: seller_uid.to_string(),
                row: entry.row.clone(),
                batch_id: batch_id.to_string(),
                listing_id: entry.listing_id.clone(),
            })
            .collect();
        match ownership.upsert_batch(ownership_args).await {
            Ok(done) => ownership_count = done,
            Err(error) => {
                rollback_created_listings(&pool, &inserted_ids, &inserted_sources).await;
                return Err(error);
            }
        }
    }

    // Phase 3: activate + mark submitted in one transaction (bulk SQL).
    let mut tx = pool.begin().await?;
    let batch = lock_batch(&mut tx, seller_uid, batch_id, false).await?;
    if batch.get("status").and_then(Value::as_str) == Some("submitted") {
        tx.commit().await?;
        return Ok(json!({
            "batch": rules::batch_view(&batch),
            "result": batch.get("submit_result").cloned().unwrap_or(Value::Null),
            "alreadySubmitted": true,
        }));
    }
    if batch.get("status").and_then(Value::as_str) != Some("open") {
        return Err(ApiError::conflict("This batch is closed.").with_code("batch_closed"));
    }
    for group_id in &pricing_groups {
        let found = sqlx::query(GROUP_LOCK_SQL)
            .bind(group_id)
            .bind(seller_uid)
            .fetch_optional(&mut *tx)
            .await?;
        if found.is_none() {
            return Err(pricing_group_unknown());
        }
    }
    let mut paused = 0usize;
    if write_pokoin && !created.is_empty() {
        let mut active_ids: Vec<uuid::Uuid> = Vec::new();
        let mut active_srcs: Vec<String> = Vec::new();
        let mut paused_ids: Vec<uuid::Uuid> = Vec::new();
        let mut paused_srcs: Vec<String> = Vec::new();
        for entry in &created {
            if let Some(listing_id) = &entry.listing_id {
                let uid = uuid::Uuid::parse_str(listing_id).map_err(|_| {
                    ApiError::conflict("Could not activate scan listing (invalid id).")
                        .with_code("listing_activate_failed")
                })?;
                let src = format!("scan:{}", entry.item_id);
                if rules::row_priced(&entry.row) {
                    active_ids.push(uid);
                    active_srcs.push(src);
                } else {
                    paused += 1;
                    paused_ids.push(uid);
                    paused_srcs.push(src);
                }
            }
        }
        if !active_ids.is_empty() {
            let n = sqlx::query(
                "update public.marketplace_user_listings as l
                    set status = 'active', updated_at = now()
                   from unnest($1::uuid[], $2::text[]) as u(id, src)
                  where l.id = u.id and l.source = 'pokoin_scan_batch' and l.source_listing_id = u.src and l.status in ('inactive', 'active')",
            )
            .bind(&active_ids)
            .bind(&active_srcs)
            .execute(&mut *tx)
            .await?
            .rows_affected() as usize;
            if n != active_ids.len() {
                return Err(
                    ApiError::conflict("Could not activate scan listing (not pending).")
                        .with_code("listing_activate_failed"),
                );
            }
        }
        if !paused_ids.is_empty() {
            let n = sqlx::query(
                "update public.marketplace_user_listings as l
                    set status = 'paused', updated_at = now()
                   from unnest($1::uuid[], $2::text[]) as u(id, src)
                  where l.id = u.id and l.source = 'pokoin_scan_batch' and l.source_listing_id = u.src and l.status in ('inactive', 'paused')",
            )
            .bind(&paused_ids)
            .bind(&paused_srcs)
            .execute(&mut *tx)
            .await?
            .rows_affected() as usize;
            if n != paused_ids.len() {
                return Err(
                    ApiError::conflict("Could not activate scan listing (not pending).")
                        .with_code("listing_activate_failed"),
                );
            }
        }
    }
    if intent == "safe" {
        for entry in &created {
            let row = &entry.row;
            let row_game = rules::item_game(row, batch_defaults);
            let foil = row
                .get("foil_state")
                .and_then(Value::as_str)
                .unwrap_or("standard");
            let price_opt = rules::row_f64(row, "price_pkn").filter(|v| v.is_finite() && *v > 0.0);
            sqlx::query(
                "insert into public.marketplace_safe_items (
                   owner_uid, card_id, marketplace_game, card_name, set_name,
                   collector_number, card_image_url, condition, language, foil_state,
                   reverse, first_edition, signed, altered, graded, grading_company,
                   grade, certification_id, quantity, trade_value_pkn, notes,
                   source, source_scan_batch_id, source_scan_item_id
                 ) values (
                   $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,'pokoin_scan_batch',$22::uuid,$23::uuid
                 )
                 on conflict (source_scan_item_id) where source_scan_item_id is not null do nothing",
            )
            .bind(seller_uid)
            .bind(&entry.card_id)
            .bind(&row_game)
            .bind(row.get("card_name").and_then(Value::as_str).unwrap_or(""))
            .bind(row.get("set_name").and_then(Value::as_str).unwrap_or(""))
            .bind(row.get("collector_number").and_then(Value::as_str).unwrap_or(""))
            .bind(row.get("image_url").and_then(Value::as_str).unwrap_or(""))
            .bind(row.get("condition").and_then(Value::as_str).unwrap_or("NM"))
            .bind(row.get("language").and_then(Value::as_str).unwrap_or("EN"))
            .bind(foil)
            .bind(foil == "reverse")
            .bind(row.get("first_edition") == Some(&Value::Bool(true)))
            .bind(row.get("signed") == Some(&Value::Bool(true)))
            .bind(row.get("altered") == Some(&Value::Bool(true)))
            .bind(row.get("graded") == Some(&Value::Bool(true)))
            .bind(row.get("grading_company").and_then(Value::as_str))
            .bind(row.get("grade").and_then(Value::as_str))
            .bind(row.get("certification_id").and_then(Value::as_str))
            .bind(entry.quantity.clamp(1, 999) as i32)
            .bind(price_opt)
            .bind(row.get("seller_comment").and_then(Value::as_str).unwrap_or(""))
            .bind(batch_id)
            .bind(&entry.item_id)
            .execute(&mut *tx)
            .await?;
            ownership_count += 1;
        }
    }
    if !created.is_empty() {
        let count_i64 = created.len() as i64;
        let bumped = sqlx::query(
            "update public.scan_batches
                set item_seq = item_seq + $2, updated_at = now()
              where id = $1::uuid
              returning item_seq",
        )
        .bind(batch_id)
        .bind(count_i64)
        .fetch_one(&mut *tx)
        .await?;
        let end_seq = pokoin_api_common::pg::number_i64(&bumped, "item_seq").unwrap_or(count_i64);
        let start_seq = end_seq - count_i64;
        let item_uuids: Vec<uuid::Uuid> = created
            .iter()
            .filter_map(|e| uuid::Uuid::parse_str(&e.item_id).ok())
            .collect();
        let listing_uuids: Vec<Option<uuid::Uuid>> = created
            .iter()
            .map(|e| {
                e.listing_id
                    .as_deref()
                    .and_then(|s| uuid::Uuid::parse_str(s).ok())
            })
            .collect();
        let seqs: Vec<i64> = (1..=count_i64).map(|k| start_seq + k).collect();
        sqlx::query(
            "update public.scan_items as i
                set status = 'submitted', listing_id = u.listing_id, seq = u.seq,
                    recognition = coalesce(recognition, '{}'::jsonb) - 'cardtraderError',
                    updated_at = now()
               from unnest($1::uuid[], $2::uuid[], $3::bigint[]) as u(id, listing_id, seq)
              where i.id = u.id",
        )
        .bind(&item_uuids)
        .bind(&listing_uuids)
        .bind(&seqs)
        .execute(&mut *tx)
        .await?;
    }
    // Every created listing joins the group its row is priced by.
    for group_id in &pricing_groups {
        let ids: Vec<uuid::Uuid> = created
            .iter()
            .filter(|entry| {
                row_pricing(&entry.row)
                    .get("groupId")
                    .and_then(Value::as_str)
                    == Some(group_id.as_str())
            })
            .filter_map(|entry| entry.listing_id.as_deref())
            .filter_map(|id| uuid::Uuid::parse_str(id).ok())
            .collect();
        if !ids.is_empty() {
            sqlx::query(GROUP_MEMBERS_SQL)
                .bind(seller_uid)
                .bind(group_id)
                .bind(&ids)
                .execute(&mut *tx)
                .await?;
        }
    }
    // What the desk prices after submit: each created listing and its pricing.
    let row_pricings: Vec<Value> = created
        .iter()
        .filter_map(|entry| {
            let chosen = row_pricing(&entry.row);
            let listing = entry.listing_id.as_ref()?;
            (!chosen.is_null()).then(|| {
                let mut out = json!({ "listingId": listing, "itemId": entry.item_id, "priced": rules::row_priced(&entry.row) });
                if let (Some(out), Some(chosen)) = (out.as_object_mut(), chosen.as_object()) {
                    out.extend(chosen.clone());
                }
                out
            })
        })
        .collect();
    let result = json!({
        "intent": intent,
        "targets": targets,
        "pricing": pricing,
        "rowPricing": row_pricings,
        "paused": paused,
        "listings": if write_pokoin { created.len() } else { 0 },
        "ownership": ownership_count,
        "cards": created.iter().map(|entry| entry.quantity).sum::<i64>(),
        "created": created.iter().map(|entry| json!({
            "itemId": entry.item_id,
            "listingId": entry.listing_id,
            "cardId": entry.card_id,
            "quantity": entry.quantity,
            "ownershipId": format!("scan:{}", entry.item_id),
        })).collect::<Vec<_>>(),
        "submitKey": key,
    });
    // (item id, listing id, game, scan row) for the CardTrader push after commit.
    // Unpriced rows wait for their price: CardTrader cannot list at 0.
    let created_rows: Vec<(String, Option<String>, String, Value)> = created
        .iter()
        .filter(|entry| rules::row_priced(&entry.row))
        .map(|entry| {
            (
                entry.item_id.clone(),
                entry.listing_id.clone(),
                entry.game.clone(),
                entry.row.clone(),
            )
        })
        .collect();
    let updated = sqlx::query(
        "update public.scan_batches
           set status = 'submitted', submit_key = $2, submit_result = $3, submitted_at = now(), updated_at = now()
         where id = $1::uuid returning *",
    )
    .bind(batch_id)
    .bind(&key)
    .bind(sqlx::types::Json(&result))
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let mut result = result;
    let cardtrader = if intent == "list" && targets.get("cardtrader") == Some(&Value::Bool(true)) {
        let pushed = start_cardtrader_push_for_batch(
            db.clone(),
            pool.clone(),
            batch_id.to_string(),
            seller_uid.to_string(),
            created_rows,
            result.clone(),
        )
        .await;
        result["cardtrader"] = pushed.clone();
        if let Err(error) = sqlx::query("update public.scan_batches set submit_result = $2, updated_at = now() where id = $1::uuid")
            .bind(batch_id)
            .bind(sqlx::types::Json(&result))
            .execute(&pool)
            .await
        {
            tracing::error!(message = %error, "scan submit cardtrader result persist skipped");
        }
        pushed
    } else {
        json!({"ok": true, "skipped": true, "reason": "not_requested"})
    };
    let pending_ct = cardtrader.get("pending") == Some(&Value::Bool(true));
    let refused = cardtrader
        .get("errors")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let batch_row = if !pending_ct && !refused.is_empty() {
        reopen_cardtrader_refusals(&pool, seller_uid, batch_id, &refused).await?;
        sqlx::query("select * from public.scan_batches where id = $1::uuid")
            .bind(batch_id)
            .fetch_one(&pool)
            .await?
    } else {
        if !pending_ct {
            end_batch_sessions(&pool, batch_id).await?;
        }
        updated
    };
    let mut batch_json = rules::batch_view(&row_value(&batch_row));
    if let Some(obj) = batch_json.as_object_mut() {
        obj.insert("submitResult".into(), result.clone());
    }
    Ok(json!({
        "batch": batch_json,
        "result": result,
        "alreadySubmitted": false,
        "cardtrader": cardtrader,
    }))
}

const CARDTRADER_SUBMIT_SYNC_MAX: usize = 5;
const CARDTRADER_SUBMIT_CONCURRENCY: usize = 4;

async fn end_batch_sessions(pool: &PgPool, batch_id: &str) -> ApiResult<()> {
    let mut tx = pool.begin().await?;
    let sessions = sqlx::query(END_BATCH_SESSIONS_SQL)
        .bind(batch_id)
        .fetch_all(&mut *tx)
        .await?;
    for session in sessions {
        let id: String = session.try_get("id")?;
        let _ = end_session_row(&mut tx, &id, "completed").await?;
    }
    tx.commit().await?;
    Ok(())
}

/// CardTrader refused some rows after Pokoin listed them: put those scan
/// items back to `active` with the refusal on `recognition.cardtraderError`,
/// and reopen the batch so the seller can edit and retry.
async fn reopen_cardtrader_refusals(
    pool: &PgPool,
    seller_uid: &str,
    batch_id: &str,
    errors: &[Value],
) -> ApiResult<()> {
    let mut named: Vec<(String, String)> = Vec::new();
    let mut unnamed_reason = String::new();
    for error in errors {
        let reason = error
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("CardTrader refused this card.")
            .to_string();
        match error.get("itemId").and_then(Value::as_str) {
            Some(id) if !id.is_empty() => named.push((id.to_string(), reason)),
            _ => unnamed_reason = reason,
        }
    }
    if named.is_empty() && !unnamed_reason.is_empty() {
        let rows = sqlx::query(
            "select id::text as id from public.scan_items where batch_id = $1::uuid and status = 'submitted'",
        )
        .bind(batch_id)
        .fetch_all(pool)
        .await?;
        for row in rows {
            named.push((row.try_get::<String, _>("id")?, unnamed_reason.clone()));
        }
    }
    if named.is_empty() {
        return Ok(());
    }
    for (item_id, reason) in &named {
        sqlx::query(
            "update public.scan_items
                set status = 'active',
                    recognition = coalesce(recognition, '{}'::jsonb) || jsonb_build_object('cardtraderError', $3::text),
                    updated_at = now()
              where id = $1::uuid and batch_id = $2::uuid and seller_uid = $4",
        )
        .bind(item_id)
        .bind(batch_id)
        .bind(reason)
        .bind(seller_uid)
        .execute(pool)
        .await?;
    }
    sqlx::query(
        "update public.scan_batches
            set status = 'open', submitted_at = null, updated_at = now()
          where id = $1::uuid and seller_uid = $2",
    )
    .bind(batch_id)
    .bind(seller_uid)
    .execute(pool)
    .await?;
    Ok(())
}

fn build_scan_ct_listing(
    listing_id: Option<&str>,
    row: &Value,
    channel_code: &str,
    game: &str,
) -> Value {
    let mut listing = json!({
        "marketplaceGame": game,
        "cardId": row.get("card_id").cloned().unwrap_or(Value::Null),
        "pricePkn": row.get("price_pkn").cloned().unwrap_or(Value::Null),
        "quantityAvailable": row.get("quantity").cloned().unwrap_or(Value::Null),
        "condition": row.get("condition").cloned().unwrap_or(Value::Null),
        "language": row.get("language").cloned().unwrap_or(Value::Null),
        "signed": row.get("signed").cloned().unwrap_or(Value::Null),
        "reverse": row.get("foil_state").and_then(Value::as_str) == Some("reverse"),
        "firstEdition": row.get("first_edition").cloned().unwrap_or(Value::Null),
        "foilState": row.get("foil_state").cloned().unwrap_or(Value::Null),
        "graded": row.get("graded").cloned().unwrap_or(Value::Null),
        "altered": row.get("altered").cloned().unwrap_or(Value::Null),
        "sellerComment": row.get("seller_comment").cloned().unwrap_or(Value::Null),
        "photoUrls": json!(rules::row_photo_urls(row)),
        "ctChannel": channel_code,
    });
    if let Some(id) = listing_id {
        listing["id"] = json!(id);
    }
    listing
}

/// Push created scan listings to CardTrader in parallel chunks of 4 using a
/// single pre-decrypted token. For batches > 5 cards, returns immediately with
/// `pending: true` and runs the parallel push in a background task that updates
/// `scan_batches.submit_result.cardtrader` with live `{ done, total, succeeded, failed }`
/// progress after every chunk.
async fn start_cardtrader_push_for_batch(
    db: DbPools,
    writer: PgPool,
    batch_id: String,
    seller_uid: String,
    created: Vec<(String, Option<String>, String, Value)>,
    base_result: Value,
) -> Value {
    use crate::cardtrader::{client::CardTraderClient, integration};
    let total = created.len();
    if total == 0 {
        return json!({
            "ok": true,
            "pending": false,
            "total": 0,
            "done": 0,
            "succeeded": 0,
            "failed": 0,
            "productIds": [],
        });
    }
    let Some(fs) = crate::firebase::FirestoreRest::from_env() else {
        return json!({
            "ok": false,
            "pending": false,
            "total": total,
            "done": total,
            "succeeded": 0,
            "failed": total,
            "productIds": [],
            "errors": [{"itemId": Value::Null, "error": "Firebase Admin credentials are not configured."}],
        });
    };
    let doc = match integration::read_pricing_doc(&fs, &seller_uid).await {
        Ok(doc) => doc,
        Err(err) => {
            return json!({
                "ok": false,
                "pending": false,
                "total": total,
                "done": total,
                "succeeded": 0,
                "failed": total,
                "productIds": [],
                "errors": [{"itemId": Value::Null, "error": if err.message.is_empty() { "Could not read CardTrader integration.".to_string() } else { err.message }}],
            });
        }
    };
    if integration::is_one_day_ready_integration(&doc) {
        return json!({
            "ok": false,
            "pending": false,
            "total": total,
            "done": total,
            "succeeded": 0,
            "failed": total,
            "productIds": [],
            "errors": [{"itemId": Value::Null, "error": "CardTrader 1-Day Ready accounts are stocked by CardTrader. List this card on Pokoin only."}],
        });
    }
    let channel = crate::ct_fees::resolve_seller_channel_pool(&writer, &doc.data).await;
    let channel_code = channel.code().to_string();
    let token = match integration::decrypt_integration_token(&fs, &seller_uid).await {
        Ok(tok) => tok,
        Err(err) => {
            return json!({
                "ok": false,
                "pending": false,
                "total": total,
                "done": total,
                "succeeded": 0,
                "failed": total,
                "productIds": [],
                "errors": [{"itemId": Value::Null, "error": if err.message.is_empty() { "CardTrader API token missing or unreadable.".to_string() } else { err.message }}],
            });
        }
    };

    if total <= CARDTRADER_SUBMIT_SYNC_MAX {
        let ct = CardTraderClient::new();
        return run_cardtrader_push_chunks(
            &db,
            &writer,
            &ct,
            &batch_id,
            &seller_uid,
            &token,
            &channel_code,
            &created,
            None,
        )
        .await;
    }

    let initial = json!({
        "ok": true,
        "pending": true,
        "total": total,
        "done": 0,
        "succeeded": 0,
        "failed": 0,
        "productIds": [],
    });

    let mut bg_result = base_result;
    bg_result["cardtrader"] = initial.clone();
    tokio::spawn(async move {
        let ct = CardTraderClient::new();
        let final_state = run_cardtrader_push_chunks(
            &db,
            &writer,
            &ct,
            &batch_id,
            &seller_uid,
            &token,
            &channel_code,
            &created,
            Some(&mut bg_result),
        )
        .await;
        bg_result["cardtrader"] = final_state.clone();
        if let Err(error) = sqlx::query(
            "update public.scan_batches set submit_result = $2, updated_at = now() where id = $1::uuid",
        )
        .bind(&batch_id)
        .bind(sqlx::types::Json(&bg_result))
        .execute(&writer)
        .await
        {
            tracing::error!(batch_id = %batch_id, message = %error, "scan submit bg cardtrader final persist failed");
        }
        let refused = final_state
            .get("errors")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if !refused.is_empty() {
            if let Err(error) =
                reopen_cardtrader_refusals(&writer, &seller_uid, &batch_id, &refused).await
            {
                tracing::error!(batch_id = %batch_id, message = %error, "scan submit bg cardtrader refusal reopen failed");
            }
        } else if let Err(error) = end_batch_sessions(&writer, &batch_id).await {
            tracing::error!(batch_id = %batch_id, message = %error, "scan submit bg session end failed");
        }
    });

    initial
}

async fn load_scan_blueprint_properties(
    db: &DbPools,
    created: &[(String, Option<String>, String, Value)],
) -> std::collections::HashMap<(String, i64), Vec<Value>> {
    use crate::cardtrader::{link, push};
    let mut by_game: std::collections::HashMap<String, Vec<i64>> = std::collections::HashMap::new();
    for (_, _, game, row) in created {
        if game == "pokemon" {
            continue;
        }
        let card_id = row
            .get("card_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(blueprint) = push::blueprint(card_id) {
            by_game.entry(game.clone()).or_default().push(blueprint);
        }
    }
    let mut out = std::collections::HashMap::new();
    for (game, mut ids) in by_game {
        ids.sort_unstable();
        ids.dedup();
        let Some(sql) = link::blueprint_properties_sql(&game) else {
            continue;
        };
        match db.query(&game, &sql, &[json!(ids)]).await {
            Ok(found) => {
                for row in found {
                    let id = row
                        .get("id")
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse::<i64>().ok());
                    let properties = row
                        .get("editable_properties")
                        .and_then(Value::as_array)
                        .cloned();
                    if let (Some(id), Some(properties)) = (id, properties) {
                        out.insert((game.clone(), id), properties);
                    }
                }
            }
            Err(error) => {
                tracing::warn!(game, error = %error.message, "scan submit blueprint properties unavailable");
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
async fn run_cardtrader_push_chunks(
    db: &DbPools,
    writer: &PgPool,
    ct: &crate::cardtrader::client::CardTraderClient,
    batch_id: &str,
    seller_uid: &str,
    token: &str,
    channel_code: &str,
    created: &[(String, Option<String>, String, Value)],
    mut persist_result: Option<&mut Value>,
) -> Value {
    use crate::cardtrader::push;
    let blueprints = load_scan_blueprint_properties(db, created).await;
    let total = created.len();
    let mut product_ids = Vec::with_capacity(total);
    let mut errors = Vec::new();
    let mut done = 0usize;

    for chunk in created.chunks(CARDTRADER_SUBMIT_CONCURRENCY) {
        let futs: Vec<_> = chunk
            .iter()
            .map(|(item_id, listing_id, game, row)| {
                let listing = build_scan_ct_listing(listing_id.as_deref(), row, channel_code, game);
                let editable = if game == "pokemon" {
                    None
                } else {
                    let card_id = row
                        .get("card_id")
                        .and_then(Value::as_str)
                        .unwrap_or_default();
                    push::blueprint(card_id)
                        .and_then(|bp| blueprints.get(&(game.clone(), bp)))
                        .map(Vec::as_slice)
                };
                let item_id = item_id.clone();
                async move {
                    let res = push::push_and_link_with_token_for(
                        ct, writer, seller_uid, token, &listing, editable,
                    )
                    .await;
                    (item_id, res)
                }
            })
            .collect();
        let outcomes = futures_util::future::join_all(futs).await;
        for (item_id, outcome) in outcomes {
            done += 1;
            match outcome {
                Ok(pushed) => product_ids.push(pushed.get("productId").cloned().unwrap_or(Value::Null)),
                Err(error) => errors.push(json!({
                    "itemId": item_id,
                    "error": if error.message.is_empty() { "CardTrader create failed.".to_string() } else { error.message },
                })),
            }
        }
        if let Some(ref mut result_json) = persist_result {
            let mut progress = json!({
                "ok": errors.is_empty(),
                "pending": done < total,
                "total": total,
                "done": done,
                "succeeded": product_ids.len(),
                "failed": errors.len(),
                "productIds": product_ids,
            });
            if !errors.is_empty() {
                progress["errors"] = Value::Array(errors.clone());
            }
            (*result_json)["cardtrader"] = progress;
            if let Err(error) = sqlx::query(
                "update public.scan_batches set submit_result = $2, updated_at = now() where id = $1::uuid",
            )
            .bind(batch_id)
            .bind(sqlx::types::Json(&**result_json))
            .execute(writer)
            .await
            {
                tracing::warn!(batch_id = %batch_id, done = done, total = total, message = %error, "scan submit bg cardtrader progress persist skipped");
            }
        }
    }

    let mut out = json!({
        "ok": errors.is_empty(),
        "pending": false,
        "total": total,
        "done": done,
        "succeeded": product_ids.len(),
        "failed": errors.len(),
        "productIds": product_ids,
    });
    if !errors.is_empty() {
        out["errors"] = Value::Array(errors);
    }
    out
}

/// Listing location with the box slot suffix (`listingLocationOf`).
#[allow(dead_code)]
async fn scan_listing_location(db: &DbPools, row: &Value, batch_id: &str) -> String {
    let location = row
        .get("location")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if location.is_empty() {
        return location;
    }
    let Ok(active) = active_items(db, batch_id).await else {
        return location;
    };
    let slots = rules::box_slots(&active);
    let id = row.get("id").and_then(Value::as_str).unwrap_or_default();
    match slots.get(id) {
        Some(slot) => format!(
            "{location}{}",
            rules::slot_text(
                slot,
                slot.get("stackSize").and_then(Value::as_i64).unwrap_or(1)
            )
        ),
        None => location,
    }
}

#[allow(dead_code)]
async fn active_items(db: &DbPools, batch_id: &str) -> ApiResult<Vec<Value>> {
    let pool = writer(db).await?;
    let rows = sqlx::query(
        "select id, location, quantity, defaults_snapshot from public.scan_items
          where batch_id = $1::uuid and status = 'active' order by position",
    )
    .bind(batch_id)
    .fetch_all(&pool)
    .await?;
    Ok(rows.iter().map(row_value).collect())
}

/// `normalizeTargets`.
pub fn normalize_targets(raw: &Value) -> Value {
    let pokoin = match raw.get("pokoin") {
        Some(Value::Bool(false)) => false,
        Some(Value::String(text)) if text == "false" => false,
        Some(Value::Number(number)) if number.as_i64() == Some(0) => false,
        Some(_) => true,
        None => true,
    };
    let cardtrader = match raw.get("cardtrader") {
        Some(Value::Bool(true)) => true,
        Some(Value::String(text)) if text == "true" => true,
        Some(Value::Number(number)) if number.as_i64() == Some(1) => true,
        _ => false,
    };
    if !pokoin && !cardtrader {
        json!({"pokoin": true, "cardtrader": false})
    } else {
        json!({"pokoin": pokoin, "cardtrader": cardtrader})
    }
}

/// Dispatch one `/api/scan-batch` POST action.
pub async fn mutate_batch(
    db: &DbPools,
    ownership: &dyn ScanOwnership,
    seller_uid: &str,
    batch_id: &str,
    action: &str,
    payload: &Value,
) -> ApiResult<Value> {
    let item_id = payload
        .get("itemId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match action {
        "defaults" => {
            let defaults = payload
                .get("defaults")
                .cloned()
                .unwrap_or_else(|| payload.clone());
            set_defaults(db, seller_uid, batch_id, &defaults).await
        }
        "item" => {
            let patch = payload
                .get("patch")
                .cloned()
                .unwrap_or_else(|| payload.clone());
            // The desk sends the guard inside `patch` (market/src/scan-api.js);
            // a top-level `true` stays accepted.
            let flag = |value: &Value| value.get("onlyIfEmptyPrice") == Some(&Value::Bool(true));
            let guard = flag(&patch) || flag(payload);
            patch_item(db, seller_uid, item_id, &patch, guard).await
        }
        "items" => {
            let edits = payload.get("edits").cloned().unwrap_or_else(|| json!([]));
            bulk_patch_items(db, seller_uid, batch_id, &edits)
                .await
                .map_err(|error| *error)
        }
        "add" => add_manual(db, seller_uid, batch_id, payload).await,
        "remove" => set_status(db, seller_uid, item_id, "active", "removed").await,
        "restore" => set_status(db, seller_uid, item_id, "removed", "active").await,
        "duplicate" => duplicate_item(db, seller_uid, item_id).await,
        "unmerge" => unmerge_item(db, seller_uid, item_id).await,
        "rename" => {
            let title = payload
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default();
            rename_batch(db, seller_uid, batch_id, title).await
        }
        "discard" => discard_batch(db, seller_uid, batch_id).await,
        "submit" => {
            let submit_key = payload
                .get("submitKey")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let seller_name = payload
                .get("sellerName")
                .and_then(Value::as_str)
                .unwrap_or("Pokoin seller");
            let intent = payload
                .get("intent")
                .and_then(Value::as_str)
                .unwrap_or("list");
            let targets = payload
                .get("targets")
                .cloned()
                .unwrap_or_else(|| json!({"pokoin": true, "cardtrader": false}));
            submit_batch(
                db,
                ownership,
                seller_uid,
                batch_id,
                submit_key,
                seller_name,
                intent,
                &targets,
            )
            .await
        }
        _ => Err(ApiError::bad_request("Unknown batch action.")),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        bucket, pairing_identity, session_id_of, session_rank, CLAIM_PAIRING_SQL,
        CONSUME_PAIRING_SQL, CREATE_BATCH_LOCK_SQL, END_BATCH_SESSIONS_SQL, LOCK_OWN_BATCH_SQL,
        MAX_OPEN_BATCHES, RETARGET_SESSION_SQL,
    };
    use serde_json::json;

    /// The live shape of the scan tables, the same dump the database tests
    /// rebuild with.
    const SCAN_SCHEMA: &str = include_str!("../tests/fixtures/scan_schema.sql");

    fn table_columns(table: &str) -> Vec<String> {
        let head = format!("CREATE TABLE public.{table} (");
        let start = SCAN_SCHEMA
            .find(&head)
            .unwrap_or_else(|| panic!("{head} is in the dump"));
        let body = &SCAN_SCHEMA[start..];
        let end = body
            .find("\n);")
            .unwrap_or_else(|| panic!("no end to {table}"));
        body[..end]
            .lines()
            .skip(1)
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("CONSTRAINT"))
            .filter_map(|line| line.split_whitespace().next())
            .map(str::to_string)
            .collect()
    }

    /// The columns an `update … set a = …, b = …` statement writes.
    fn set_columns(sql: &str) -> Vec<String> {
        let lower = sql.to_ascii_lowercase();
        let start = lower.find(" set ").map(|at| at + 5).expect("a set clause");
        let rest = &lower[start..];
        let stop = rest
            .find(" where ")
            .or_else(|| rest.find(" returning "))
            .unwrap_or(rest.len());
        rest[..stop]
            .split(',')
            .filter_map(|part| part.split('=').next().map(str::trim))
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn the_tab_switch_writes_only_columns_the_table_has() {
        let columns = table_columns("scan_sessions");
        assert!(
            !columns.iter().any(|name| name.as_str() == "updated_at"),
            "public.scan_sessions has no updated_at: writing one made every tab switch a 500"
        );
        let written = set_columns(RETARGET_SESSION_SQL);
        assert_eq!(
            written,
            vec![
                "batch_id".to_string(),
                "version".to_string(),
                "last_activity_at".to_string()
            ],
            "the switch repoints the tab, bumps the version and stamps the activity"
        );
        for name in &written {
            assert!(
                columns.contains(name),
                "{name} is not a column of public.scan_sessions"
            );
        }
    }

    #[test]
    fn one_tabs_submit_or_discard_ends_only_its_own_sessions() {
        let columns = table_columns("scan_sessions");
        assert!(
            END_BATCH_SESSIONS_SQL.contains("where batch_id = $1::uuid and status <> 'ended'"),
            "a tab's submit or discard ends its own sessions, never another tab's"
        );
        for name in ["id", "batch_id", "status"] {
            assert!(
                columns.contains(&name.to_string()),
                "{name} is not a column of public.scan_sessions"
            );
        }
    }

    #[test]
    fn a_connected_session_outranks_a_waiting_one() {
        let connected = json!({ "id": "s1", "status": "connected" });
        let waiting = json!({ "id": "s2", "status": "waiting" });
        assert!(
            session_rank(&connected) > session_rank(&waiting),
            "the desk must not drop a phone that is paired"
        );
        assert_eq!(
            session_rank(&waiting),
            session_rank(&json!({ "status": "ended" }))
        );
        assert_eq!(session_id_of(&connected), "s1");
        assert_eq!(session_id_of(&json!({ "status": "waiting" })), "");
    }

    /// This module's own source, for the invariants no database can show.
    const STORE_SOURCE: &str = include_str!("scan_store.rs");

    /// One function's body, from its `async fn name(` to the next one.
    fn fn_body(name: &str) -> &str {
        let head = format!("async fn {name}(");
        let start = STORE_SOURCE
            .find(&head)
            .unwrap_or_else(|| panic!("{head} is in the source"));
        let rest = &STORE_SOURCE[start..];
        let end = [rest.find("\nasync fn "), rest.find("\npub async fn ")]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(rest.len());
        &rest[..end]
    }

    /// The one canonical lock order: a transaction that locks both tables takes
    /// `scan_batches` first and `scan_sessions` second, so a phone scan crossing
    /// a tab switch cannot take them the other way round and deadlock (S-P1-2).
    #[test]
    fn a_session_and_its_batch_are_always_locked_batch_first() {
        let locked = fn_body("lock_phone_session");
        let probed = locked
            .find("session_for_token(conn, token, false)")
            .expect("the session is read unlocked to learn its batch");
        let batch = locked.find("lock_batch(").expect("the batch is locked");
        let session = locked
            .find("session_for_token(conn, token, true)")
            .expect("the session is locked after it");
        assert!(probed < batch && batch < session, "batch, then session");
        assert!(
            locked.contains(r#"session["batch_id"].as_str().unwrap_or_default() == batch_id"#),
            "the locked session is re-checked against the batch the lock was taken on"
        );
        assert!(
            locked.contains("for _ in 0..2"),
            "a retarget mid-flight is retried once, not written through"
        );

        // Both phone paths that touch two tables go through it.
        for name in ["ingest_scan", "phone_set_defaults"] {
            let path = fn_body(name);
            assert!(
                path.contains("lock_phone_session("),
                "{name} locks the two tables the one way"
            );
            assert!(
                !path.contains("session_for_token(&mut tx, token, true)"),
                "{name} no longer locks the session on its own"
            );
        }
        // A heartbeat and a leave touch the session only, so they hold no second
        // order to keep.
        for name in ["heartbeat", "leave"] {
            assert!(
                !fn_body(name).contains("lock_batch("),
                "{name} locks no batch, so its session lock cannot cross one"
            );
        }
        // The tab switch keeps the same order it always did.
        let switched = fn_body("switch_session_batch");
        assert!(
            switched.find("lock_batch(").unwrap_or(usize::MAX)
                < switched.find("lock_session(").unwrap_or(0),
            "the switch locks the batch before the session"
        );
    }

    /// The open-tab cap is one step with its insert, under a lock the seller's own
    /// uid keys (S-P2-5): two tabs opened together used to both count 19 and both
    /// land.
    #[test]
    fn the_open_tab_cap_and_its_insert_are_one_locked_step() {
        assert_eq!(MAX_OPEN_BATCHES, 20);
        assert!(
            CREATE_BATCH_LOCK_SQL.contains("pg_advisory_xact_lock"),
            "the lock lives as long as the transaction"
        );
        assert!(
            CREATE_BATCH_LOCK_SQL.contains("'scan_batch_create:' || $1"),
            "the lock is keyed by the seller, so one never queues behind another"
        );
        let body = fn_body("create_batch");
        let begin = body.find("pool.begin()").expect("one transaction");
        let lock = body.find("CREATE_BATCH_LOCK_SQL").expect("the lock");
        let count = body
            .find("select count(*) from public.scan_batches")
            .expect("the cap");
        let insert = body
            .find("insert into public.scan_batches")
            .expect("the insert");
        let commit = body.find("tx.commit()").expect("the commit");
        assert!(
            begin < lock && lock < count && count < insert && insert < commit,
            "lock, count, insert and commit are one step"
        );
        assert!(
            body.contains("&mut *tx"),
            "the cap and the insert run inside it"
        );
    }

    #[test]
    fn a_rate_bucket_never_carries_the_raw_identity() {
        let ip = bucket("scan-pair-fail-ip", "203.0.113.9");
        assert!(ip.starts_with("pokoin:rl:v1:scan-pair-fail-ip:"));
        // Anything with SELECT on scan_rate_limits could read a raw IP back out.
        assert!(!ip.contains("203.0.113.9"));
        assert_eq!(ip, bucket("scan-pair-fail-ip", "203.0.113.9"));
        assert_ne!(ip, bucket("scan-pair-fail-ip", "203.0.113.10"));
        // The fail and try windows of one caller are separate, as are the per-IP
        // and the global window.
        assert_ne!(ip, bucket("scan-pair-try-ip", "203.0.113.9"));
        assert_ne!(
            bucket("scan-pair-fail-global", "all"),
            bucket("scan-pair-fail-ip", "all")
        );
        // One IPv6 /64 is one caller, a different /64 is not.
        let same = bucket("scan-pair-fail-ip", "2001:db8:1:2::9");
        assert_eq!(bucket("scan-pair-fail-ip", "2001:db8:1:2::1"), same);
        assert_ne!(bucket("scan-pair-fail-ip", "2001:db8:1:3::1"), same);
    }

    #[test]
    fn an_unresolved_ip_is_limited_per_code_instead_of_globally() {
        assert_eq!(
            pairing_identity("203.0.113.9", "1234", "secret"),
            "203.0.113.9"
        );
        assert_eq!(
            pairing_identity("  203.0.113.9 ", "1234", ""),
            "203.0.113.9"
        );
        // Empty and "unknown" both mean "the edge could not resolve a peer". They
        // must fall back to the code being claimed, or a single flood of anonymous
        // claims would pair-lock every other seller out of Scan Connect.
        for unresolved in ["", "   ", "unknown"] {
            for scope in ["scan-pair-fail-ip", "scan-pair-try-ip"] {
                let a = bucket(scope, &pairing_identity(unresolved, "1234", ""));
                let b = bucket(scope, &pairing_identity(unresolved, "5678", ""));
                assert_ne!(a, b, "{scope} collapsed two anonymous callers");
            }
        }
        assert_eq!(
            pairing_identity("unknown", "", "aB3_-cD4eF5"),
            "qr:aB3_-cD4eF5"
        );
        // Nothing to key on at all is still one named bucket, not an empty one.
        assert_eq!(pairing_identity("", "", ""), "pair-without-identity");
    }

    #[test]
    fn a_pairing_is_consumed_only_after_its_session_passes() {
        let claim = CLAIM_PAIRING_SQL.to_ascii_lowercase();
        // A delete before the session gates ran burned a code the seller still had.
        assert!(
            claim.starts_with("select"),
            "the claim reads the pairing first"
        );
        assert!(
            !claim.contains("delete"),
            "the delete is CONSUME_PAIRING_SQL"
        );
        assert!(
            claim.contains("for update"),
            "two tabs cannot connect on one code"
        );
        assert!(
            claim.contains("join public.scan_sessions s"),
            "the gated row"
        );
        assert!(
            claim.contains("b.status = 'open'"),
            "a closed batch is no claim"
        );
        assert!(
            claim.contains("p.expires_at > now()"),
            "an expired code is no claim"
        );
        assert!(
            claim.contains("order by p.created_at desc"),
            "newest pairing first"
        );
        assert!(claim.contains("limit 1"), "one pairing is claimed per call");

        let consume = CONSUME_PAIRING_SQL.to_ascii_lowercase();
        assert!(consume.contains("delete from public.scan_pairings"));
        // By id, so the same PIN on another session survives this claim.
        assert!(
            consume.contains("where id = $1::uuid"),
            "only the matched row goes"
        );
        assert!(
            !consume.contains("pin"),
            "deleting by pin burns a sibling's code"
        );
    }

    #[test]
    fn a_batch_is_only_ever_locked_through_its_owner() {
        let lock = LOCK_OWN_BATCH_SQL.to_ascii_lowercase();
        assert!(lock.contains("where id = $1::uuid and seller_uid = $2"));
        assert!(lock.ends_with("for update"));
    }
}
