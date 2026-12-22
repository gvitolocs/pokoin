//! Pokoin catalog row shaping for the React clients — a port of the parts of
//! `_marketplace_react_card.js`, `_marketplace_row.js` and
//! `marketplace-portfolio.js` the portfolio BFF needs.
//!
//! Rules that must not drift:
//! * grid/hero image URLs are always the full raster image, never `/previews/`;
//! * a foreign leftover key (another card's picture, e.g. an old halved
//!   `ct_id/2` prefix) is dropped so the per-id preview is used instead;
//! * CardTrader image hosts are blanked — Pokoin CDN art only;
//! * `cdn.pokoin.com` URLs are rewritten to the same-origin `/card-images` path.

use std::collections::HashMap;

use serde_json::{json, Map, Value as Json};

use crate::error::ApiError;

/// `cleanText(value, max)`. Note the Node helper only trims.
pub fn clean_text(value: &str, max: usize) -> String {
    value.trim().chars().take(max).collect()
}

fn field_str(row: &Json, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| row.get(*key))
        .map(json_to_js_string)
        .unwrap_or_default()
}

/// Whether a JSON value is falsy the way JavaScript means it.
fn is_falsy(value: &Json) -> bool {
    match value {
        Json::Null => true,
        Json::String(text) => text.is_empty(),
        Json::Bool(flag) => !*flag,
        Json::Number(number) => number.as_f64() == Some(0.0),
        _ => false,
    }
}

/// `a || b || c || ''` — the first truthy key, as a string.
fn or_str(row: &Json, keys: &[&str]) -> String {
    for key in keys {
        if let Some(value) = row.get(*key) {
            if !is_falsy(value) {
                return json_to_js_string(value);
            }
        }
    }
    String::new()
}

/// `a ?? b ?? ''` — the first key that is not null or missing.
fn nullish_str(row: &Json, keys: &[&str]) -> String {
    for key in keys {
        if let Some(value) = row.get(*key) {
            if !value.is_null() {
                return json_to_js_string(value);
            }
        }
    }
    String::new()
}

/// `String(value || '')` for the value shapes these rows hold.
fn json_to_js_string(value: &Json) -> String {
    match value {
        Json::String(text) => text.clone(),
        Json::Number(number) => number.to_string(),
        Json::Bool(flag) => flag.to_string(),
        Json::Null => String::new(),
        other => other.to_string(),
    }
}

/// `Number(value)` — `None` for the shapes JavaScript makes `NaN`/`undefined`.
fn js_number(value: Option<&Json>) -> Option<f64> {
    match value? {
        Json::Number(number) => number.as_f64(),
        Json::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Some(0.0)
            } else {
                trimmed.parse::<f64>().ok()
            }
        }
        Json::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        Json::Null => Some(0.0),
        _ => None,
    }
}

/// `JSON.stringify` of a JS number: an integral value loses its decimal point
/// (`25.0` is `25` on the wire, `12.5` stays `12.5`).
pub fn js_num(value: f64) -> Json {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9.0e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// `Number(value) || 0`.
fn number_or_zero(row: &Json, key: &str) -> f64 {
    js_number(row.get(key))
        .filter(|value| value.is_finite())
        .unwrap_or(0.0)
}

fn is_safe_positive_integer(value: f64) -> bool {
    value.is_finite() && value.fract() == 0.0 && value > 0.0 && value <= 9_007_199_254_740_991.0
}

/// `parseLimit(value, fallback, max)`.
pub fn parse_limit(value: Option<&Json>, fallback: i64, max: i64) -> i64 {
    let Some(value) = value else {
        return fallback;
    };
    if value.is_null() {
        return fallback;
    }
    let Some(number) = js_number(Some(value)) else {
        return fallback;
    };
    if !number.is_finite() {
        return fallback;
    }
    (number.trunc() as i64).clamp(1, max)
}

/// `parsePublicCardId(value)` — digits only, a positive safe integer.
pub fn parse_public_card_id(value: Option<&Json>) -> String {
    let text = match value {
        Some(Json::String(text)) => text.trim().to_string(),
        Some(Json::Number(number)) => number.to_string(),
        _ => return String::new(),
    };
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return String::new();
    }
    match text.parse::<f64>() {
        Ok(number) if is_safe_positive_integer(number) => text,
        _ => String::new(),
    }
}

/// `limitForGame(raw, game)` — Pokemon pages are smaller than the other games.
pub fn limit_for_game(value: Option<&Json>, game: &str) -> i64 {
    if crate::domain::marketplace_game::is_pokemon_game(game) {
        parse_limit(value, 400, 500)
    } else {
        parse_limit(value, 2_000, 2_500)
    }
}

// ---------------------------------------------------------------------------
// Images
// ---------------------------------------------------------------------------

/// Multi-game CDN keys stay raw CardTrader ids.
const MULTIGAME_KEY: &[&str] = &[
    "one-piece",
    "riftbound",
    "magic",
    "yugioh",
    "lorcana",
    "flesh-and-blood",
    "digimon",
    "dragon-ball-super",
    "vanguard",
    "star-wars",
    "union-arena",
    "gundam",
    "sorcery",
    "palworld",
    "cyberpunk",
    "weiss-schwarz",
    "final-fantasy",
    "force-of-will",
    "world-of-warcraft",
    "battle-spirits-saga",
    "star-wars-destiny",
    "dragon-born",
    "my-little-pony",
    "the-spoils",
    "shadowverse-evolve",
    "grand-archive",
    "universus",
    "buddyfight",
    "wixoss",
    "hololive",
    "elestrals",
    "metazoo",
    "alpha-clash",
    "rush-of-ikorr",
    "cookierun",
    "godzilla",
    "dragon-ball-z",
    "naruto",
    "kryptik",
    "akora",
    "lightseekers",
    "bakugan",
    "age-of-sigmar-champions",
    "gate-ruler",
    "argent-saga",
    "metax",
    "caster-chronicles",
    "exodus",
    "transformers",
    "munchkin",
    "hellbreak",
    "chrono-clash",
    "zombie-world-order",
];

/// `/(?:^|\/)(?:slug|…)\//i`
fn has_multigame_prefix(text: &str) -> bool {
    let lowered = text.to_ascii_lowercase();
    let bytes = lowered.as_bytes();
    for slug in MULTIGAME_KEY {
        let mut search = 0usize;
        while let Some(found) = lowered[search..].find(&format!("{slug}/")) {
            let index = search + found;
            if index == 0 || bytes[index - 1] == b'/' {
                return true;
            }
            search = index + 1;
        }
    }
    false
}

/// `normalizeImageUrl(value)` — `cdn.pokoin.com` becomes same-origin.
pub fn normalize_image_url(value: Option<&Json>) -> String {
    let text = value.map(json_to_js_string).unwrap_or_default();
    let text = text.trim().to_string();
    if text.is_empty() {
        return String::new();
    }
    match split_url(&text) {
        Some((host, path)) if host == "cdn.pokoin.com" => format!("/card-images{path}"),
        _ => text,
    }
}

/// The hostname and `path+query` of an absolute URL.
fn split_url(value: &str) -> Option<(String, String)> {
    let rest = value.split("://").nth(1)?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.split(':').next().unwrap_or("").to_ascii_lowercase();
    let mut tail = &rest[authority_end..];
    if let Some(hash) = tail.find('#') {
        tail = &tail[..hash];
    }
    if host.is_empty() {
        return None;
    }
    Some((host, tail.to_string()))
}

/// `isPreviewPath(value)`.
pub fn is_preview_path(value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    let lowered = value.to_ascii_lowercase();
    if lowered.contains("/previews/") || lowered.contains("/preview_") {
        return true;
    }
    // `(?:^|/)preview_<name>.(jpg|jpeg|png|webp)(?:\?|$)`
    let mut search = 0usize;
    while let Some(found) = lowered[search..].find("preview_") {
        let index = search + found;
        if index == 0 || lowered.as_bytes()[index - 1] == b'/' {
            let rest = &lowered[index + "preview_".len()..];
            let end = rest
                .find(['?', '#'])
                .map(|offset| index + "preview_".len() + offset)
                .unwrap_or(lowered.len());
            let candidate = &lowered[index..end];
            for suffix in [".jpg", ".jpeg", ".png", ".webp"] {
                if candidate.ends_with(suffix) {
                    return true;
                }
            }
        }
        search = index + 1;
    }
    false
}

/// `isHomepageWebp(value)`.
pub fn is_homepage_webp(value: &str) -> bool {
    let lowered = value.to_ascii_lowercase();
    match lowered.find("_homepage.webp") {
        Some(index) => {
            let rest = &lowered[index + "_homepage.webp".len()..];
            rest.is_empty() || rest.starts_with('?') || rest.starts_with('#')
        }
        None => false,
    }
}

/// `ctIdFromRow(row)`.
pub fn ct_id_from_row(row: &Json) -> String {
    let ct = js_number(row.get("ct_id").or_else(|| row.get("ctId"))).unwrap_or(f64::NAN);
    if is_safe_positive_integer(ct) {
        return format!("{}", ct as i64);
    }
    let id = js_number(row.get("card_id").or_else(|| row.get("id"))).unwrap_or(f64::NAN);
    if is_safe_positive_integer(id) && (id as i64) % 2 == 0 {
        return format!("{}", (id as i64) / 2);
    }
    String::new()
}

/// `foreignImagePrefix(url, row)` — the leading `\d+_` is not this card's id.
pub fn foreign_image_prefix(url: &str, row: &Json) -> bool {
    let text = url.split(['?', '#']).next().unwrap_or("").to_string();
    if text.is_empty() || has_multigame_prefix(&text) {
        return false;
    }
    // `(?:^|/)(?:previews/)?(\d+)_[^/]*$`
    let Some(prefix) = image_id_prefix(&text) else {
        return false;
    };
    let card = nullish_str(row, &["card_id", "id"]).trim().to_string();
    let ct = ct_id_from_row(row);
    if card.is_empty() && ct.is_empty() {
        return false;
    }
    prefix != card && prefix != ct
}

/// The leading numeric id of an image key, if it has one.
fn image_id_prefix(text: &str) -> Option<String> {
    let name = text.rsplit('/').next()?;
    let name = name.strip_prefix("previews/").unwrap_or(name);
    let name = if text.contains("/previews/") {
        text.rsplit("/previews/").nth(1).unwrap_or(name)
    } else {
        name
    };
    let digits: String = name.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    let rest = &name[digits.len()..];
    if !rest.starts_with('_') {
        return None;
    }
    // `[^/]*$` — nothing but the tail after the prefix.
    Some(digits)
}

/// `rewriteCdnKeyPrefix(url, from, to)`.
pub fn rewrite_cdn_key_prefix(url: &str, from: &str, to: &str) -> String {
    let from = from.trim();
    let to = to.trim();
    if url.is_empty() || from.is_empty() || to.is_empty() || from == to {
        return url.to_string();
    }
    if !from.bytes().all(|byte| byte.is_ascii_digit())
        || !to.bytes().all(|byte| byte.is_ascii_digit())
    {
        return url.to_string();
    }
    // `(^|/)(previews/)?{from}_` -> `$1$2{to}_`
    let needle = format!("{from}_");
    let mut out = String::with_capacity(url.len());
    let mut index = 0usize;
    while let Some(found) = url[index..].find(&needle) {
        let at = index + found;
        // The match must be at the start or right after a slash.
        let boundary_ok = at == 0 || url.as_bytes()[at - 1] == b'/';
        if boundary_ok {
            // `previews/` between the slash and the id moves with the prefix.
            out.push_str(&url[index..at]);
            out.push_str(to);
            out.push('_');
            index = at + needle.len();
        } else {
            out.push_str(&url[index..at + 1]);
            index = at + 1;
        }
    }
    out.push_str(&url[index..]);
    out
}

/// `rewriteCdnPokoinPrefix(url, row)`.
pub fn rewrite_cdn_pokoin_prefix(url: &str, row: &Json) -> String {
    if has_multigame_prefix(url) {
        return url.to_string();
    }
    let pokoin = nullish_str(row, &["card_id", "id"]).trim().to_string();
    let mut ct_row = row.clone();
    if let Some(object) = ct_row.as_object_mut() {
        object.insert(
            "card_id".into(),
            json!(if pokoin.is_empty() {
                field_str(row, &["card_id"])
            } else {
                pokoin.clone()
            }),
        );
    }
    let ct = ct_id_from_row(&ct_row);
    rewrite_cdn_key_prefix(url, &ct, &pokoin)
}

/// `rewriteRowImages(row)` — also marks a dropped foreign full image.
pub fn rewrite_row_images(row: &Json) -> Json {
    let mut rewritten = row.as_object().cloned().unwrap_or_default();
    let raw_image = or_str(
        row,
        &["cdn_image_url", "cdnImageUrl", "image_url", "imageUrl"],
    );
    let image = rewrite_cdn_pokoin_prefix(&raw_image, row);
    let raw_preview = or_str(row, &["preview_image_url", "previewImageUrl"]);
    let preview = rewrite_cdn_pokoin_prefix(&raw_preview, row);
    let raw_homepage = or_str(row, &["homepage_image_url", "homepageImageUrl"]);
    let homepage = rewrite_cdn_pokoin_prefix(&raw_homepage, row);
    rewritten.insert("image_url".into(), json!(image));
    rewritten.insert("preview_image_url".into(), json!(preview));
    rewritten.insert("homepage_image_url".into(), json!(homepage));

    if foreign_image_prefix(&image, row) {
        for key in ["image_url", "cdn_image_url", "imageUrl", "cdnImageUrl"] {
            rewritten.insert(key.into(), json!(""));
        }
        rewritten.insert("_foreignFullImage".into(), json!(true));
    }
    if foreign_image_prefix(&preview, row) {
        for key in ["preview_image_url", "previewImageUrl"] {
            rewritten.insert(key.into(), json!(""));
        }
    }
    if foreign_image_prefix(&homepage, row) {
        for key in ["homepage_image_url", "homepageImageUrl"] {
            rewritten.insert(key.into(), json!(""));
        }
    }
    Json::Object(rewritten)
}

/// `pickFullImage(row)` — a full raster, falling back to preview/homepage.
pub fn pick_full_image(row: &Json) -> String {
    let candidates = ["image_url", "cdn_image_url", "imageUrl", "cdnImageUrl"];
    for key in candidates {
        let url = normalize_image_url(row.get(key));
        if !url.is_empty() && !is_preview_path(&url) {
            return url;
        }
    }
    for key in [
        "image_url",
        "cdn_image_url",
        "imageUrl",
        "cdnImageUrl",
        "preview_image_url",
        "previewImageUrl",
        "homepage_image_url",
        "homepageImageUrl",
    ] {
        let url = normalize_image_url(row.get(key));
        if !url.is_empty() {
            return url;
        }
    }
    String::new()
}

/// `catalogImageSlug(value)`.
pub fn catalog_image_slug(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    let name = lower
        .split(['/', '?', '#'])
        .filter(|part| !part.is_empty())
        .next_back()
        .unwrap_or("");
    let name = name.replace("_homepage.webp", "");
    let name = name.replace("_homepage.jpg", "");
    let name = name.replace("_homepage.jpeg", "");
    let name = name.replace("_homepage.png", "");
    let mut name = name;
    for suffix in [".jpg", ".jpeg", ".png", ".webp"] {
        if name.ends_with(suffix) {
            name = name[..name.len() - suffix.len()].to_string();
        }
    }
    // `^\d+_`
    let digits: String = name.chars().take_while(char::is_ascii_digit).collect();
    if !digits.is_empty() && name[digits.len()..].starts_with('_') {
        name = name[digits.len() + 1..].to_string();
    }
    name
}

/// `homepageMatchesFullImage(homepageUrl, fullUrl)`.
pub fn homepage_matches_full_image(homepage_url: &str, full_url: &str) -> bool {
    let homepage = catalog_image_slug(homepage_url);
    let full = catalog_image_slug(full_url);
    !homepage.is_empty() && !full.is_empty() && homepage == full
}

/// `reactImageUrls(row)`.
pub fn react_image_urls(row: &Json) -> Json {
    let rewritten = rewrite_row_images(row);
    let image_url = pick_full_image(&rewritten);
    let preview = normalize_image_url(rewritten.get("preview_image_url"));
    let preview_url = if preview.is_empty() {
        image_url.clone()
    } else {
        preview
    };
    let homepage_url = normalize_image_url(rewritten.get("homepage_image_url"));
    let foreign = rewritten
        .get("_foreignFullImage")
        .and_then(Json::as_bool)
        .unwrap_or(false);
    let tile_from_homepage = is_homepage_webp(&homepage_url)
        && (foreign || homepage_matches_full_image(&homepage_url, &image_url));
    json!({
        "imageUrl": image_url,
        "previewImageUrl": preview_url,
        "homepageImageUrl": if tile_from_homepage { homepage_url.clone() } else { String::new() },
        "gridImageUrl": image_url,
        "heroImageUrl": image_url,
        "tileImageUrl": if tile_from_homepage { homepage_url } else { image_url },
    })
}

// ---------------------------------------------------------------------------
// Foreign hosts and holdings
// ---------------------------------------------------------------------------

/// `isCardtraderHost(value)`.
pub fn is_cardtrader_host(value: &str) -> bool {
    let text = value.trim();
    if text.is_empty() {
        return false;
    }
    // `new URL(text, 'https://pokoin.com')` then a hostname check.
    let host = match split_url(text) {
        Some((host, _)) if text.contains("://") => host,
        _ => text
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .rsplit('@')
            .next()
            .unwrap_or("")
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase(),
    };
    if host.is_empty() {
        return text.to_ascii_lowercase().contains("cardtrader.com");
    }
    host == "cardtrader.com" || host.ends_with(".cardtrader.com")
}

/// `dropForeignImages(row)`.
pub fn drop_foreign_images(row: &Json) -> Json {
    let mut next = row.as_object().cloned().unwrap_or_default();
    for key in [
        "cdn_image_url",
        "image_url",
        "preview_image_url",
        "homepage_image_url",
    ] {
        let value = field_str(row, &[key]);
        if is_cardtrader_host(&value) {
            next.insert(key.into(), json!(""));
        }
    }
    Json::Object(next)
}

/// `gameLabel(game)`.
pub fn game_label(game: &str) -> String {
    match game {
        "pokemon" => "Pokémon".to_string(),
        "one_piece" => "One Piece".to_string(),
        "riftbound" => "Riftbound".to_string(),
        other if other.is_empty() => "Pokoin".to_string(),
        other => other.to_string(),
    }
}

/// `holdingFromRow(row, game)`.
pub fn holding_from_row(row: &Json, game: &str) -> Json {
    let card_id = parse_public_card_id(row.get("card_id"));
    let images = react_image_urls(&drop_foreign_images(&json!({
        "card_id": card_id,
        "ct_id": row.get("ct_id").cloned().unwrap_or(Json::Null),
        "cdn_image_url": field_str(row, &["cdn_image_url"]),
        "image_url": field_str(row, &["image_url"]),
    })));
    let qty = {
        let raw = number_or_zero(row, "qty").max(0.0);
        if raw == 0.0 {
            1
        } else {
            raw as i64
        }
    };
    let price_pkn = number_or_zero(row, "floor_pkn");
    // `totalPkn` is the *whole active listing book* for this card: SQL
    // `sum(quantity_available * price_pkn)` over every non-CardTrader seller's live
    // listing, falling back to floor price × eligible quantity when there are none. The
    // Explore "Most valuable" rail sorts on it, so a cheap common listed in bulk, or one
    // absurd single ask, legitimately surfaces a large number — it is the aggregate of
    // real seller listings, not a corrupted column or a sentinel. The per-unit floor is
    // `pricePkn`. Do not "fix" this by shrinking it: it is the portfolio's value total.
    let total_pkn = {
        let raw = number_or_zero(row, "total_pkn");
        if raw != 0.0 {
            raw
        } else if price_pkn * qty as f64 != 0.0 {
            price_pkn * qty as f64
        } else {
            0.0
        }
    };
    let name = {
        let primary = clean_text(&field_str(row, &["catalog_name"]), 240);
        if primary.is_empty() {
            clean_text(&field_str(row, &["card_name"]), 240)
        } else {
            primary
        }
    };
    let expansion = {
        let primary = clean_text(&field_str(row, &["expansion_name"]), 240);
        if !primary.is_empty() {
            primary
        } else {
            let second = clean_text(&field_str(row, &["catalog_set"]), 240);
            if !second.is_empty() {
                second
            } else {
                clean_text(&field_str(row, &["set_name"]), 240)
            }
        }
    };
    let listing_count = number_or_zero(row, "listing_count").max(0.0) as i64;
    let canonical_path = {
        let raw = clean_text(&field_str(row, &["canonical_path"]), 800);
        if !raw.is_empty() || card_id.is_empty() {
            raw
        } else {
            format!("/marketplace/en/cards/{card_id}")
        }
    };
    let mut out = Map::new();
    out.insert("id".into(), json!(card_id));
    out.insert("cardId".into(), json!(card_id));
    out.insert("card_id".into(), json!(card_id));
    out.insert("name".into(), json!(name));
    out.insert("expansion".into(), json!(expansion));
    out.insert("set".into(), json!(expansion));
    out.insert("set_name".into(), json!(expansion));
    let number = {
        let primary = clean_text(&field_str(row, &["card_number"]), 80);
        if primary.is_empty() {
            clean_text(&field_str(row, &["collector_number"]), 80)
        } else {
            primary
        }
    };
    out.insert("number".into(), json!(number));
    out.insert("game".into(), json!(game_label(game)));
    out.insert("gameId".into(), json!(game));
    out.insert("qty".into(), json!(qty));
    out.insert("listingCount".into(), json!(listing_count));
    out.insert("pricePkn".into(), js_num(price_pkn));
    out.insert("totalPkn".into(), js_num(total_pkn));
    out.insert(
        "condition".into(),
        json!(clean_text(&field_str(row, &["condition"]), 80)),
    );
    out.insert(
        "language".into(),
        json!(clean_text(&field_str(row, &["language"]), 16).to_ascii_uppercase()),
    );
    out.insert(
        "sealed".into(),
        json!(row.get("sealed").and_then(Json::as_bool).unwrap_or(false)),
    );
    out.insert(
        "source".into(),
        json!(if listing_count > 0 {
            "native"
        } else {
            "catalog"
        }),
    );
    out.insert("canonicalPath".into(), json!(canonical_path));
    out.insert("canonical_path".into(), json!(canonical_path));
    if let Some(fields) = images.as_object() {
        for (key, value) in fields {
            out.insert(key.clone(), value.clone());
        }
    }
    Json::Object(out)
}

/// `rollupSets(items)` — per-expansion totals, biggest value first.
pub fn rollup_sets(items: &[Json]) -> Vec<Json> {
    let mut order: Vec<String> = Vec::new();
    let mut by_set: HashMap<String, (f64, f64, f64)> = HashMap::new();
    for item in items {
        let key = {
            let expansion = field_str(item, &["expansion"]);
            if expansion.is_empty() {
                "—".to_string()
            } else {
                expansion
            }
        };
        let entry = by_set.entry(key.clone()).or_insert((0.0, 0.0, 0.0));
        entry.0 += js_number(item.get("totalPkn")).unwrap_or(0.0);
        entry.1 += js_number(item.get("qty")).unwrap_or(0.0);
        entry.2 += js_number(item.get("listingCount")).unwrap_or(0.0);
        if !order.contains(&key) {
            order.push(key);
        }
    }
    let mut rows: Vec<Json> = order
        .iter()
        .map(|key| {
            let (pkn, qty, listings) = by_set[key];
            json!({ "name": key, "pkn": js_num(pkn), "qty": js_num(qty), "listings": js_num(listings) })
        })
        .collect();
    // A stable sort keeps first-seen order for equal values.
    rows.sort_by(|a, b| {
        let left = a.get("pkn").and_then(Json::as_f64).unwrap_or(0.0);
        let right = b.get("pkn").and_then(Json::as_f64).unwrap_or(0.0);
        pokoin_sort::cmp_f64_desc(left, right)
    });
    rows
}

/// `emptyPayload(game)`.
pub fn empty_payload(game: &str, generated: &str) -> Json {
    let label = game_label(game);
    json!({
        "game": game,
        "generated": generated,
        "totals": { "pkn": 0, "qty": 0, "listings": 0, "cards": 0 },
        "games": [{ "id": game, "name": label, "pkn": 0, "qty": 0 }],
        "sets": [],
        "items": [],
    })
}

/// `payloadFromRows(rows, game)`.
pub fn payload_from_rows(rows: &[Json], game: &str, generated: &str) -> Json {
    let items: Vec<Json> = rows
        .iter()
        .map(|row| holding_from_row(row, game))
        .filter(|row| {
            !row.get("id")
                .and_then(Json::as_str)
                .unwrap_or("")
                .is_empty()
        })
        .collect();
    let mut totals = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for item in &items {
        totals.0 += js_number(item.get("totalPkn")).unwrap_or(0.0);
        totals.1 += js_number(item.get("qty")).unwrap_or(0.0);
        totals.2 += js_number(item.get("listingCount")).unwrap_or(0.0);
        totals.3 += 1.0;
    }
    let label = game_label(game);
    json!({
        "game": game,
        "generated": generated,
        "totals": {
            "pkn": js_num(totals.0),
            "qty": js_num(totals.1),
            "listings": js_num(totals.2),
            "cards": js_num(totals.3),
        },
        "games": [{ "id": game, "name": label, "pkn": js_num(totals.0), "qty": js_num(totals.1) }],
        "sets": rollup_sets(&items),
        "items": items,
    })
}

/// `isUndefinedTable(error)` — a missing relation is an empty catalog, not a
/// 500. The SQLSTATE is not carried on the crate's `ApiError`, so the Postgres
/// wording is matched (which is what `42P01` always produces).
pub fn is_undefined_table(error: &ApiError) -> bool {
    let message = error.message().to_ascii_lowercase();
    message.contains("does not exist") || message.contains("42p01")
}

// ---------------------------------------------------------------------------
// SQL
// ---------------------------------------------------------------------------

pub struct CatalogSelect {
    pub listing_join: String,
    pub cheap_join: String,
    pub select: String,
}

/// `listingJoinSql()`.
///
/// A correlated `left join lateral` that aggregates one seller's book per candidate
/// row. Correct for a single-card lookup (`query_by_id`), where the outer scan is
/// already one row; on a full catalog scan it re-runs the aggregate for every
/// candidate, which is what made the public Explore list cold at seconds. The list
/// queries use [`listing_grouped_join_sql`] instead — same columns, same aliases, one
/// aggregation of the (small) listings table joined back by `card_id`.
pub const fn listing_join_sql() -> &'static str {
    "left join lateral ( \
       select min(listings.price_pkn)::float8 as floor_pkn, \
              sum(listings.quantity_available * listings.price_pkn)::float8 as total_pkn, \
              sum(listings.quantity_available)::int as qty, \
              count(*)::int as listing_count, \
              bool_or(listings.sealed) as sealed, \
              max(listings.card_name) as card_name, \
              max(listings.collector_number) as collector_number, \
              max(listings.condition) as condition, \
              max(listings.language) as language \
         from public.marketplace_user_listings listings \
        where listings.card_id = c.card_id::text \
          and listings.status = 'active' \
          and listings.quantity_available > 0 \
          and coalesce(listings.source, '') not ilike '%cardtrader%' \
     ) listings on true"
}

/// `cheapLookupSql()`.
pub const fn cheap_lookup_sql() -> &'static str {
    "left join lateral ( \
       select cheapest_price_pkn::float8 as floor_pkn, eligible_quantity::int as qty \
         from public.cheapest_homepage_cache_blueprint cheap \
        where cheap.cheapest_price_pkn is not null \
          and cheap.cheapest_price_pkn > 0 \
          and coalesce(cheap.eligible_listing_count, 0) > 0 \
          and cheap.provider in ('pokoin_native', 'cardtrader') \
          and cheap.pokoin_card_id = c.card_id::text \
        order by case when cheap.provider = 'pokoin_native' then 0 else 1 end, \
                 cheap.cheapest_price_pkn asc \
        limit 1 \
     ) cheap on true"
}

/// `urlsJoinSql()`.
pub const fn urls_join_sql() -> &'static str {
    "left join lateral ( \
       select canonical_path from public.marketplace_card_urls u \
        where u.card_id = c.card_id and u.language = 'en' \
        order by u.canonical_path limit 1 \
     ) urls on true"
}

/// The whole-book aggregate, done once and joined by `card_id`, for the catalog *list*
/// queries. Column-for-column identical to [`listing_join_sql`] — every consumer reads
/// these through `coalesce(..)`, so a `left join` that misses (a card with no native
/// listings) yields the same NULLs the always-present lateral row yielded. This turns a
/// per-candidate correlated aggregate (one pass over `marketplace_user_listings` per row,
/// which is what a full catalog scan pays) into a single grouped scan.
pub const fn listing_grouped_join_sql() -> &'static str {
    "left join ( \
       select card_id, \
              min(price_pkn)::float8 as floor_pkn, \
              sum(quantity_available * price_pkn)::float8 as total_pkn, \
              sum(quantity_available)::int as qty, \
              count(*)::int as listing_count, \
              bool_or(sealed) as sealed, \
              max(card_name) as card_name, \
              max(collector_number) as collector_number, \
              max(condition) as condition, \
              max(language) as language \
         from public.marketplace_user_listings \
        where status = 'active' \
          and quantity_available > 0 \
          and coalesce(source, '') not ilike '%cardtrader%' \
        group by card_id \
     ) listings on listings.card_id = c.card_id::text"
}

/// The `en` canonical path per card, taken once (`min(canonical_path)` is exactly the
/// lateral's `order by canonical_path limit 1`) and joined by `card_id`, for the catalog
/// list queries. Equivalent to [`urls_join_sql`] — see its note.
pub const fn urls_grouped_join_sql() -> &'static str {
    "left join ( \
       select card_id, min(canonical_path) as canonical_path \
         from public.marketplace_card_urls \
        where language = 'en' \
        group by card_id \
     ) urls on urls.card_id = c.card_id"
}

/// `catalogSelectSql({hasListings, hasCheap})`. `grouped` picks the one-pass grouped
/// joins ([`listing_grouped_join_sql`] / [`urls_grouped_join_sql`]) over the per-row
/// laterals — the list scans ask for it, the single-card lookup does not. The emitted
/// `select` list is unchanged either way; only the `listing_join` / `cheap_join` differ.
pub fn catalog_select_sql(has_listings: bool, has_cheap: bool, grouped: bool) -> CatalogSelect {
    let floor = match (has_listings, has_cheap) {
        (true, true) => "coalesce(listings.floor_pkn, cheap.floor_pkn, 0)".to_string(),
        (true, false) => "coalesce(listings.floor_pkn, 0)".to_string(),
        (false, true) => "coalesce(cheap.floor_pkn, 0)".to_string(),
        (false, false) => "0".to_string(),
    };
    let qty = match (has_listings, has_cheap) {
        (true, true) => "coalesce(listings.qty, cheap.qty, 1)".to_string(),
        (true, false) => "coalesce(listings.qty, 1)".to_string(),
        (false, true) => "coalesce(cheap.qty, 1)".to_string(),
        (false, false) => "1".to_string(),
    };
    let total = if has_listings {
        format!("coalesce(listings.total_pkn, ({floor}) * ({qty}), 0)")
    } else {
        format!("({floor}) * ({qty})")
    };
    let listing_count = if has_listings {
        "coalesce(listings.listing_count, 0)"
    } else {
        "0"
    };
    let sealed = if has_listings {
        "coalesce(listings.sealed, c.item_kind = 'product')"
    } else {
        "c.item_kind = 'product'"
    };
    let card_name = if has_listings {
        "listings.card_name"
    } else {
        "null::text"
    };
    let collector = if has_listings {
        "listings.collector_number"
    } else {
        "null::text"
    };
    let condition = if has_listings {
        "listings.condition"
    } else {
        "null"
    };
    let language = if has_listings {
        "listings.language"
    } else {
        "null"
    };
    CatalogSelect {
        listing_join: if has_listings {
            if grouped {
                listing_grouped_join_sql().to_string()
            } else {
                listing_join_sql().to_string()
            }
        } else {
            String::new()
        },
        cheap_join: if has_cheap {
            cheap_lookup_sql().to_string()
        } else {
            String::new()
        },
        select: format!(
            "c.card_id::text as card_id, c.ct_id, \
             ({floor})::float8 as floor_pkn, \
             ({total})::float8 as total_pkn, \
             ({qty})::int as qty, \
             ({listing_count})::int as listing_count, \
             ({sealed}) as sealed, \
             {card_name} as card_name, \
             c.name as catalog_name, c.set_name, c.expansion_name, c.card_number, \
             {collector} as collector_number, {condition} as condition, {language} as language, \
             c.cdn_image_url, c.image_url, urls.canonical_path"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The grouped join is a drop-in for the per-row lateral: same aggregate columns, and
    /// every one is read through `coalesce` by the caller, so a card with no listings (a
    /// `left join` miss) yields the same defaults the always-present lateral row produced.
    #[test]
    fn grouped_listing_join_carries_every_lateral_column() {
        let grouped = listing_grouped_join_sql();
        let lateral = listing_join_sql();
        for column in [
            "floor_pkn",
            "total_pkn",
            "qty",
            "listing_count",
            "sealed",
            "card_name",
            "collector_number",
            "condition",
            "language",
        ] {
            assert!(
                grouped.contains(&format!("as {column}")),
                "grouped listing join lost {column}"
            );
            assert!(
                lateral.contains(&format!("as {column}")),
                "lateral lost {column}"
            );
        }
        // Same source table and the same exclusion of CardTrader-sourced listings.
        assert!(grouped.contains("public.marketplace_user_listings"));
        assert!(grouped.contains("not ilike '%cardtrader%'"));
        assert!(grouped.contains("listings.card_id = c.card_id::text"));
    }

    #[test]
    fn grouped_urls_join_matches_the_lateral_min_path() {
        let grouped = urls_grouped_join_sql();
        // `order by canonical_path limit 1` == `min(canonical_path)`; en-only; joined by
        // the bigint card id, exactly like the lateral.
        assert!(grouped.contains("min(canonical_path) as canonical_path"));
        assert!(grouped.contains("language = 'en'"));
        assert!(grouped.contains("urls.card_id = c.card_id"));
    }

    /// The two join shapes are selected by the `grouped` flag, but they must emit the
    /// *identical* projection, or the list and the single-card read would drift apart.
    #[test]
    fn grouped_and_lateral_select_are_identical() {
        for (listings, cheap) in [(true, false), (true, true), (false, true), (false, false)] {
            let lateral = catalog_select_sql(listings, cheap, false);
            let grouped = catalog_select_sql(listings, cheap, true);
            assert_eq!(
                lateral.select, grouped.select,
                "select drifted for {listings}/{cheap}"
            );
            if listings {
                assert!(lateral.listing_join.contains("left join lateral"));
                assert!(grouped.listing_join.contains("group by card_id"));
                assert!(!grouped.listing_join.contains("left join lateral"));
            }
        }
    }

    /// `totalPkn` is the whole active listing book — a real seller aggregate — not a
    /// per-unit price. The Explore "Most valuable" rail sorts on it, so a cheap common
    /// listed in bulk, or a single huge ask, shows a large number truthfully.
    #[test]
    fn holding_total_is_the_listing_book_not_a_misread_unit_price() {
        // A basic-Energy-like row: floor 5 PKN, book total 1_467_790 across many listings.
        let book = json!({
            "card_id": "1234",
            "floor_pkn": 5.0,
            "total_pkn": 1_467_790.0,
            "qty": 293558,
        });
        let row = holding_from_row(&book, "pokemon");
        assert_eq!(row["pricePkn"], json!(5)); // unit floor stays the real cheapest ask.
        assert_eq!(row["totalPkn"], json!(1_467_790)); // value is the book, verbatim.

        // No native listings: `totalPkn` falls back to floor × eligible quantity (the cheap
        // cache), never a sentinel like the leftover `ct_id` or a bogus column.
        let catalog = json!({
            "card_id": "1234",
            "ct_id": 617,
            "floor_pkn": 30.0,
            "total_pkn": 0.0,
            "qty": 1,
        });
        let row = holding_from_row(&catalog, "pokemon");
        assert_eq!(row["totalPkn"], json!(30));
    }
}
