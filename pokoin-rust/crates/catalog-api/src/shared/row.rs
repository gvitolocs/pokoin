//! Port of `_marketplace_row.js` — row normalization shared by every
//! marketplace card mapper.

use serde_json::{Map, Value};
use std::sync::OnceLock;

use super::js;

/// `hasCollectorNumber(value)`.
pub fn has_collector_number(value: Option<&Value>) -> bool {
    let text = js::string_or_empty(value).trim().to_lowercase();
    collector_re().is_match(&text)
}

/// `ctIdFromRow(row)` — the CardTrader id of a leftover row (`ct_id`, else
/// the halved public id).
pub fn ct_id_from_row(row: &Value) -> String {
    let ct = js::number(js::get(row, "ct_id").or_else(|| js::get(row, "ctId")));
    if js::is_safe_integer(ct) && ct > 0.0 {
        return super::js::number_to_string(ct);
    }
    let id = js::number(js::get(row, "card_id").or_else(|| js::get(row, "id")));
    if js::is_safe_integer(id) && id > 0.0 && id as i64 % 2 == 0 {
        return super::js::number_to_string(id / 2.0);
    }
    String::new()
}

/// `rewriteCdnKeyPrefix(url, fromId, toId)` — `(previews/)?{from}_` to
/// `(previews/)?{to}_` everywhere in the key.
pub fn rewrite_cdn_key_prefix(url: &str, from_id: &str, to_id: &str) -> String {
    let from = from_id.trim();
    let to = to_id.trim();
    if url.is_empty() || from.is_empty() || to.is_empty() || from == to {
        return url.to_string();
    }
    if !from.bytes().all(|b| b.is_ascii_digit()) || !to.bytes().all(|b| b.is_ascii_digit()) {
        return url.to_string();
    }
    // Same result as replace_all of `(^|/)(previews/)?{from}_`, without
    // compiling a regex per URL (six URLs a card made a 250-card set page
    // compile ~1,500 regexes, most of its Rust time on the Pi).
    let key = format!("{from}_");
    let mut out = String::with_capacity(url.len() + 8);
    let mut copied = 0;
    let mut p = 0;
    while p < url.len() {
        if let Some((keep, end)) = key_prefix_at(url, p, &key) {
            out.push_str(&url[copied..p + keep]);
            out.push_str(to);
            out.push('_');
            p = end;
            copied = end;
        } else {
            p += 1;
        }
    }
    out.push_str(&url[copied..]);
    out
}

/// A `(^|/)(previews/)?{key}` match starting at byte `p`: (bytes kept before
/// the id, end of the match). Only `p == 0` and `/` positions can start one.
fn key_prefix_at(url: &str, p: usize, key: &str) -> Option<(usize, usize)> {
    let from = |lead: usize| -> Option<(usize, usize)> {
        let rest = &url[p + lead..];
        if rest.strip_prefix("previews/").is_some_and(|r| r.starts_with(key)) {
            return Some((lead + 9, p + lead + 9 + key.len()));
        }
        rest.starts_with(key).then(|| (lead, p + lead + key.len()))
    };
    if p == 0 {
        if let Some(found) = from(0) {
            return Some(found);
        }
    }
    if url.as_bytes().get(p) == Some(&b'/') {
        return from(1);
    }
    None
}

/// `rewriteCdnPokoinPrefix(url, row)` — prefixed multi-game keys stay raw
/// CardTrader ids; Pokemon leftover keys rewrite to the public card id.
pub fn rewrite_cdn_pokoin_prefix(url: Option<&Value>, row: &Value) -> String {
    let source = js::string_or_empty(url);
    if multigame_re().is_match(&source) {
        return source;
    }
    let pokoin = js::string_or_empty(js::get(row, "card_id").or_else(|| js::get(row, "id")));
    let mut scoped = row.clone();
    if let Some(map) = scoped.as_object_mut() {
        // ctIdFromRow({ ...row, card_id: pokoin || row.card_id })
        if !pokoin.is_empty() {
            map.insert("card_id".to_string(), Value::String(pokoin.clone()));
        }
    }
    let ct = ct_id_from_row(&scoped);
    rewrite_cdn_key_prefix(&source, &ct, &pokoin)
}

/// The image keys `_marketplace_row.js` rewrites.
pub const IMAGE_KEYS: [&str; 7] = [
    "image_url",
    "cdn_image_url",
    "preview_image_url",
    "homepage_image_url",
    "imageUrl",
    "previewImageUrl",
    "homepageImageUrl",
];

/// `isFragilePreviewWebp(url)`.
pub fn is_fragile_preview_webp(url: &str) -> bool {
    fragile_preview_webp_re().is_match(url)
}

/// `isRasterCardImage(url)`.
pub fn is_raster_card_image(url: &str) -> bool {
    raster_re().is_match(url)
}

/// `preferDecodableTileImage(row)` — in place.
pub fn prefer_decodable_tile_image(row: &mut Map<String, Value>) {
    let view = Value::Object(row.clone());
    let image = js::string_chain(&[
        js::get(&view, "image_url"),
        js::get(&view, "cdn_image_url"),
        js::get(&view, "imageUrl"),
    ]);
    let preview = js::string_chain(&[
        js::get(&view, "preview_image_url"),
        js::get(&view, "previewImageUrl"),
    ]);
    if is_fragile_preview_webp(&preview) && is_raster_card_image(&image) {
        row.insert(
            "preview_image_url".to_string(),
            Value::String(image.clone()),
        );
        if !matches!(row.get("previewImageUrl"), None | Some(Value::Null)) {
            row.insert("previewImageUrl".to_string(), Value::String(image));
        }
    }
}

/// `isMarketAvailable(row)`.
pub fn is_market_available(row: &Value) -> bool {
    let stock = js::number_chain(&[
        js::get(row, "stock"),
        js::get(row, "listed_quantity"),
        js::get(row, "cardtraderListedQuantity"),
        js::get(row, "cardtrader_listed_quantity"),
    ]);
    let listing_count = js::number_chain(&[
        js::get(row, "cardtraderEligibleListingCount"),
        js::get(row, "cardtrader_eligible_listing_count"),
    ]);
    let has_trader = js::get(row, "hasCardTraderListing") == Some(&Value::Bool(true))
        || js::get(row, "has_cardtrader_listing") == Some(&Value::Bool(true))
        || js::get(row, "cardtrader_available") == Some(&Value::Bool(true))
        || (listing_count.is_finite() && listing_count > 0.0);
    (stock.is_finite() && stock > 0.0) || has_trader
}

/// `normalizeMarketplaceRow(row)`.
pub fn normalize_marketplace_row(row: &Value) -> Value {
    let mut normalized = row.as_object().cloned().unwrap_or_default();

    let collector_number = js::or(
        js::get(row, "card_number"),
        js::or(
            js::get(row, "expansion_number"),
            js::get(row, "version").unwrap_or(&Value::Null),
        ),
    )
    .clone();
    if has_collector_number(Some(&collector_number)) {
        normalized.insert("item_kind".to_string(), Value::String("single".into()));
        normalized.insert("product_type".to_string(), Value::String("card".into()));
    }

    let ct = ct_id_from_row(row);
    let ct_id_value = js::get(row, "ct_id");
    let ct_id_blank = match ct_id_value {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        _ => false,
    };
    if !ct.is_empty() && ct_id_blank {
        if let Ok(n) = ct.parse::<f64>() {
            normalized.insert("ct_id".to_string(), js::js_json_number(n));
        }
    }

    let view = Value::Object(normalized.clone());
    for key in IMAGE_KEYS {
        if js::truthy(js::get(&view, key)) {
            let rewritten = rewrite_cdn_pokoin_prefix(js::get(&view, key), &view);
            normalized.insert(key.to_string(), Value::String(rewritten));
        }
    }

    let available = is_market_available(&Value::Object(normalized.clone()));
    normalized.insert("isMarketAvailable".to_string(), Value::Bool(available));
    normalized.insert("inStock".to_string(), Value::Bool(available));

    prefer_decodable_tile_image(&mut normalized);
    Value::Object(normalized)
}

/// `normalizeMarketplaceRows(rows)`.
pub fn normalize_marketplace_rows(rows: &[Value]) -> Vec<Value> {
    rows.iter().map(normalize_marketplace_row).collect()
}

fn collector_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(^|[^0-9])[0-9]{1,4}[a-z]?/[0-9]{1,4}([^0-9]|$)").expect("valid regex")
    })
}

fn multigame_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(?:^|/)(?:one-piece|riftbound|magic|yugioh|lorcana|flesh-and-blood|digimon|dragon-ball-super|vanguard|star-wars|union-arena|gundam|sorcery|palworld|cyberpunk|weiss-schwarz|final-fantasy|force-of-will|world-of-warcraft|battle-spirits-saga|star-wars-destiny|dragon-born|my-little-pony|the-spoils|shadowverse-evolve|grand-archive|universus|buddyfight|wixoss|hololive|elestrals|metazoo|alpha-clash|rush-of-ikorr|cookierun|godzilla|dragon-ball-z|naruto|kryptik|akora|lightseekers|bakugan|age-of-sigmar-champions|gate-ruler|argent-saga|metax|caster-chronicles|exodus|transformers|munchkin|hellbreak|chrono-clash|zombie-world-order)/",
        )
        .expect("valid regex")
    })
}

fn fragile_preview_webp_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)/previews/[^?\s]+\.webp(?:\?|$)").expect("valid regex")
    })
}

fn raster_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?i)\.(?:jpe?g|png)(?:\?|$)").expect("valid regex"))
}
