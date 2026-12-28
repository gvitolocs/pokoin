//! The arithmetic this tool relies on, kept pure (no I/O, no env, no crates) so each function
//! can be verified 1-to-1 against its invariants by a Verus proof session.
//! Every bound here is a saturation or a clamp: nothing in this module can wrap or panic on
//! any input, including `u64::MAX`.

/// The scan start of a run: never older than `max_lookback`, never after `now`.
/// `prev_ts == 0` means "no previous state" and starts at the lookback edge itself.
pub fn bounded_lookback_since(now: u64, prev_ts: u64, max_lookback: u64) -> u64 {
    if prev_ts == 0 {
        return now.saturating_sub(max_lookback);
    }
    let clamped = prev_ts.min(now);
    clamped.max(now.saturating_sub(max_lookback))
}

/// The cursor stored for the next run: it never moves backwards, whatever the clock says.
pub fn advance_cursor(prev_ts: u64, now: u64) -> u64 {
    prev_ts.max(now)
}

/// One line of a bounded scan: `(next_scanned, should_continue)`. Once the budget is spent the
/// counter stops at `max_bytes` and the caller must stop reading.
pub fn bounded_scan_step(scanned_bytes: u64, line_bytes: u64, max_bytes: u64) -> (u64, bool) {
    if scanned_bytes >= max_bytes {
        return (max_bytes, false);
    }
    let next = scanned_bytes.saturating_add(line_bytes).min(max_bytes);
    (next, next < max_bytes)
}

/// Index of the `p`-th percentile of a slice of length `len` (nearest-rank, half-up), clamped
/// to a valid index. `None` only for an empty slice. The multiply is done in `u128` so a large
/// length cannot overflow it.
pub fn percentile_index(len: usize, p: u32) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let max_idx = (len - 1) as u128;
    let idx = ((max_idx * (p.min(100) as u128) + 50) / 100) as usize;
    Some(idx.min(len - 1))
}

/// Union of an immediate-alert base filter and extra patterns. An unset base means "mail
/// everything" and must never be narrowed by extras; an empty base already matches everything.
pub fn merge_immediate_patterns(base: Option<&str>, extras: &[&str]) -> Option<String> {
    let b = base?;
    if b.is_empty() {
        return Some(String::new());
    }
    let parts: Vec<String> = std::iter::once(b.to_string())
        .chain(
            extras
                .iter()
                .map(|e| e.trim())
                .filter(|e| !e.is_empty())
                .map(str::to_string),
        )
        .collect();
    if parts.len() == 1 {
        return Some(b.to_string());
    }
    Some(
        parts
            .iter()
            .map(|p| format!("(?:{p})"))
            .collect::<Vec<_>>()
            .join("|"),
    )
}

/// How many entries a prune step drops when it keeps the newest `keep` of `total`.
pub fn prune_drop_count(total: usize, keep: usize) -> usize {
    total.saturating_sub(keep)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: u64 = 3600;

    #[test]
    fn lookback_without_previous_state_starts_at_the_edge() {
        assert_eq!(bounded_lookback_since(1_000_000, 0, HOUR), 996_400);
        assert_eq!(bounded_lookback_since(10, 0, HOUR), 0);
        assert_eq!(bounded_lookback_since(0, 0, HOUR), 0);
    }

    #[test]
    fn lookback_of_a_stale_sixteen_day_cursor_is_clamped() {
        let now = 1_700_000_000;
        let stale = now - 16 * 24 * HOUR;
        assert_eq!(bounded_lookback_since(now, stale, HOUR), now - HOUR);
    }

    #[test]
    fn lookback_of_a_future_cursor_is_clamped_to_now() {
        let now = 1_700_000_000;
        // Clock skew: the state was written by a host whose clock ran ahead.
        assert_eq!(bounded_lookback_since(now, now + 86_400, HOUR), now);
        assert_eq!(bounded_lookback_since(now, now, HOUR), now);
        assert_eq!(bounded_lookback_since(now, now - 60, HOUR), now - 60);
    }

    #[test]
    fn lookback_holds_when_max_lookback_exceeds_now() {
        // A cursor inside the budget is kept as it is; only an older one is floored.
        assert_eq!(bounded_lookback_since(100, 50, HOUR), 50);
        assert_eq!(bounded_lookback_since(100, 0, u64::MAX), 0);
        assert_eq!(bounded_lookback_since(100, 10, HOUR), 10);
        assert_eq!(bounded_lookback_since(1000, 100, 60), 940);
    }

    #[test]
    fn lookback_never_wraps_at_u64_max() {
        let now = u64::MAX;
        assert_eq!(bounded_lookback_since(now, 5, HOUR), now - HOUR);
        assert_eq!(bounded_lookback_since(now, now, HOUR), now);
        assert_eq!(bounded_lookback_since(now, 0, HOUR), now - HOUR);
        assert_eq!(bounded_lookback_since(0, 10, 0), 0);
    }

    #[test]
    fn lookback_invariants_hold_for_every_probe() {
        for &now in &[0u64, 1, 59, HOUR, u64::MAX / 2, u64::MAX] {
            for &prev in &[
                0u64,
                1,
                now.saturating_sub(HOUR),
                now,
                now.saturating_add(HOUR),
                u64::MAX,
            ] {
                for &max in &[0u64, 1, HOUR, 10 * HOUR, u64::MAX] {
                    let got = bounded_lookback_since(now, prev, max);
                    assert!(got <= now, "got {got} > now {now}");
                    assert!(now - got <= max, "now {now} - got {got} > max {max}");
                }
            }
        }
    }

    #[test]
    fn cursor_is_monotonic() {
        assert_eq!(advance_cursor(0, 100), 100);
        assert_eq!(advance_cursor(100, 200), 200);
        assert_eq!(advance_cursor(200, 100), 200);
        assert_eq!(advance_cursor(200, 200), 200);
        assert_eq!(advance_cursor(u64::MAX, 0), u64::MAX);
    }

    #[test]
    fn scan_stops_once_the_budget_is_spent() {
        assert_eq!(bounded_scan_step(0, 10, 100), (10, true));
        assert_eq!(bounded_scan_step(95, 10, 100), (100, false));
        assert_eq!(bounded_scan_step(100, 10, 100), (100, false));
        assert_eq!(bounded_scan_step(0, 10, 0), (0, false));
        assert_eq!(bounded_scan_step(0, u64::MAX, 100), (100, false));
    }

    #[test]
    fn scan_counter_never_passes_the_budget_or_wraps() {
        let max = 100;
        let mut scanned = 0u64;
        let mut lines = 0;
        while bounded_scan_step(scanned, 7, max).1 {
            scanned = bounded_scan_step(scanned, 7, max).0;
            lines += 1;
            assert!(lines < 1000, "the scan never terminates");
        }
        assert_eq!(lines, 14);
        assert_eq!(scanned, 98);
        assert!(scanned <= max);

        for &start in &[0u64, 1, 99, 100, u64::MAX] {
            let (next, _) = bounded_scan_step(start, u64::MAX, 100);
            assert!(next <= 100, "next {next} passed the budget");
        }
    }

    #[test]
    fn percentile_of_an_empty_slice_has_no_index() {
        assert_eq!(percentile_index(0, 0), None);
        assert_eq!(percentile_index(0, 50), None);
        assert_eq!(percentile_index(0, 100), None);
    }

    #[test]
    fn percentile_of_one_sample_is_that_sample() {
        for p in [0, 1, 50, 95, 99, 100, 101, u32::MAX] {
            assert_eq!(percentile_index(1, p), Some(0));
        }
    }

    #[test]
    fn percentile_boundaries_are_exact_half_up() {
        // 100 samples: index = floor((99 * p + 50) / 100), clamped to 0..=99.
        assert_eq!(percentile_index(100, 0), Some(0));
        assert_eq!(percentile_index(100, 50), Some(50));
        assert_eq!(percentile_index(100, 95), Some(94));
        assert_eq!(percentile_index(100, 99), Some(98));
        assert_eq!(percentile_index(100, 100), Some(99));
        assert_eq!(percentile_index(100, 101), Some(99));
        assert_eq!(percentile_index(20, 101), Some(19));
        assert_eq!(percentile_index(15, 95), Some(13));
        assert_eq!(percentile_index(2, 99), Some(1));
        assert_eq!(percentile_index(2, 1), Some(0));
    }

    #[test]
    fn percentile_index_is_always_in_range() {
        for len in 1..=600usize {
            for p in [0u32, 1, 25, 50, 75, 95, 99, 100, 101, u32::MAX] {
                let idx = percentile_index(len, p).expect("non-empty slice");
                assert!(idx < len, "len {len} p {p} -> idx {idx}");
            }
        }
    }

    #[test]
    fn percentile_index_does_not_overflow_a_huge_length() {
        let len = (usize::MAX / 4) + 1;
        let idx = percentile_index(len, 99).expect("non-empty slice");
        assert!(idx < len);
        assert_eq!(idx, (((len as u128 - 1) * 99 + 50) / 100) as usize);
    }

    #[test]
    fn merge_never_narrows_an_unset_base() {
        assert_eq!(merge_immediate_patterns(None, &[]), None);
        assert_eq!(merge_immediate_patterns(None, &["^pods\\."]), None);
        assert_eq!(
            merge_immediate_patterns(None, &["^pods\\.", "^marketplace\\."]),
            None
        );
    }

    #[test]
    fn merge_keeps_an_empty_base_that_already_matches_everything() {
        assert_eq!(merge_immediate_patterns(Some(""), &[]), Some(String::new()));
        assert_eq!(
            merge_immediate_patterns(Some(""), &["^pods\\."]),
            Some(String::new())
        );
    }

    #[test]
    fn merge_unions_base_and_extras() {
        assert_eq!(
            merge_immediate_patterns(Some("^disk\\."), &["^replication\\.", "  ^pods\\.  ", ""]),
            Some("(?:^disk\\.)|(?:^replication\\.)|(?:^pods\\.)".to_string())
        );
        assert_eq!(
            merge_immediate_patterns(Some("^disk\\."), &[]),
            Some("^disk\\.".to_string())
        );
        assert_eq!(
            merge_immediate_patterns(Some("^disk\\."), &["", "   "]),
            Some("^disk\\.".to_string())
        );
    }

    #[test]
    fn merged_pattern_keeps_every_part_and_the_base_first() {
        let merged = merge_immediate_patterns(
            Some("^disk\\.|^replication\\."),
            &["^pods\\.(no-ready|restarted)", "^marketplace\\.web$"],
        )
        .unwrap();
        // The base is the first alternative, so a merged filter can only widen what matches.
        assert!(
            merged.starts_with("(?:^disk\\.|^replication\\.)|"),
            "{merged}"
        );
        assert!(
            merged.contains("(?:^pods\\.(no-ready|restarted))"),
            "{merged}"
        );
        assert!(merged.contains("(?:^marketplace\\.web$)"), "{merged}");
        assert_eq!(merged.matches('|').count(), 4, "{merged}");
        // Each pattern is wrapped in a non-capturing group, so its own anchors cannot leak out.
        assert_eq!(
            merge_immediate_patterns(Some("a|b"), &["c"]),
            Some("(?:a|b)|(?:c)".to_string())
        );
    }

    #[test]
    fn prune_count_never_wraps() {
        assert_eq!(prune_drop_count(10, 4), 6);
        assert_eq!(prune_drop_count(4, 4), 0);
        assert_eq!(prune_drop_count(3, 4), 0);
        assert_eq!(prune_drop_count(0, 0), 0);
        assert_eq!(prune_drop_count(usize::MAX, 1), usize::MAX - 1);
    }
}
