//! The migrations after 115 that the seller-api application names columns of, for a test schema that
//! has to be able to answer it.
//!
//! Making a token reads a grant with `batch_delivery` in its column list
//! (`crates/commerce/src/handlers/seller_api.rs`), and a push claims by `rank` and records
//! `delivered_via`, so a schema built from `115_seller_api_grants.sql` alone cannot serve the present
//! application: what a caller gets back is the store's own error and nothing else. This is what the
//! operator ran between the two, in the order they are run, so a test's schema is the schema the code
//! is written against.
//!
//! `include_str!` and not a transcription, and the one part that is taken out of a file rather than run
//! whole is read out of that file too: a copied `alter table` is a second text of the same columns, and
//! the day they change is the day the copy starts to disagree.
#![allow(dead_code)] // each case here uses one half of what this module holds

/// 171 on its own: the listing's change number, which every write of a listing now reads and returns
/// (`handlers/listings.rs` takes it under the row lock, `handlers/seller_api.rs` answers with it). A
/// schema without the column cannot serve a listing write at all: the statement naming it fails, and
/// what the caller gets is the store's own error. It is the first of the four below, and it stands
/// alone for a schema that does not want the event log behind it.
pub const LISTING_REVISION_SQL: &str =
    include_str!("../../../../../scripts/sql/171_listing_revision.sql");

/// 199: the day a tool's token stops, and its day of writes. `authenticate` and the count of ten read
/// `expires_at` of **every** grant, a hand-made one included, so a schema built from 115 alone cannot
/// answer a token at all — not because a hand-made grant has an end, but because the column it says
/// `null` in is not there.
pub const TOOL_SIGN_IN_SQL: &str = include_str!("../../../../../scripts/sql/199_tool_sign_ins.sql");

/// 171, 178, 179, 182 and 199, in the order they are applied, after 096, 115 and 166. The order is not a
/// style: 179 keys an event by the change number 171 gives a listing and by the position 178 gives the
/// log, and it refuses to run without either, and 182 replaces 179's function and refuses to run
/// without that. 199 stands last because it is the only one that touches `seller_api_grants` after 115
/// and does not care what the event log looks like.
pub const LATER: [&str; 5] = [
    LISTING_REVISION_SQL,
    include_str!("../../../../../scripts/sql/178_seller_event_position.sql"),
    include_str!("../../../../../scripts/sql/179_seller_event_trigger.sql"),
    BATCH_DELIVERY_SQL,
    TOOL_SIGN_IN_SQL,
];

const BATCH_DELIVERY_SQL: &str =
    include_str!("../../../../../scripts/sql/182_seller_batch_delivery.sql");

/// Only the two `alter table … add column` statements of 182, read out of the file between the marks it
/// carries, for a schema that cannot take 182 whole.
///
/// It cannot, because 182 checks for 179's function before it writes anything, and 179 checks for
/// `marketplace_cardtrader_product_links` — a test's listings table, trimmed to the columns its
/// handler reads, has no product links for an event to name a product from. What the application needs
/// to answer a token is the grant's own columns; the two indexes and the fan-out are the parts that
/// want the rest of the schema, and a case that is not measuring a claim's walk has no business
/// building them.
pub fn columns_of_182() -> String {
    const BEGIN: &str = "-- columns begin";
    const END: &str = "-- columns end";
    let after = &BATCH_DELIVERY_SQL[BATCH_DELIVERY_SQL
        .find(BEGIN)
        .expect("182 marks the columns it adds")
        + BEGIN.len()..];
    let end = after.find(END).expect("and marks where they end");
    after[..end].trim().to_string()
}
