//! Where a seller's listing came from (docs/INVENTORY_ORIGIN.md). The SPA
//! twin is `market/src/inventory-origin.js`; both keep the same rules.

/// Every origin id, in the order the inventory filter lists them.
pub const ORIGINS: [&str; 6] = ["pokoin", "cardrails", "cardtrader", "cardmarket", "tcgplayer", "csv"];

/// The origin of one listing row. `cardrails_key`: the row was created by the
/// Card Rails Seller API connector (a `cardrails:` key in
/// `seller_api_listing_keys`), whose rows keep the default `source`.
/// An import `source` beats the key: Card Rails also binds keys to listings
/// it pulled in from an existing CardTrader import, and those came from
/// CardTrader. A `ct:` source listing id alone says nothing: Pokoin rows
/// pushed to CardTrader carry one too.
pub fn listing_origin(source: &str, source_listing_id: &str, cardrails_key: bool) -> &'static str {
    let source = source.trim().to_ascii_lowercase();
    let id = source_listing_id.trim().to_ascii_lowercase();
    match source.as_str() {
        "cardtrader_seller_import" | "cardtrader_csv_import" | "cardtrader_live" | "cardtrader" => "cardtrader",
        "powertools_csv_import" | "cardmarket_csv_import" => "cardmarket",
        "tcgplayer_csv_import" => "tcgplayer",
        "stock_csv_import" => "csv",
        _ if cardrails_key => "cardrails",
        _ if id.starts_with("pt:") || id.starts_with("cm:") => "cardmarket",
        _ if id.starts_with("tp:") => "tcgplayer",
        _ => "pokoin",
    }
}
