//! Packs one game's matched printings into the list `/api/deck-cards` serves.
//!
//! The document is `{game, version, count, images, cards, printings}`:
//!
//! - `cards`: one row per playable card, ordered by the id of its leading printing, so neighbours share a
//!   set and ids climb in small steps. `key`, `cost`, `colors` and `stats` are left out where they say
//!   nothing ([`name_key`] gives the key of most cards). `n` counts the card's printings.
//! - `printings`: columns `id`, `number`, `set`, `image`, for the printings of all cards in that order. A
//!   `null` number repeats the one before it on the same card.
//! - a picture is stored as what its card does not already say, see [`image_code`].
//!
//! It is coded as `c1v2` (`docs/rust-migration/COMPACT_ENCODING.md`) and compressed once with brotli 11.
//! `market/src/decks/deck-pack.js` is the reader.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use anyhow::{ensure, Context, Result};
use pokoin_api_common::compact::{decode, encode, template::slug};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use super::matching::{CatalogCard, MatchedFact};

/// A card shows at most this many printings.
const MAX_PRINTINGS: usize = 24;
const CDN_PREFIXES: [&str; 2] = ["https://cdn.pokoin.com/", "http://cdn.pokoin.com/"];
const IMAGE_END: &str = "_homepage.webp";

/// A finished list, ready to store.
pub struct CardList {
    pub version: String,
    /// Matched printings, before [`MAX_PRINTINGS`] cuts any.
    pub printings: usize,
    pub cards: usize,
    pub body: Vec<u8>,
}

/// Build, check and compress the list of one game.
pub fn pack(game: &str, matched: &[MatchedFact], catalog: &[CatalogCard]) -> Result<CardList> {
    let document = document(game, matched, catalog);
    let cards = document["count"].as_u64().unwrap_or(0) as usize;
    let coded = encode::encode_with(&document, encode::EncodeOptions { templates: true });
    let back = decode::decode(&coded).map_err(|error| anyhow::anyhow!(error.0))?;
    ensure!(
        back == document,
        "the packed {game} list does not read back as it was"
    );
    let plain = serde_json::to_vec(&coded)?;
    let body = crate::lists::brotli11(&plain);
    ensure!(!body.is_empty(), "compressing the {game} list failed");
    Ok(CardList {
        version: document["version"]
            .as_str()
            .context("list version")?
            .to_owned(),
        printings: matched.len(),
        cards,
        body,
    })
}

/// The list before coding.
pub fn document(game: &str, matched: &[MatchedFact], catalog: &[CatalogCard]) -> Value {
    let by_id: HashMap<i64, &CatalogCard> = catalog.iter().map(|c| (c.card_id, c)).collect();
    let mut grouped: BTreeMap<&str, Vec<(&MatchedFact, &CatalogCard)>> = BTreeMap::new();
    for row in matched {
        if let Some(card) = by_id.get(&row.card_id) {
            grouped
                .entry(&row.fact.rule_key)
                .or_default()
                .push((row, card));
        }
    }
    let mut groups: Vec<_> = grouped.into_values().collect();
    for group in &mut groups {
        group.sort_by_key(|(_, card)| lead_rank(card));
        group.truncate(MAX_PRINTINGS);
    }
    groups.sort_by_key(|group| group[0].1.card_id);

    let images = image_folder(groups.iter().flatten().map(|(_, card)| *card));
    let mut cards = Vec::with_capacity(groups.len());
    let (mut ids, mut numbers, mut sets, mut pictures) = (vec![], vec![], vec![], vec![]);
    for group in &groups {
        let fact = &group[0].0.fact;
        let mut card = Map::new();
        card.insert("name".into(), json!(fact.rule_name));
        if fact.rule_key != name_key(&fact.rule_name) {
            card.insert("key".into(), json!(fact.rule_key));
        }
        card.insert("kind".into(), json!(fact.kind));
        if let Some(cost) = parse_cost(fact.cost.as_deref()) {
            card.insert("cost".into(), cost);
        }
        if !fact.colors.is_empty() {
            card.insert("colors".into(), json!(fact.colors));
        }
        let stats = clean_stats(&fact.stats);
        if !stats.is_empty() {
            card.insert("stats".into(), Value::Object(stats));
        }
        card.insert("n".into(), json!(group.len()));
        cards.push(Value::Object(card));

        let mut last_number = None;
        for (_, printing) in group {
            let number = printing.card_number.as_str();
            ids.push(json!(printing.card_id));
            numbers.push(if last_number == Some(number) {
                Value::Null
            } else {
                json!(number)
            });
            last_number = Some(number);
            sets.push(json!(printing.set_name));
            pictures.push(json!(image_code(printing, &images, &fact.rule_name)));
        }
    }

    let count = cards.len();
    let mut document = json!({
        "game": game,
        "version": "",
        "count": count,
        "images": images,
        "cards": cards,
        "printings": { "id": ids, "number": numbers, "set": sets, "image": pictures },
    });
    let digest = Sha256::digest(document.to_string().as_bytes());
    document["version"] = json!(hex::encode(&digest[..8]));
    document
}

/// The rule key most cards have: the ASCII letters and digits of the name, lowercase. `nameKey` in the reader.
pub fn name_key(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Plain printings lead: no variant, no `|` in the number, has a picture; the newest card id breaks ties.
fn lead_rank(card: &CatalogCard) -> (bool, bool, bool, Reverse<i64>) {
    (
        !card.product_variant.trim().is_empty(),
        card.card_number.contains('|'),
        image_path(card).is_empty(),
        Reverse(card.card_id),
    )
}

fn image_path(card: &CatalogCard) -> &str {
    let url = card.image_url.trim();
    CDN_PREFIXES
        .iter()
        .find_map(|prefix| url.strip_prefix(prefix))
        .unwrap_or(url)
}

/// Pictures are filed under the catalog id, which is half the public card id.
fn image_stem(card: &CatalogCard) -> String {
    format!("{}_", card.card_id / 2)
}

/// The folder most pictures of the game are in (`one-piece/`; Pokémon has none).
fn image_folder<'a>(cards: impl Iterator<Item = &'a CatalogCard>) -> String {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for card in cards {
        let path = image_path(card);
        if let Some(at) = path.find(&image_stem(card)) {
            *seen.entry(&path[..at]).or_default() += 1;
        }
    }
    seen.into_iter()
        .max_by_key(|(folder, count)| (*count, Reverse(*folder)))
        .map(|(folder, _)| folder.to_owned())
        .unwrap_or_default()
}

/// What a picture's path adds to its card, by first character:
/// `""` no picture, `~` + what follows `<folder><id/2>_<slug of the name>`, `-` + what follows
/// `<folder><id/2>_`, `=` + the whole path. `~` and `-` leave [`IMAGE_END`] out.
fn image_code(card: &CatalogCard, folder: &str, name: &str) -> String {
    let path = image_path(card);
    if path.is_empty() {
        return String::new();
    }
    let rest = path
        .strip_prefix(folder)
        .and_then(|p| p.strip_prefix(image_stem(card).as_str()))
        .and_then(|p| p.strip_suffix(IMAGE_END));
    match rest {
        Some(rest) => match rest.strip_prefix(slug(name).as_str()) {
            Some(more) => format!("~{more}"),
            None => format!("-{rest}"),
        },
        None => format!("={path}"),
    }
}

/// `stats` without empty values (`null`, `""`, `[]`, `{}`).
fn clean_stats(stats: &Value) -> Map<String, Value> {
    let Some(stats) = stats.as_object() else {
        return Map::new();
    };
    stats
        .iter()
        .filter(|(_, value)| match value {
            Value::Null => false,
            Value::String(s) => !s.trim().is_empty(),
            Value::Array(a) => !a.is_empty(),
            Value::Object(m) => !m.is_empty(),
            _ => true,
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// A cost as the smallest JSON number that says it (`2.0` is `2`).
fn parse_cost(raw: Option<&str>) -> Option<Value> {
    let text = raw?.trim();
    if let Ok(whole) = text.parse::<i64>() {
        return Some(json!(whole));
    }
    let number = text.parse::<f64>().ok().filter(|n| n.is_finite())?;
    if number.fract() == 0.0 && number.abs() < 9_007_199_254_740_992.0 {
        return Some(json!(number as i64));
    }
    Some(json!(number))
}
