//! Marketplace image diagnostics, ported from `_marketplace_image_log.js`.
//!
//! The Node writer keeps an in-process ring buffer and logs one structured line
//! per served image; there is no database table. The useful, testable part is
//! the derivation: the numeric prefix of an image URL and what that prefix
//! refers to (the CardTrader id, the public card id, or neither).

use serde_json::{json, Value};

/// The `\d+` that follows a preview path segment, e.g. `.../previews/123_foo.jpg`.
pub fn image_prefix(url: &str) -> String {
    let bytes: Vec<char> = url.chars().collect();
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == '/' {
            let mut cursor = index + 1;
            let previews = "previews/";
            if url[index + 1..].starts_with(previews) {
                cursor = index + 1 + previews.len();
            }
            let start = cursor;
            while cursor < bytes.len() && bytes[cursor].is_ascii_digit() {
                cursor += 1;
            }
            if cursor > start && cursor < bytes.len() && bytes[cursor] == '_' {
                return bytes[start..cursor].iter().collect();
            }
        }
        index += 1;
    }
    String::new()
}

/// `prefixKind(cardId, ctId, url)`.
pub fn prefix_kind(card_id: &str, ct_id: &str, url: &str) -> &'static str {
    let prefix = image_prefix(url);
    if prefix.is_empty() {
        return "none";
    }
    let card = card_id.trim();
    let ct = ct_id.trim();
    if !ct.is_empty() && prefix == ct {
        return "ct_id";
    }
    if !card.is_empty() && prefix == card {
        return "public_id";
    }
    // The public card id is the doubled CardTrader id.
    if !card.is_empty() {
        if let Ok(number) = card.parse::<i64>() {
            if number % 2 == 0 && number / 2 >= 0 && prefix == (number / 2).to_string() {
                return "ct_id";
            }
        }
    }
    "other"
}

fn clean(value: Option<&Value>, max: usize) -> String {
    value
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .chars()
        .take(max)
        .collect()
}

/// `recordMarketplaceImage`: the structured entry written for one served image.
pub fn marketplace_image_entry(input: &Value, at_iso: &str) -> Value {
    let card_id = clean(input.get("cardId"), 32);
    let ct_id = clean(input.get("ctId"), 32);
    let url = clean(input.get("url"), 300);
    json!({
        "at": at_iso,
        "source": if clean(input.get("source"), 80).is_empty() {
            "unknown".to_string()
        } else {
            clean(input.get("source"), 80)
        },
        "status": if clean(input.get("status"), 40).is_empty() {
            "served".to_string()
        } else {
            clean(input.get("status"), 40)
        },
        "route": clean(input.get("route"), 240),
        "cardId": card_id,
        "ctId": ct_id,
        "name": clean(input.get("name"), 80),
        "url": url,
        "fallbackUrl": clean(input.get("fallbackUrl"), 300),
        "prefix": image_prefix(&url),
        "prefixKind": prefix_kind(&card_id, &ct_id, &url),
        "error": clean(input.get("error"), 200),
        "sessionId": clean(input.get("sessionId"), 80),
    })
}
