//! Presence rules: who may see whom, for how long someone counts as online, and
//! when a "seen now" write is due.
//!
//! Everything here is pure: a clock reading is passed in as `now_ms`, so the
//! window edges are testable without waiting for one. The SQL that stores the
//! answers lives in [`crate::presence_store`], and only
//! [`crate::handlers::chat`] calls this pair.

use std::collections::HashMap;

/// A member counts as online when their last activity is no older than this.
pub const ONLINE_WINDOW_MS: i64 = 150_000;
/// One "seen now" write per member per this window, at most.
pub const WRITE_INTERVAL_MS: i64 = 60_000;
/// How long a member's stored row is answered from memory.
pub const READ_CACHE_TTL_MS: i64 = 20_000;
/// How long the read may take before the request gives up on it: it is waited
/// for, so it stays inside a frame.
pub const READ_TIMEOUT_MS: u64 = 300;
/// How long the write may take. It runs on its own task, off the request, so the
/// limit is not about latency: opening a fresh connection to a database on
/// another host can take longer than the read's budget, and a write cut off that
/// early would fail again on every next call.
pub const WRITE_TIMEOUT_MS: u64 = 5_000;
/// Members remembered per process by the write ledger and the read cache.
pub const MEMORY_LIMIT: usize = 20_000;
/// One warning per failure kind per this interval.
pub const WARN_INTERVAL_MS: i64 = 60_000;

/// What is stored about one member: the last instant they were active, and
/// whether they share it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub last_seen_ms: i64,
    pub visible: bool,
}

impl Seen {
    /// A row as it comes back from the database.
    pub fn new(last_seen_ms: i64, visible: bool) -> Self {
        Self {
            last_seen_ms,
            visible,
        }
    }
}

/// Drop the sub-minute part: nobody is offered a more precise answer than the
/// site keeps, so a re-read cannot change the text.
pub fn floor_to_minute(ms: i64) -> i64 {
    ms.div_euclid(60_000) * 60_000
}

/// Online means seen no more than [`ONLINE_WINDOW_MS`] ago. An instant in the
/// future (a writer ahead of the reader's clock) counts as now.
pub fn is_online(last_seen_ms: i64, now_ms: i64) -> bool {
    now_ms.saturating_sub(last_seen_ms) <= ONLINE_WINDOW_MS
}

/// Whether a write is due: never written, or the previous write is a full
/// interval old.
pub fn write_due(last_write_ms: Option<i64>, now_ms: i64) -> bool {
    match last_write_ms {
        None => true,
        Some(at) => now_ms.saturating_sub(at) >= WRITE_INTERVAL_MS,
    }
}

/// The answer one viewer may see about one peer, or `None` for nothing: the
/// peer was never seen, either side hides their presence, or the row is
/// missing. `viewer` is `None` when that member has no row, which is the
/// default (sharing).
pub fn answer(
    viewer: Option<&Seen>,
    peer: Option<&Seen>,
    now_ms: i64,
) -> Option<serde_json::Value> {
    let peer = peer?;
    if !peer.visible || viewer.is_some_and(|seen| !seen.visible) {
        return None;
    }
    Some(serde_json::json!({
        "online": is_online(peer.last_seen_ms, now_ms),
        "lastSeenAt": floor_to_minute(peer.last_seen_ms),
    }))
}

/// Whether a chat call asked to be recorded as activity. The page decides: the
/// flag is sent only when it is visible and a person used it recently, so a
/// background tab polling for its badge stays silent and this side has nothing
/// to guess from.
pub fn marks_active(value: Option<&str>) -> bool {
    matches!(value, Some("1"))
}

/// Whether a warning line may be written now, given the last one was at
/// `last_warn_ms`. Keeps a database that is down from adding a line per chat
/// request.
pub fn warn_due(last_warn_ms: i64, now_ms: i64) -> bool {
    now_ms.saturating_sub(last_warn_ms) >= WARN_INTERVAL_MS
}

/// Whether a batch of stored rows says who the viewer is. Only then may a read
/// that failed still be answered from memory: an absent entry means "this member
/// has no row", which [`answer`] reads as the default of sharing, so a member who
/// hides their presence would be shown everyone else's.
pub fn knows_the_viewer<T>(viewer: &str, answers: &HashMap<String, T>) -> bool {
    answers.contains_key(viewer)
}

/// Per-process memory of when each member was last written, so a busy page
/// cannot turn one member's activity into many updates. Bounded: a member whose
/// entry was evicted is written again on their next request, which costs one
/// statement and nothing else.
#[derive(Debug)]
pub struct Ledger {
    written: HashMap<String, i64>,
    limit: usize,
}

impl Default for Ledger {
    fn default() -> Self {
        Self::with_limit(MEMORY_LIMIT)
    }
}

impl Ledger {
    pub fn with_limit(limit: usize) -> Self {
        Self {
            written: HashMap::new(),
            limit,
        }
    }

    /// Say whether a write for `uid` is due and, when it is, remember it. One
    /// call per request, so the ledger is the only thing a caller needs.
    pub fn take(&mut self, uid: &str, now_ms: i64) -> bool {
        if !write_due(self.written.get(uid).copied(), now_ms) {
            return false;
        }
        if self.written.len() >= self.limit {
            self.evict(now_ms);
        }
        self.written.insert(uid.to_string(), now_ms);
        true
    }

    /// Entries that no longer throttle anything go first; a map still at the
    /// limit after that is a burst of distinct members inside one interval, and
    /// the oldest of them make room.
    fn evict(&mut self, now_ms: i64) {
        self.written
            .retain(|_, at| now_ms.saturating_sub(*at) < WRITE_INTERVAL_MS);
        if self.written.len() < self.limit {
            return;
        }
        let mut oldest: Vec<(i64, String)> = self
            .written
            .iter()
            .map(|(uid, at)| (*at, uid.clone()))
            .collect();
        oldest.sort_unstable();
        let room = self.written.len() - self.limit / 2;
        for (_, uid) in oldest.into_iter().take(room) {
            self.written.remove(&uid);
        }
    }

    /// Forget that a member was written, so the next call may try again. Only a
    /// write that did not happen deserves this: a statement that was cut off or
    /// refused left no row behind, and waiting out the interval would hold a
    /// member's presence at unknown for a minute over one failed statement.
    pub fn forget(&mut self, uid: &str) {
        self.written.remove(uid);
    }

    pub fn len(&self) -> usize {
        self.written.len()
    }

    pub fn is_empty(&self) -> bool {
        self.written.is_empty()
    }
}

/// Per-process memory of the stored rows, so a page that polls every few
/// seconds answers presence without touching the database. A member with no row
/// is remembered as such too, which is the common case.
#[derive(Debug)]
pub struct Cache {
    rows: HashMap<String, (i64, Option<Seen>)>,
    limit: usize,
}

impl Default for Cache {
    fn default() -> Self {
        Self::with_limit(MEMORY_LIMIT)
    }
}

impl Cache {
    pub fn with_limit(limit: usize) -> Self {
        Self {
            rows: HashMap::new(),
            limit,
        }
    }

    /// Split `uids` into what memory can answer now and what must be read.
    pub fn split(
        &self,
        uids: &[String],
        now_ms: i64,
    ) -> (HashMap<String, Option<Seen>>, Vec<String>) {
        let mut cached = HashMap::new();
        let mut missing = Vec::new();
        for uid in uids {
            match self.rows.get(uid) {
                Some((at, seen)) if now_ms.saturating_sub(*at) < READ_CACHE_TTL_MS => {
                    cached.insert(uid.clone(), *seen);
                }
                _ => missing.push(uid.clone()),
            }
        }
        (cached, missing)
    }

    /// Remember the answer for `uid`, `None` when the member has no row.
    pub fn store(&mut self, uid: &str, now_ms: i64, seen: Option<Seen>) {
        if self.rows.len() >= self.limit && !self.rows.contains_key(uid) {
            self.rows
                .retain(|_, (at, _)| now_ms.saturating_sub(*at) < READ_CACHE_TTL_MS);
            if self.rows.len() >= self.limit {
                self.rows.clear();
            }
        }
        self.rows.insert(uid.to_string(), (now_ms, seen));
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: i64 = 60_000;
    const NOW: i64 = 1_700_000_000_000;

    fn seen(seconds_ago: i64, visible: bool) -> Seen {
        Seen::new(NOW - seconds_ago * 1000, visible)
    }

    fn online_of(answer: Option<serde_json::Value>) -> bool {
        answer
            .expect("an answer")
            .get("online")
            .expect("online")
            .as_bool()
            .unwrap()
    }

    #[test]
    fn the_online_window_closes_after_150_seconds() {
        assert!(is_online(NOW - 150_000, NOW));
        assert!(!is_online(NOW - 151_000, NOW));
        assert!(
            is_online(NOW + 5_000, NOW),
            "a writer ahead of this clock is seen now"
        );
    }

    #[test]
    fn hidden_on_either_side_answers_nothing() {
        let peer = seen(10, true);
        let hider = seen(10, false);
        assert!(answer(Some(&hider), Some(&peer), NOW).is_none());
        assert!(answer(Some(&peer), Some(&hider), NOW).is_none());
        assert!(answer(None, Some(&hider), NOW).is_none());
        assert!(answer(Some(&hider), None, NOW).is_none());
        assert!(answer(Some(&peer), Some(&peer), NOW).is_some());
        assert!(
            answer(None, Some(&peer), NOW).is_some(),
            "a member with no row shares by default"
        );
    }

    #[test]
    fn an_unknown_peer_answers_nothing() {
        assert!(answer(Some(&seen(1, true)), None, NOW).is_none());
    }

    #[test]
    fn last_seen_is_rounded_down_to_the_minute() {
        let exact = NOW - 90_000 - 12_345;
        assert_eq!(floor_to_minute(exact), exact - (exact % MINUTE));
        let answer =
            answer(Some(&seen(1, true)), Some(&Seen::new(exact, true)), NOW).expect("an answer");
        assert_eq!(
            answer.get("lastSeenAt").expect("lastSeenAt").as_i64(),
            Some(exact.div_euclid(MINUTE) * MINUTE)
        );
        assert!(
            online_of(Some(answer)),
            "rounding does not end the online window"
        );
    }

    #[test]
    fn a_second_write_inside_a_minute_is_skipped() {
        let mut ledger = Ledger::default();
        assert!(ledger.take("member", NOW));
        assert!(!ledger.take("member", NOW + 1));
        assert!(!ledger.take("member", NOW + WRITE_INTERVAL_MS - 1));
        assert!(ledger.take("member", NOW + WRITE_INTERVAL_MS));
        assert!(
            ledger.take("other", NOW),
            "one member's write does not throttle another's"
        );
    }

    #[test]
    fn the_ledger_stays_inside_its_limit() {
        let mut ledger = Ledger::with_limit(8);
        for index in 0..8 {
            assert!(ledger.take(&format!("member{index}"), NOW));
        }
        assert_eq!(ledger.len(), 8);
        // Still inside the interval, so nothing is stale: the burst makes room.
        assert!(ledger.take("member-outside", NOW + 1));
        assert!(ledger.len() <= 8, "the map is bounded at {}", ledger.len());
        // Everything older than the interval is dropped, however full the map is.
        for index in 0..8 {
            assert!(ledger.take(&format!("later{index}"), NOW + MINUTE * 10));
        }
        assert!(ledger.len() <= 8);
    }

    #[test]
    fn a_read_is_answered_from_memory_inside_its_window() {
        let mut cache = Cache::default();
        let uids = vec!["known".to_string(), "unknown".to_string()];
        let (cached, missing) = cache.split(&uids, NOW);
        assert!(cached.is_empty());
        assert_eq!(missing, uids);

        cache.store("known", NOW, Some(seen(5, true)));
        cache.store("unknown", NOW, None);
        let (cached, missing) = cache.split(&uids, NOW + READ_CACHE_TTL_MS - 1);
        assert!(missing.is_empty());
        assert_eq!(cached.get("known").copied().flatten(), Some(seen(5, true)));
        assert_eq!(
            cached.get("unknown"),
            Some(&None),
            "no row is an answer too"
        );

        let (cached, missing) = cache.split(&uids, NOW + READ_CACHE_TTL_MS);
        assert!(cached.is_empty());
        assert_eq!(missing, uids);
    }

    #[test]
    fn the_cache_stays_inside_its_limit() {
        let mut cache = Cache::with_limit(4);
        for index in 0..12 {
            cache.store(&format!("member{index}"), NOW + index, Some(seen(1, true)));
        }
        assert!(cache.len() <= 4, "the cache is bounded at {}", cache.len());
    }

    #[test]
    fn a_failed_read_is_answered_only_when_the_viewer_is_known() {
        let mut answers: HashMap<String, Option<Seen>> = HashMap::new();
        assert!(
            !knows_the_viewer("me", &answers),
            "an empty read says nothing about anyone"
        );
        answers.insert("peer".to_string(), Some(seen(5, true)));
        assert!(
            !knows_the_viewer("me", &answers),
            "a peer in memory is not the viewer in memory"
        );
        answers.insert("me".to_string(), None);
        assert!(
            knows_the_viewer("me", &answers),
            "no row is an answer: it says this member shares"
        );
        answers.insert("me".to_string(), Some(seen(5, false)));
        assert!(knows_the_viewer("me", &answers));
    }

    #[test]
    fn a_write_that_did_not_happen_leaves_no_mark() {
        let mut ledger = Ledger::default();
        assert!(ledger.take("member", NOW));
        assert!(!ledger.take("member", NOW + 1));
        ledger.forget("member");
        assert!(
            ledger.take("member", NOW + 1),
            "a forgotten member is written on the next call"
        );
        // Forgetting a member the ledger never held is nothing at all.
        ledger.forget("nobody");
        assert_eq!(ledger.len(), 1);
    }

    #[test]
    fn one_warning_per_minute() {
        assert!(warn_due(0, NOW));
        assert!(!warn_due(NOW, NOW + WARN_INTERVAL_MS - 1));
        assert!(warn_due(NOW, NOW + WARN_INTERVAL_MS));
    }
}
