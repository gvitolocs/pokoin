//! Formal Verus verification of `tools/pokoin-ops/src/ops_policy.rs`.
//!
//! Proves the core safety, termination, monotonicity, and non-narrowing invariants of:
//! - `bounded_lookback_since` (prevents unbounded `journalctl --since` OOM loops)
//! - `advance_cursor` (monotonic state cursor even under clock skew)
//! - `bounded_scan_step` & `bounded_scan_loop` (strict byte budget + termination measure)
//! - `percentile_index` (overflow-free `u128` nearest-rank half-up indexing, always `< len`)
//! - `merge_immediate_patterns` (additive union model: unset base stays `None`, set base only widens)
//! - `prune_drop_count` (never wraps, preserves `keep` snapshots whenever `total >= keep`)
//!
//! Verify with Verus (e.g. `0.2026.12.06.d8ac11a`):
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

/// Abstract specification of immediate-alert filter semantics (`ops_policy::merge_immediate_patterns`).
pub open spec fn spec_filter_matches(
    base_is_set: bool,
    base_matches: bool,
    any_extra_matches: bool,
) -> bool {
    if !base_is_set {
        true
    } else {
        base_matches || any_extra_matches
    }
}

/// Proves the additive union invariant:
/// 1. Adding extras NEVER narrows an unset base (`!base_is_set` still matches every key).
/// 2. Adding extras NEVER drops a key already matched by `base` (monotone widening).
/// 3. Any key matched by a valid extra is matched by the union.
pub proof fn lemma_additive_immediate_filter_never_narrows(
    base_is_set: bool,
    base_matches: bool,
    any_extra_matches: bool,
)
    ensures
        !base_is_set ==> spec_filter_matches(base_is_set, base_matches, any_extra_matches),
        (base_is_set && base_matches) ==> spec_filter_matches(base_is_set, base_matches, any_extra_matches),
        any_extra_matches ==> spec_filter_matches(base_is_set, base_matches, any_extra_matches),
{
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

fn main() {}

} // verus!
