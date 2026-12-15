//! TCGNotify's Cardmarket asks (`tcgnotify.com/api/products`).
//!
//! TCGNotify's `id` is the Cardmarket idProduct and its top-level `min_price`
//! is the cheapest current listing across languages — the same number
//! Cardmarket's own guide calls `low`. Only that field is taken: the dump's
//! `low_price`, `high_price` and both foil fields are zero on every row, and
//! it has no trend or 1/7/30-day averages, so those stay with the official
//! guide (see `overlay_tcgnotify_low` in the `external` crate).
//!
//! Names are Italian-localized even for international cards, so nothing here
//! matches on name — the id is the join.

use serde_json::Value;

/// One product's ask on the day TCGNotify last updated it.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub game: String,
    pub id_product: i64,
    /// `YYYY-MM-DD`, from the product's own `updated_at`.
    pub day: String,
    pub min_price: Option<f64>,
}

/// The Pokoin game slug of a Cardmarket product URL, or `None` for a game
/// TCGNotify tracks but Pokoin does not price.
fn game_of(link: &str) -> Option<&'static str> {
    if link.contains("/Pokemon/") {
        Some("pokemon")
    } else if link.contains("/Lorcana/") {
        Some("lorcana")
    } else if link.contains("/Riftbound/") {
        Some("riftbound")
    } else {
        None
    }
}

fn positive(value: Option<&Value>) -> Option<f64> {
    let n = value?.as_f64()?;
    (n.is_finite() && n > 0.0).then_some(n)
}

/// Parse a dump: either the bare product array or a `/api/products` page
/// (`{products: [...]}`). Products without a usable id, day or known game are
/// skipped and counted, never guessed.
pub fn parse_dump(value: &Value) -> Result<(Vec<Ask>, usize), String> {
    let products = match value {
        Value::Array(items) => items,
        Value::Object(_) => match value.get("products").and_then(Value::as_array) {
            Some(items) => items,
            None => return Err("dump has no products array".into()),
        },
        _ => return Err("dump is neither an array nor a products page".into()),
    };
    let mut asks = Vec::new();
    let mut skipped = 0usize;
    for product in products {
        let id = product
            .get("id")
            .and_then(|v| v.as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| v.as_i64()));
        let day = product
            .get("updated_at")
            .and_then(Value::as_str)
            .filter(|s| s.len() >= 10)
            .map(|s| s[..10].to_string());
        let game = product.get("link").and_then(Value::as_str).and_then(game_of);
        let (Some(id_product), Some(day), Some(game)) = (id, day, game) else {
            skipped += 1;
            continue;
        };
        if chrono::NaiveDate::parse_from_str(&day, "%Y-%m-%d").is_err() {
            skipped += 1;
            continue;
        }
        asks.push(Ask {
            game: game.to_string(),
            id_product,
            day,
            min_price: positive(product.get("min_price")),
        });
    }
    Ok((asks, skipped))
}
