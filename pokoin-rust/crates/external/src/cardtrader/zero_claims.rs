//! One copy, one line: how many copies of a box one Zero picking line may
//! still claim (docs/CARDTRADER_ZERO.md "One copy, one line").
//!
//! The pick handler (pokoin-commerce `zero_picks`) and the Zero list (the
//! `taken` flags of `ownTaken` / `candidates[]`) both answer through
//! [`check_claim`], so the list never offers a box the server would refuse.
//!
//! Inputs, for a pick of `quantity` copies by one line from box X:
//! - `stock`: X's `quantity_available`. The handler reads it from the row it
//!   locked. Every sale has already taken its copies out of it (the CardTrader
//!   webhook decrement), and so has every live swap *from* X (a swap takes the
//!   copies out of the picked box). A finalize changes no stock.
//! - [`BoxClaims`]: the live picks (`state = 'picked'`) on X of the *other*
//!   lines of the same scope (seller and CardTrader order). Another line is
//!   another `(item_id, line_key)`; two lines of one item (webhook allocations
//!   over two boxes) are two lines.
//!
//! The rule:
//! - **Finalize** (the line's own allocated box, whose sold copies CardTrader
//!   and Pokoin already deducted from `stock` before picking began): always
//!   allowed. Multiple separate order items sold from the same multi-copy box
//!   (for example 6 buyers each buying 1 copy from a 6-copy box now at
//!   `stock = 0`) each finalize their own sold copy without double-subtracting
//!   `claims.finalized` from `stock`. Same-item duplicate box claims and
//!   same-line cross-box picks are enforced separately in
//!   `zero_picks::plan_claimed_pick` and `zero::annotate_claims`.
//! - **Swap** (another identical box): takes `quantity` unsold copies out of
//!   `stock` (which is already net of every sale and every live swap from X, so
//!   `claims.finalized` is not subtracted again). Allowed when
//!   `stock >= quantity`.
//!
//! Refusals on `Swap`: [`Refusal::CopyAlreadyPicked`] when `stock < quantity`
//! and other lines hold live picks on X; [`Refusal::InsufficientQuantity`] when
//! no other line holds live picks on X.
//!
//! A client cannot raise any of these numbers: they come from the locked row
//! and the stored pick rows. Capacity is per order, not across orders.
//!
//! One line, one box is the other half ([`line_picked_elsewhere`]): a line that
//! already has a live pick on another copy is refused with
//! [`LINE_ALREADY_PICKED`] and the list stops offering its other boxes, so two
//! tabs of one line cannot move two boxes for one sale.

/// The error code of a claim refused because other lines have the copies.
pub const COPY_ALREADY_PICKED: &str = "copy_already_picked";
/// The message shown with it.
pub const COPY_ALREADY_PICKED_MESSAGE: &str =
    "That box's copy was already picked for another line; choose another box";

/// The error code of a pick refused because the line already picked a box.
pub const LINE_ALREADY_PICKED: &str = "line_already_picked";
/// The message shown with it.
pub const LINE_ALREADY_PICKED_MESSAGE: &str =
    "This line was already picked from another box; undo it first";

/// What a pick does with box X.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimKind {
    /// X is the line's own (allocated) box: no stock moves.
    Finalize,
    /// X is another identical box: X loses the copies.
    Swap,
}

/// The live picks on one box of the other lines of the same order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoxClaims {
    /// How many live pick rows (any kind).
    pub picks: i64,
    /// Copies of the live `finalize` rows among them.
    pub finalized: i64,
    /// Copies of the live `swap` rows among them.
    pub swaps: i64,
}

impl BoxClaims {
    /// Count one live pick row of `kind` (`"finalize"` / `"swap"`).
    pub fn add(&mut self, kind: &str, quantity: i64) {
        self.picks += 1;
        let q = quantity.max(0);
        if kind == "swap" {
            self.swaps += q;
        } else {
            self.finalized += q;
        }
    }

    pub fn any(&self) -> bool {
        self.picks > 0
    }
}

/// Why [`check_claim`] refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// `copy_already_picked`: other lines of the order have the copies.
    CopyAlreadyPicked,
    /// `insufficient_quantity`: the box holds fewer copies than the request.
    InsufficientQuantity,
}

/// Whether one line may claim `quantity` copies of a box holding `stock`,
/// given the other lines' `claims` on it (see the module doc).
pub fn check_claim(
    kind: ClaimKind,
    stock: i64,
    claims: BoxClaims,
    quantity: i64,
) -> Result<(), Refusal> {
    let stock = stock.max(0);
    match kind {
        // Another line's live swap physically emptied this box (stock == 0):
        // refuse finalizing it until that swap is undone.
        ClaimKind::Finalize if claims.swaps > 0 && stock == 0 => {
            Err(Refusal::CopyAlreadyPicked)
        }
        // Finalizing the line's own allocated box takes sold copies that were
        // already deducted from `stock` before picking began. Multiple lines
        // sold from the same multi-copy box all finalize cleanly.
        ClaimKind::Finalize => Ok(()),
        // Swapping into another box consumes unsold copies directly from
        // `stock` (already net of every sale and every live swap).
        ClaimKind::Swap if stock >= quantity => Ok(()),
        ClaimKind::Swap if stock == 0 && claims.any() => Err(Refusal::CopyAlreadyPicked),
        ClaimKind::Swap => Err(Refusal::InsufficientQuantity),
    }
}

/// The list's `taken`: this line cannot have the box because of other lines.
pub fn taken(kind: ClaimKind, stock: i64, claims: BoxClaims, quantity: i64) -> bool {
    check_claim(kind, stock, claims, quantity) == Err(Refusal::CopyAlreadyPicked)
}

/// Whether two line keys name one sale line of `item_id`.
///
/// The list ties a line to a copy as `{itemId}@{listingId}` and names only the
/// item when it cannot (docs/CARDTRADER_ZERO.md "One line per box", `zero.rs`
/// `make_line`), so one line reaches the server under either form and at
/// different times: a pick stored under the bare item id and a reload whose
/// line is tied to a copy are the same sale, and so are their picks. Two
/// different `{itemId}@{...}` keys stay two lines: an item the webhook spread
/// over several copies has one line per copy, and each of them picks a box.
/// A key of another item is never this line, bare or tied: the tie is cut at a
/// real `@` after the whole item id, so `12@N1` is not item `11`'s line and
/// `112@N1` is not either. Item ids carry no `@` (the pick request's
/// `invalid_item` / `invalid_line` validation).
pub fn same_line(a: &str, b: &str, item_id: &str) -> bool {
    if item_id.is_empty() {
        // No id to cut at: only the identical key is the same line.
        return a == b;
    }
    let of_item = |key: &str| {
        key == item_id
            || key
                .strip_prefix(item_id)
                .is_some_and(|rest| rest.starts_with('@'))
    };
    of_item(a) && of_item(b) && (a == b || a == item_id || b == item_id)
}

/// The copies a line already holds on a box other than `listing_id`.
///
/// A line is one box of one item (docs/CARDTRADER_ZERO.md "One line per box"),
/// so its first live pick settles it: a pick of the same line from another
/// copy would move two boxes for one sale. `rows` are the item's live picks on
/// every copy (`(line_key, listing_id, quantity)`); the same copy is not
/// counted: it is the idempotent replay. Lines are compared with
/// [`same_line`], so a row stored under either key form of the line counts.
pub fn line_picked_elsewhere(
    rows: &[(String, String, i64)],
    item_id: &str,
    line_key: &str,
    listing_id: &str,
) -> i64 {
    rows.iter()
        .filter(|(key, copy, _)| same_line(key, line_key, item_id) && copy != listing_id)
        .map(|(_, _, quantity)| *quantity)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::ClaimKind::{Finalize, Swap};
    use super::*;

    fn claims(rows: &[(&str, i64)]) -> BoxClaims {
        let mut out = BoxClaims::default();
        for (kind, quantity) in rows {
            out.add(kind, *quantity);
        }
        out
    }

    const NONE: &[(&str, i64)] = &[];

    #[test]
    fn multiple_lines_allocated_to_same_sold_out_box_all_finalize() {
        // Box held 6 copies, all 6 sold across 6 separate Zero order items (stock now 0).
        // Finalizing lines 1..6 must all succeed without blocking copies 2..6.
        assert_eq!(check_claim(Finalize, 0, claims(NONE), 1), Ok(()));
        let after_one = claims(&[("finalize", 1)]);
        assert_eq!(check_claim(Finalize, 0, after_one, 1), Ok(()));
        assert!(!taken(Finalize, 0, after_one, 1));
        let after_five = claims(&[("finalize", 5)]);
        assert_eq!(check_claim(Finalize, 0, after_five, 1), Ok(()));
        assert!(!taken(Finalize, 0, after_five, 1));
    }

    #[test]
    fn finalize_does_not_double_subtract_from_remaining_unsold_stock() {
        // Box held 4 copies: 3 sold (stock now 1 unsold copy).
        // After line 1 finalizes, line 2 & line 3 can still finalize, AND another line
        // can swap to take the 1 remaining unsold copy.
        let after_one = claims(&[("finalize", 1)]);
        assert_eq!(check_claim(Finalize, 1, after_one, 1), Ok(()));
        assert_eq!(check_claim(Swap, 1, after_one, 1), Ok(()));
        assert!(!taken(Swap, 1, after_one, 1));
        // Once that unsold copy is swapped out (stock now 0), further swaps are refused.
        let after_swap = claims(&[("finalize", 1), ("swap", 1)]);
        assert_eq!(
            check_claim(Swap, 0, after_swap, 1),
            Err(Refusal::CopyAlreadyPicked)
        );
        assert!(taken(Swap, 0, after_swap, 1));
    }

    #[test]
    fn swap_into_sold_out_box_is_refused_with_copy_already_picked_when_claimed() {
        let first = claims(&[("finalize", 1)]);
        assert_eq!(
            check_claim(Swap, 0, first, 1),
            Err(Refusal::CopyAlreadyPicked)
        );
        assert!(taken(Swap, 0, first, 1));
        // Without any live claim on X, 0 stock is plain InsufficientQuantity.
        assert_eq!(
            check_claim(Swap, 0, claims(NONE), 1),
            Err(Refusal::InsufficientQuantity)
        );
        assert!(!taken(Swap, 0, claims(NONE), 1));
    }

    #[test]
    fn a_finalize_after_another_lines_swap_took_the_last_copy_is_refused() {
        let after_swap = claims(&[("swap", 1)]);
        assert_eq!(
            check_claim(Finalize, 0, after_swap, 1),
            Err(Refusal::CopyAlreadyPicked)
        );
        assert!(taken(Finalize, 0, after_swap, 1));
        // If unsold stock still remains, a finalize on the box is still allowed.
        assert_eq!(check_claim(Finalize, 1, after_swap, 1), Ok(()));
    }

    #[test]
    fn a_request_larger_than_what_is_left_stays_insufficient_quantity() {
        // Box holds 3 unsold copies: swap 2 (stock -> 1), then swap 1 (stock -> 0), then refused.
        assert_eq!(check_claim(Swap, 3, claims(NONE), 2), Ok(()));
        let after_two = claims(&[("swap", 2)]);
        assert_eq!(check_claim(Swap, 1, after_two, 1), Ok(()));
        // Asking for 2 when 1 unsold copy remains is InsufficientQuantity, not CopyAlreadyPicked.
        assert_eq!(
            check_claim(Swap, 1, after_two, 2),
            Err(Refusal::InsufficientQuantity)
        );
        assert!(!taken(Swap, 1, after_two, 2));
        let after_three = claims(&[("swap", 2), ("swap", 1)]);
        assert_eq!(
            check_claim(Swap, 0, after_three, 1),
            Err(Refusal::CopyAlreadyPicked)
        );
    }

    #[test]
    fn a_line_is_one_line_whichever_key_form_it_sends() {
        assert!(same_line("11", "11", "11"));
        assert!(same_line("11", "11@N1", "11"));
        assert!(same_line("11@N1", "11", "11"));
        assert!(same_line("11@N1", "11@N1", "11"));
        assert!(!same_line("11@N1", "11@N2", "11"));
        assert!(!same_line("112@N1", "11", "11"));
        assert!(!same_line("12@N1", "11@N1", "11"));
    }

    #[test]
    fn a_line_picked_from_one_box_holds_no_other_box() {
        let rows = vec![
            ("11@N1".to_string(), "N1".to_string(), 1),
            ("11@N2".to_string(), "N2".to_string(), 2),
        ];
        assert_eq!(line_picked_elsewhere(&rows, "11", "11@N1", "N1"), 0);
        assert_eq!(line_picked_elsewhere(&rows, "11", "11@N1", "N3"), 1);
        assert_eq!(line_picked_elsewhere(&rows, "11", "11", "N3"), 3);
    }
}
