//! Where a seller's listing came from (docs/INVENTORY_ORIGIN.md). The SPA
//! twin is `market/src/inventory-origin.js`; both keep the same rules.

/// Every origin id, in the order the inventory filter lists them.
pub const ORIGINS: [&str; 6] = ["pokoin", "cardrails", "cardtrader", "cardmarket", "tcgplayer", "csv"];

/// The origin of one listing row. `cardrails_key`: the row was *created* by the
/// Card Rails Seller API connector (a `created` binding on a `cardrails` grant
/// in `seller_api_listing_keys`, migration 166), whose rows keep the default
/// `source`.
/// Pokoin's own writers outrank that key: they stamp the source that really
/// brought the card to Pokoin (a Scan Desk batch, an NFT, a collection import),
/// and Card Rails also binds `matched` keys to rows it found on the shelf —
/// those are not connector creations. An import `source` beats the key too: a
/// CardTrader import Card Rails matched came from CardTrader. A `ct:` source
/// listing id alone says nothing: Pokoin rows pushed to CardTrader carry one too.
pub fn listing_origin(source: &str, source_listing_id: &str, cardrails_key: bool) -> &'static str {
    let source = source.trim().to_ascii_lowercase();
    let id = source_listing_id.trim().to_ascii_lowercase();
    match source.as_str() {
        "cardtrader_seller_import" | "cardtrader_csv_import" | "cardtrader_live" | "cardtrader" => "cardtrader",
        "powertools_csv_import" | "cardmarket_csv_import" => "cardmarket",
        "tcgplayer_csv_import" => "tcgplayer",
        "stock_csv_import" => "csv",
        "pokoin_scan_batch" | "pokoin_user_nft" | "pokoin_collection_import" => "pokoin",
        _ if cardrails_key => "cardrails",
        _ if id.starts_with("pt:") || id.starts_with("cm:") => "cardmarket",
        _ if id.starts_with("tp:") => "tcgplayer",
        _ => "pokoin",
    }
}

#[cfg(test)]
mod tests {
    use super::listing_origin;

    /// Every origin id is reachable from a source alone.
    #[test]
    fn origin_labels() {
        assert_eq!(listing_origin("pokoin_user_listing", "", false), "pokoin");
        assert_eq!(listing_origin("", "cardrails:x", true), "cardrails");
        assert_eq!(listing_origin("cardtrader_seller_import", "", false), "cardtrader");
        assert_eq!(listing_origin("cardmarket_csv_import", "", false), "cardmarket");
        assert_eq!(listing_origin("tcgplayer_csv_import", "", false), "tcgplayer");
        assert_eq!(listing_origin("stock_csv_import", "", false), "csv");
    }

    /// Pokoin wrote the row itself: a connector key never calls it Card Rails.
    #[test]
    fn pokoin_sources_outrank_the_cardrails_key() {
        for source in ["pokoin_scan_batch", "pokoin_user_nft", "pokoin_collection_import"] {
            assert_eq!(listing_origin(source, "", true), "pokoin", "{source}");
        }
        // Mixed case and padding are the same source.
        assert_eq!(listing_origin(" Pokoin_Scan_Batch ", "", true), "pokoin");
    }

    /// The default source is how a connector creation is recognised, and only a
    /// `created` binding reaches here (166): a `matched` one keeps its channel.
    #[test]
    fn cardrails_key_marks_a_connector_creation() {
        assert_eq!(listing_origin("pokoin_user_listing", "", true), "cardrails");
        assert_eq!(listing_origin("pokoin_user_listing", "", false), "pokoin");
        assert_eq!(listing_origin("cardtrader_seller_import", "", true), "cardtrader");
    }

    /// A `ct:` id says nothing: Pokoin rows pushed to CardTrader carry one.
    /// The external market prefixes say which market the copy came from.
    #[test]
    fn source_listing_id_prefixes() {
        assert_eq!(listing_origin("", "ct:456705610", false), "pokoin");
        assert_eq!(listing_origin("pokoin_user_listing", "ct:456705610", false), "pokoin");
        assert_eq!(listing_origin("", "PT:123", false), "cardmarket");
        assert_eq!(listing_origin("", "cm:123", false), "cardmarket");
        assert_eq!(listing_origin("", "tp:123", false), "tcgplayer");
    }
}
