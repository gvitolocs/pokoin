//! Formal Verus verification of `tools/pokoin-ops/src/ops_policy.rs`.
//!
//! Proves the core safety, termination, monotonicity, and non-narrowing invariants of:
//! - `bounded_lookback_since` (prevents unbounded `journalctl --since` OOM loops)
//! - `advance_cursor` (monotonic state cursor even under clock skew)
//! - `bounded_scan_step` & `bounded_scan_loop` (strict byte budget + termination measure)
//! - `percentile_index` (overflow-free `u128` nearest-rank half-up indexing, always `< len`)
//! - `merge_immediate_patterns` (additive union model: unset base stays `None`, set base only widens)
//! - `prune_drop_count` (never wraps, preserves `keep` snapshots whenever `total >= keep`)
//! - `idle_suspend_decision` (an active blocker never suspends, the post-wake grace never suspends,
//!   and suspending is exactly "no blocker, past the grace, idle long enough")
//!
//! Verify with Verus (e.g. `0.2026.12.06.d8ac11a`), or `scripts/verify-pokoin-ops-proofs.sh`:
//!   verus tools/pokoin-ops/verus/ops_policy_proof.rs

use vstd::prelude::*;

verus! {

/// Exact 1-to-1 verified implementation of `ops_policy::bounded_lookback_since`.
pub fn bounded_lookback_since(now: u64, prev_ts: u64, max_lookback: u64) -> (out: u64)
    ensures
        out <= now,
        now - out <= max_lookback,
        prev_ts == 0 ==> out == if now >= max_lookback { (now - max_lookback) as u64 } else { 0u64 },
        (prev_ts > 0 && prev_ts <= now && now - prev_ts <= max_lookback) ==> out == prev_ts,
        (prev_ts > now) ==> out == now,
{
    let floor: u64 = if now >= max_lookback { now - max_lookback } else { 0 };
    if prev_ts == 0 {
        return floor;
    }
    let clamped: u64 = if prev_ts <= now { prev_ts } else { now };
    if clamped >= floor { clamped } else { floor }
}

/// Exact 1-to-1 verified implementation of `ops_policy::advance_cursor`.
pub fn advance_cursor(prev_ts: u64, now: u64) -> (out: u64)
    ensures
        out >= prev_ts,
        out >= now,
        out == prev_ts || out == now,
{
    if prev_ts >= now { prev_ts } else { now }
}

/// Exact 1-to-1 verified implementation of `ops_policy::bounded_scan_step`.
/// Proves the byte counter never exceeds `max_bytes`, never wraps on `u64::MAX`,
/// and strictly decreases the remaining budget `(max_bytes - scanned)` whenever
/// `line_bytes > 0` and `should_continue == true` (guaranteeing loop termination).
pub fn bounded_scan_step(scanned_bytes: u64, line_bytes: u64, max_bytes: u64) -> (out: (u64, bool))
    ensures
        out.0 <= max_bytes,
        out.1 <==> out.0 < max_bytes,
        scanned_bytes >= max_bytes ==> (out.0 == max_bytes && !out.1),
        (scanned_bytes < max_bytes && line_bytes > 0) ==> out.0 > scanned_bytes,
        (scanned_bytes < max_bytes && out.1) ==> (max_bytes - out.0 <= max_bytes - scanned_bytes),
        (scanned_bytes < max_bytes && line_bytes > 0 && out.1) ==> (max_bytes - out.0 < max_bytes - scanned_bytes),
{
    if scanned_bytes >= max_bytes {
        return (max_bytes, false);
    }
    let added: u64 = if u64::MAX - scanned_bytes < line_bytes {
        u64::MAX
    } else {
        scanned_bytes + line_bytes
    };
    let next: u64 = if added <= max_bytes { added } else { max_bytes };
    (next, next < max_bytes)
}

/// Exact 1-to-1 verified implementation of `ops_policy::percentile_index`.
/// Proves no overflow in `u128` for any `u64` length, `None` iff `len == 0`,
/// and `Some(idx)` always satisfies `idx < len`, `p == 0 ==> idx == 0`, `p >= 100 ==> idx == len - 1`.
pub fn percentile_index(len: u64, p: u32) -> (out: Option<u64>)
    ensures
        len == 0 <==> out.is_none(),
        len > 0 ==> match out {
            Some(idx) => {
                &&& idx < len
                &&& (p == 0 ==> idx == 0)
                &&& (p >= 100 ==> idx == len - 1)
                &&& (len == 1 ==> idx == 0)
            },
            None => false,
        },
{
    if len == 0 {
        return None;
    }
    let max_idx: u128 = (len - 1) as u128;
    let clamped_p: u128 = if p <= 100 { p as u128 } else { 100u128 };
    // max_idx <= u64::MAX, clamped_p <= 100 => max_idx * clamped_p + 50 << u128::MAX.
    assert(max_idx * clamped_p <= (u64::MAX as int) * 100) by (nonlinear_arith)
        requires
            max_idx <= u64::MAX as u128,
            clamped_p <= 100u128,
    ;
    let num: u128 = max_idx * clamped_p + 50u128;
    let q: u128 = num / 100u128;
    assert(q <= max_idx
        && (clamped_p == 0 ==> q == 0)
        && (clamped_p == 100 ==> q == max_idx)
        && (max_idx == 0 ==> q == 0)
    ) by (nonlinear_arith)
        requires
            max_idx <= u64::MAX as u128,
            clamped_p <= 100u128,
            num == max_idx * clamped_p + 50u128,
            q == num / 100u128,
    ;
    let idx: u64 = q as u64;
    let bounded: u64 = if idx <= len - 1 { idx } else { len - 1 };
    Some(bounded)
}

/// Exact 1-to-1 verified implementation of `ops_policy::prune_drop_count`.
/// Proves saturating subtraction never wraps and preserves `keep` snapshots when `total >= keep`.
pub fn prune_drop_count(total: u64, keep: u64) -> (drop: u64)
    ensures
        drop <= total,
        total >= keep ==> total - drop == keep,
        total < keep ==> drop == 0,
        (total > 0 && keep > 0) ==> total - drop > 0,
{
    if total >= keep { total - keep } else { 0 }
}

/// Executable model of `ops_policy::merge_immediate_patterns`:
/// A pattern token is encoded as `0` for empty (`""`, matches every key) and `p > 0` for a
/// non-empty trimmed regex token.
///
/// The result mirrors `Option<String>` with all four branches of `ops_policy.rs:45-69`:
/// - `MergeResult::Unset` (`None` — mail everything)
/// - `MergeResult::MatchAll` (`Some("")` — empty base already matches everything)
/// - `MergeResult::Single(b)` (`Some(b)` — `parts.len() == 1`, unwrapped base pass-through)
/// - `MergeResult::Union(parts)` (`Some("(?:p1)|(?:p2)|...")` — `parts.len() >= 2`, base first)
pub enum MergeResult {
    Unset,
    MatchAll,
    Single(u64),
    Union(Vec<u64>),
}

/// Semantic matching predicate for a `MergeResult` against any pattern matcher `matches_tok(tok)`.
pub open spec fn merge_result_matches(r: MergeResult, matches_tok: spec_fn(u64) -> bool) -> bool {
    match r {
        MergeResult::Unset => true,
        MergeResult::MatchAll => true,
        MergeResult::Single(b) => matches_tok(b),
        MergeResult::Union(parts) => exists|i: int| 0 <= i < parts@.len() && matches_tok(parts@[i]),
    }
}

/// Exact executable Verus model of `ops_policy::merge_immediate_patterns` covering every branch:
/// 1. `base == None` -> `Unset` (never narrowed by extras).
/// 2. `base == Some(0)` (empty) -> `MatchAll` (match-all preserved).
/// 3. `base == Some(b)` with 0 non-empty extras -> `Single(b)` (unwrapped pass-through).
/// 4. `base == Some(b)` with >= 1 non-empty extras -> `Union(parts)` with `parts[0] == b` and
///    every non-empty `extras[i]` included in `parts`.
pub fn merge_immediate_patterns(base: Option<u64>, extras: &Vec<u64>) -> (out: MergeResult)
    ensures
        base.is_none() ==> out is Unset,
        base == Some(0u64) ==> out is MatchAll,
        match base {
            Some(b) if b != 0 => match out {
                MergeResult::Single(p) => {
                    &&& p == b
                    &&& forall|i: int| 0 <= i < extras@.len() ==> extras@[i] == 0
                },
                MergeResult::Union(parts) => {
                    &&& parts@.len() >= 2
                    &&& parts@[0] == b
                    &&& forall|i: int| 0 <= i < extras@.len() && extras@[i] != 0
                        ==> exists|j: int| 1 <= j < parts@.len() && parts@[j] == extras@[i]
                },
                _ => false,
            },
            _ => true,
        },
{
    let b = match base {
        None => return MergeResult::Unset,
        Some(v) => v,
    };
    if b == 0 {
        return MergeResult::MatchAll;
    }
    let mut parts: Vec<u64> = Vec::new();
    parts.push(b);
    let mut i: usize = 0;
    while i < extras.len()
        invariant
            0 <= i <= extras@.len(),
            parts@.len() >= 1,
            parts@[0] == b,
            forall|k: int| 0 <= k < i && extras@[k] != 0
                ==> exists|j: int| 1 <= j < parts@.len() && parts@[j] == extras@[k],
            (parts@.len() == 1) ==> forall|k: int| 0 <= k < i ==> extras@[k] == 0,
        decreases extras@.len() - i,
    {
        let e = extras[i];
        if e != 0 {
            let ghost old_parts = parts@;
            let idx = parts.len();
            parts.push(e);
            assert(parts@[idx as int] == e);
            assert(1 <= idx < parts@.len());
            assert forall|k: int| 0 <= k < i && extras@[k] != 0
                implies exists|j: int| 1 <= j < parts@.len() && parts@[j] == extras@[k] by {
                let j = choose|j: int| 1 <= j < old_parts.len() && old_parts[j] == extras@[k];
                assert(parts@[j] == old_parts[j]);
            };
        }
        i = i + 1;
    }
    if parts.len() == 1 {
        MergeResult::Single(b)
    } else {
        MergeResult::Union(parts)
    }
}

/// Proves directly over the executable `merge_immediate_patterns` output that:
/// - Unset base (`None`) always matches every key (never narrowed).
/// - Empty base (`Some(0)`) always matches every key.
/// - Any key matched by a non-empty base `b` is matched by the merged result.
/// - Any key matched by any non-empty extra `extras[k]` is matched by the merged result.
pub proof fn lemma_merge_immediate_never_narrows(
    base: Option<u64>,
    extras: &Vec<u64>,
    out: MergeResult,
    matches_tok: spec_fn(u64) -> bool,
)
    requires
        base.is_none() ==> out is Unset,
        base == Some(0u64) ==> out is MatchAll,
        match base {
            Some(b) if b != 0 => match out {
                MergeResult::Single(p) => {
                    &&& p == b
                    &&& forall|i: int| 0 <= i < extras@.len() ==> extras@[i] == 0
                },
                MergeResult::Union(parts) => {
                    &&& parts@.len() >= 2
                    &&& parts@[0] == b
                    &&& forall|i: int| 0 <= i < extras@.len() && extras@[i] != 0
                        ==> exists|j: int| 1 <= j < parts@.len() && parts@[j] == extras@[i]
                },
                _ => false,
            },
            _ => true,
        },
    ensures
        base.is_none() ==> merge_result_matches(out, matches_tok),
        base == Some(0u64) ==> merge_result_matches(out, matches_tok),
        forall|b: u64| base == Some(b) && b != 0 && matches_tok(b) ==> merge_result_matches(out, matches_tok),
        forall|k: int| 0 <= k < extras@.len() && extras@[k] != 0 && matches_tok(extras@[k])
            ==> merge_result_matches(out, matches_tok),
{
    match base {
        None => {},
        Some(b) => {
            if b != 0 {
                match out {
                    MergeResult::Single(_) => {},
                    MergeResult::Union(parts) => {
                        if matches_tok(b) {
                            assert(0 <= 0 < parts@.len() && matches_tok(parts@[0]));
                        }
                    },
                    _ => {},
                }
            }
        },
    }
}

/// End-to-end streaming scan loop model proving that scanning arbitrarily many positive-sized
/// lines under `bounded_scan_step` terminates in at most `max_bytes` iterations and never
/// reads past `max_bytes`.
pub fn bounded_scan_loop(max_bytes: u64, line_len: u64) -> (scanned: u64)
    requires
        line_len > 0,
    ensures
        scanned <= max_bytes,
{
    let mut scanned: u64 = 0;
    let mut keep_going: bool = scanned < max_bytes;
    while keep_going
        invariant
            scanned <= max_bytes,
            line_len > 0,
            keep_going <==> scanned < max_bytes,
        decreases max_bytes - scanned,
    {
        let (next, cont) = bounded_scan_step(scanned, line_len, max_bytes);
        scanned = next;
        keep_going = cont;
    }
    scanned
}

// ============================================================================
// 7. Idle-suspend guard (`idle_suspend_decision`): the exact 1-to-1 spec + exec
// ============================================================================

// Saturating `u64` add/sub in spec form, written so every step is in range (`sat_add` is
// `wake_ts.saturating_add(min_uptime_s)`, `sat_sub` is the clamped idle span).
pub open spec fn sat_add(a: u64, b: u64) -> u64 {
    if u64::MAX - a < b { u64::MAX } else { (a + b) as u64 }
}

pub open spec fn sat_sub(a: u64, b: u64) -> u64 {
    if a < b { 0u64 } else { (a - b) as u64 }
}

// The idle clock of a tick (`start` in the Rust body): `idle_since == 0` starts it at `now`, and
// a stamp ahead of `now` (the clock went backwards) is clamped to `now`, never trusted.
pub open spec fn idle_start_spec(now: u64, idle_since: u64) -> u64 {
    if idle_since == 0u64 || idle_since > now { now } else { idle_since }
}

pub open spec fn idle_next_since_spec(now: u64, idle_since: u64, active_blockers: u32) -> u64 {
    if active_blockers > 0u32 { 0u64 } else { idle_start_spec(now, idle_since) }
}

pub open spec fn should_suspend_spec(
    now: u64,
    idle_since: u64,
    wake_ts: u64,
    min_idle_s: u64,
    min_uptime_s: u64,
    active_blockers: u32,
) -> bool {
    active_blockers == 0u32
        && !(now < sat_add(wake_ts, min_uptime_s))
        && sat_sub(now, idle_start_spec(now, idle_since)) >= min_idle_s
}

/// Exact specification of `ops_policy::idle_suspend_decision`.
pub open spec fn idle_suspend_decision_spec(
    now: u64,
    idle_since: u64,
    wake_ts: u64,
    min_idle_s: u64,
    min_uptime_s: u64,
    active_blockers: u32,
) -> (bool, u64) {
    (
        should_suspend_spec(now, idle_since, wake_ts, min_idle_s, min_uptime_s, active_blockers),
        idle_next_since_spec(now, idle_since, active_blockers),
    )
}

/// Verified implementation of `ops_policy::idle_suspend_decision`.
pub fn idle_suspend_decision_exec(
    now: u64,
    idle_since: u64,
    wake_ts: u64,
    min_idle_s: u64,
    min_uptime_s: u64,
    active_blockers: u32,
) -> (out: (bool, u64))
    ensures
        out.0 == should_suspend_spec(now, idle_since, wake_ts, min_idle_s, min_uptime_s, active_blockers),
        out.1 == idle_next_since_spec(now, idle_since, active_blockers),
        // Rule 1: an active blocker always wins, and it resets the idle clock.
        active_blockers > 0u32 ==> (!out.0 && out.1 == 0u64),
        // Rule 2: the post-wake grace window is never suspended inside.
        now < sat_add(wake_ts, min_uptime_s) ==> !out.0,
        // Nothing else suspends: suspending means exactly "idle long enough, past the grace".
        out.0 <==> (
            active_blockers == 0u32
                && now >= sat_add(wake_ts, min_uptime_s)
                && sat_sub(now, idle_start_spec(now, idle_since)) >= min_idle_s
        ),
        out.1 <= now,
{
    if active_blockers > 0u32 {
        return (false, 0u64);
    }

    let start: u64 = if idle_since == 0u64 {
        now
    } else if idle_since <= now {
        idle_since
    } else {
        now
    };
    assert(start <= now);

    // The wake grace edge: `wake_ts + min_uptime_s` saturating, so a stale clock or a huge
    // threshold cannot wrap the comparison into a window that suspends anyway.
    let grace_until: u64 = if u64::MAX - wake_ts < min_uptime_s {
        u64::MAX
    } else {
        wake_ts + min_uptime_s
    };

    if now < grace_until {
        return (false, start);
    }

    let idle_s: u64 = if now < start { 0u64 } else { now - start };
    (idle_s >= min_idle_s, start)
}

/// Rule 1, stated about the spec alone: any active blocker rules out a suspend and puts the idle
/// clock back to `0`, whatever the clock and the thresholds say.
pub proof fn lemma_active_blocker_wins(
    now: u64,
    idle_since: u64,
    wake_ts: u64,
    min_idle_s: u64,
    min_uptime_s: u64,
    active_blockers: u32,
)
    requires active_blockers > 0u32
    ensures
        !should_suspend_spec(now, idle_since, wake_ts, min_idle_s, min_uptime_s, active_blockers),
        idle_next_since_spec(now, idle_since, active_blockers) == 0u64,
{}

/// Rule 2, stated about the spec alone: inside `wake_ts + min_uptime_s` there is never a suspend,
/// so a job that just woke the host with WoL or a resume is not cut off mid-run.
pub proof fn lemma_wake_grace_never_suspends(
    now: u64,
    idle_since: u64,
    wake_ts: u64,
    min_idle_s: u64,
    min_uptime_s: u64,
    active_blockers: u32,
)
    requires now < sat_add(wake_ts, min_uptime_s)
    ensures !should_suspend_spec(now, idle_since, wake_ts, min_idle_s, min_uptime_s, active_blockers),
{}

/// The stored idle clock never runs past `now`, and it is a fixed point of the clamp: re-feeding
/// it to the guard on a later tick keeps the same clock, so an idle host is not restarted by a
/// caller that persists `next_idle_since` under a clock that only moves forward.
pub proof fn lemma_idle_clock_never_past_now(
    now: u64,
    idle_since: u64,
)
    ensures
        idle_start_spec(now, idle_since) <= now,
        idle_start_spec(now, idle_start_spec(now, idle_since)) == idle_start_spec(now, idle_since),
{}

fn main() {}

} // verus!
