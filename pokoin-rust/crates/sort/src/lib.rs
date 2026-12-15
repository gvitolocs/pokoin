//! Total orders for `f64` sort keys.
//!
//! `a.partial_cmp(&b).unwrap_or(Ordering::Equal)` makes NaN equal to every
//! number, which is not transitive (1 = NaN = 2, yet 1 < 2). Rust's sort
//! notices and panics with "user-provided comparison function does not
//! correctly implement a total order". Ported JS makes NaN easily
//! (`Number(undefined)`, `0 / 0`), so float sort keys go through these:
//! numbers keep their `partial_cmp` order (so `-0.0 == 0.0`), and NaN sorts
//! after every number in both directions.

use std::cmp::Ordering;

/// Ascending, NaN last.
pub fn cmp_f64(left: f64, right: f64) -> Ordering {
    cmp_f64_nan_last(left, right, false)
}

/// Descending, NaN last.
pub fn cmp_f64_desc(left: f64, right: f64) -> Ordering {
    cmp_f64_nan_last(left, right, true)
}

/// Ascending or descending; NaN last either way.
pub fn cmp_f64_nan_last(left: f64, right: f64, descending: bool) -> Ordering {
    match (left.is_nan(), right.is_nan()) {
        (false, false) => {
            let order = left.partial_cmp(&right).unwrap_or(Ordering::Equal);
            if descending {
                order.reverse()
            } else {
                order
            }
        }
        (left_nan, right_nan) => left_nan.cmp(&right_nan),
    }
}
