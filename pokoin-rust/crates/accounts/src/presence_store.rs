//! Storage for [`crate::domain::presence`]: the `public.member_presence` rows
//! and the per-process memory around them.
//!
//! One table, two statements and a batched read. Everything here is allowed to
//! fail: a missing table, a pool that is not configured, a statement slower than
//! [`READ_TIMEOUT_MS`] all end the same way, with the caller told "unknown" and
//! the conversation answering exactly as it did before presence existed. Nothing
//! in this module makes a chat request wait longer than its own timeout, and
//! nothing in it returns an error to a chat handler.
//!
//! The write path is deliberately two-deep: a process-local ledger skips a
//! member written less than [`WRITE_INTERVAL_MS`] ago, and the statement itself
//! refuses an update whose stored instant is younger than that, so two API
//! processes cannot write one member twice a minute either. A write that did not
//! happen leaves no ledger mark, and one write at a time is ever in flight, so a
//! struggling database costs presence and never the request it rode in on. The
//! read path is two-deep as well: [`READ_CACHE_TTL_MS`] of memory per member,
//! then one primary-key lookup for every member a response needs — and a read
//! that fails answers nothing unless memory already knows who the viewer is.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::domain::presence::{
    self, Cache, Ledger, Seen, MEMORY_LIMIT, READ_TIMEOUT_MS, WRITE_TIMEOUT_MS,
};
use crate::error::{ApiError, Result};
use crate::sql::{row_i64, MarketplaceDb, SqlError, SqlParam};
use crate::state::DomainState;

/// The last instant a member was written from this process.
fn ledger() -> &'static Mutex<Ledger> {
    static LEDGER: OnceLock<Mutex<Ledger>> = OnceLock::new();
    LEDGER.get_or_init(|| Mutex::new(Ledger::with_limit(MEMORY_LIMIT)))
}

/// The rows this process read recently.
fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Cache::with_limit(MEMORY_LIMIT)))
}

/// Both maps hold throttling only: a writer that panicked while holding one has
/// cost at most a repeated statement, so the map is used rather than the request
/// being failed over it.
fn lock_ledger() -> MutexGuard<'static, Ledger> {
    ledger()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn lock_cache() -> MutexGuard<'static, Cache> {
    cache()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The last moment a failure was logged; keeps a database that is down from
/// adding a line per chat request.
static WARNED_AT_MS: AtomicI64 = AtomicI64::new(0);

/// Presence writes running in this process. The writer pool is two connections
/// wide, and a write that outruns them is a write that makes members' real
/// requests wait for a connection, so one is the whole allowance: a busy or
/// broken database costs presence, never the request.
const WRITE_SLOTS: i64 = 1;
static WRITE_TAKEN: AtomicI64 = AtomicI64::new(0);

/// Take the one write slot, if it is free.
fn claim_write() -> bool {
    loop {
        let taken = WRITE_TAKEN.load(Ordering::Relaxed);
        if taken >= WRITE_SLOTS {
            return false;
        }
        if WRITE_TAKEN
            .compare_exchange_weak(taken, taken + 1, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            return true;
        }
    }
}

fn warn(now_ms: i64, error: &str) {
    let previous = WARNED_AT_MS.load(Ordering::Relaxed);
    if !presence::warn_due(previous, now_ms) {
        return;
    }
    if WARNED_AT_MS
        .compare_exchange(previous, now_ms, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    tracing::warn!(error = %error, "member presence is unavailable");
}

/// The `where uid = any($1)` read: one statement for a whole conversation list.
const SELECT_ROWS: &str = "select uid, \
     floor(extract(epoch from last_seen_at) * 1000)::bigint as last_seen_ms, visible \
     from public.member_presence where uid = any($1)";

/// One "seen now" per member per interval, newest wins, and the member's own
/// visibility choice is never touched by it. `returning uid` says whether the
/// row moved: a write skipped by the guard answers with no row.
const UPSERT_SEEN: &str = "insert into public.member_presence (uid, last_seen_at) \
     values ($1, to_timestamp($2::double precision / 1000.0)) \
     on conflict (uid) do update set last_seen_at = excluded.last_seen_at \
     where member_presence.last_seen_at < excluded.last_seen_at - interval '60 seconds' \
     returning uid";

/// The account switch. An insert also stamps the instant, because saving the
/// switch is itself a moment the member was on the site.
const UPSERT_VISIBLE: &str = "insert into public.member_presence (uid, last_seen_at, visible) \
     values ($1, to_timestamp($2::double precision / 1000.0), $3) \
     on conflict (uid) do update set visible = excluded.visible";

/// Write `uid` as seen at `now_ms`. Returns whether the row changed: `false` is
/// the statement's own one-per-interval skip, not a failure.
pub async fn write_seen(
    db: &MarketplaceDb,
    uid: &str,
    now_ms: i64,
) -> std::result::Result<bool, SqlError> {
    let rows = db
        .query_json(
            UPSERT_SEEN,
            &[SqlParam::Text(uid.to_string()), SqlParam::Int(now_ms)],
        )
        .await?;
    Ok(!rows.is_empty())
}

/// Remember that `uid` is active now, at most once per member per interval, and
/// never from the request itself: the statement runs on its own task, so a slow
/// or missing table cannot add to the chat latency. A write that did not happen
/// leaves no mark in the ledger, so the member's next call tries again — with a
/// 5 second limit on a statement nobody is waiting for, waiting a minute to retry
/// would keep a member at unknown long after the database came back.
fn touch(db: MarketplaceDb, uid: &str, now_ms: i64) {
    if !lock_ledger().take(uid, now_ms) {
        return;
    }
    if !claim_write() {
        lock_ledger().forget(uid);
        return;
    }
    let uid = uid.to_string();
    tokio::spawn(async move {
        let written = tokio::time::timeout(
            std::time::Duration::from_millis(WRITE_TIMEOUT_MS),
            write_seen(&db, &uid, now_ms),
        )
        .await;
        WRITE_TAKEN.fetch_sub(1, Ordering::Relaxed);
        match written {
            // `false` is the statement's own one-per-minute skip, not a failure:
            // the row is as fresh as it needs to be, so the ledger mark stays.
            Ok(Ok(_)) => {}
            Ok(Err(error)) if error.undefined_table() => {}
            Ok(Err(error)) => {
                lock_ledger().forget(&uid);
                warn(now_ms, &error.to_string());
            }
            Err(_) => {
                lock_ledger().forget(&uid);
                warn(now_ms, "the presence write did not finish in time");
            }
        }
    });
}

/// What a read that did not happen leaves behind: what memory already had, and
/// nothing at all unless memory says who the viewer is. An absent viewer would be
/// read as "no row", which [`presence::answer`] takes for sharing, so a member who
/// hides their presence could be shown every peer's while their own row sat
/// unread.
fn after_lost_read(
    viewer: &str,
    answers: HashMap<String, Option<Seen>>,
) -> HashMap<String, Option<Seen>> {
    if presence::knows_the_viewer(viewer, &answers) {
        answers
    } else {
        HashMap::new()
    }
}

/// The stored rows for `viewer` and `uids`, answered from memory wherever it is
/// fresh. At most one statement, and an empty answer when even that is
/// unavailable. A member with no row comes back as `None` and is remembered as
/// such, so a list of members nobody has seen costs one read in total.
pub async fn rows(
    db: &MarketplaceDb,
    viewer: &str,
    uids: &[String],
    now_ms: i64,
) -> HashMap<String, Option<Seen>> {
    let mut kept: HashSet<&str> = HashSet::new();
    let unique: Vec<String> = uids
        .iter()
        .map(String::as_str)
        .filter(|uid| !uid.is_empty() && kept.insert(*uid))
        .map(str::to_string)
        .collect();
    let (mut answers, unread) = lock_cache().split(&unique, now_ms);
    if unread.is_empty() {
        return answers;
    }
    let fetched = tokio::time::timeout(
        std::time::Duration::from_millis(READ_TIMEOUT_MS),
        db.query_json(SELECT_ROWS, &[SqlParam::TextArray(unread.clone())]),
    )
    .await;
    let fetched = match fetched {
        Ok(Ok(rows)) => rows,
        // A table that is not there yet is the normal state of a database that
        // has not been migrated, not a fault worth a line per request.
        Ok(Err(error)) if error.undefined_table() => return after_lost_read(viewer, answers),
        Ok(Err(error)) => {
            warn(now_ms, &error.to_string());
            return after_lost_read(viewer, answers);
        }
        Err(_) => {
            warn(now_ms, "the presence read did not finish in time");
            return after_lost_read(viewer, answers);
        }
    };
    let mut stored: HashMap<String, Seen> = HashMap::new();
    for row in &fetched {
        let uid = row
            .get("uid")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        if uid.is_empty() {
            continue;
        }
        let visible = row
            .get("visible")
            .and_then(|value| value.as_bool())
            .unwrap_or(true);
        stored.insert(uid, Seen::new(row_i64(row, "last_seen_ms"), visible));
    }
    {
        let mut cached = lock_cache();
        for uid in &unread {
            let found = stored.get(uid).copied();
            cached.store(uid, now_ms, found);
            answers.insert(uid.clone(), found);
        }
    }
    answers
}

/// The member's own switch. Also refreshes this process's memory of their row,
/// so turning it off is answered at once rather than after the cache window.
// `ApiError` is the crate's own error type, sized for every handler in it.
#[allow(clippy::result_large_err)]
pub async fn set_visibility(
    db: &MarketplaceDb,
    uid: &str,
    visible: bool,
    now_ms: i64,
) -> Result<()> {
    db.query_json(
        UPSERT_VISIBLE,
        &[
            SqlParam::Text(uid.to_string()),
            SqlParam::Int(now_ms),
            SqlParam::Bool(visible),
        ],
    )
    .await
    .map_err(store_error)?;
    lock_cache().store(uid, now_ms, Some(Seen::new(now_ms, visible)));
    Ok(())
}

/// Whether `uid` shares their presence. A member with no row shares: the switch
/// is on by default, and no row means they never touched it.
// The same `ApiError` as above.
#[allow(clippy::result_large_err)]
pub async fn visibility(db: &MarketplaceDb, uid: &str) -> Result<bool> {
    let rows = db
        .query_json(
            "select visible from public.member_presence where uid = $1",
            &[SqlParam::Text(uid.to_string())],
        )
        .await
        .map_err(store_error)?;
    Ok(rows
        .first()
        .and_then(|row| row.get("visible"))
        .and_then(|value| value.as_bool())
        .unwrap_or(true))
}

/// A presence table that is missing is a deployment state, not something a
/// member's settings form can fix, so it is said plainly.
fn store_error(error: SqlError) -> ApiError {
    if error.undefined_table() {
        ApiError::internal("Presence storage is not available yet.")
    } else {
        ApiError::internal(error.to_string())
    }
}

/// A member did something that means "here now": an explicitly active chat call,
/// or sending a message. Never awaited, never fails, and does nothing when this
/// deployment has no marketplace database at all.
pub fn mark_active(state: &DomainState, uid: &str) {
    // The writer pool: the read pool is a hot standby whose role may not UPDATE.
    let Ok(db) = state.marketplace_writer_db() else {
        return;
    };
    touch(db, uid, state.clock().now().timestamp_millis());
}

/// The stored rows a response needs, from the read pool with its own clock. The
/// viewer is read along with the peers, because their own switch decides whether
/// anyone's presence may be answered, and the batch is what makes a failed read
/// safe rather than partially told.
pub async fn for_members(
    state: &DomainState,
    viewer: &str,
    peers: &[String],
) -> HashMap<String, Option<Seen>> {
    let Ok(db) = state.marketplace_db() else {
        return HashMap::new();
    };
    let mut uids = peers.to_vec();
    uids.push(viewer.to_string());
    rows(&db, viewer, &uids, state.clock().now().timestamp_millis()).await
}
