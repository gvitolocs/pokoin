//! Port of `_marketplace_home_recent.js` — apply recentCardIds onto a cached
//! home snapshot without busting the 30s cache.

use serde_json::{Map, Value};

use super::{js, react_card};

/// `mergeRecentIntoHome(snapshot, recentIds, extraCards)`.
pub fn merge_recent_into_home(
    snapshot: &Value,
    recent_ids: &[String],
    extra_cards: &[Value],
) -> Value {
    let mut cards: Vec<Value> = snapshot
        .get("cards")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut by_id: Map<String, Value> = Map::new();
    for card in &cards {
        by_id.insert(js::string_or_empty(js::get(card, "id")), card.clone());
    }
    for card in extra_cards {
        let id = js::string_or_empty(js::get(card, "id"));
        if !id.is_empty() && !by_id.contains_key(&id) {
            by_id.insert(id, card.clone());
            cards.push(card.clone());
        }
    }
    let known: std::collections::HashSet<String> = by_id.keys().cloned().collect();
    let recent: Vec<String> = recent_ids
        .iter()
        .filter(|id| known.contains(*id))
        .cloned()
        .collect();
    let previous: Vec<String> = snapshot
        .get("sections")
        .and_then(|sections| sections.get("recentlySeenIds"))
        .and_then(Value::as_array)
        .map(|ids| ids.iter().map(|v| js::string_or_empty(Some(v))).collect())
        .unwrap_or_default();
    let mut merged: Vec<String> = recent.clone();
    for id in &previous {
        if !recent.contains(id) {
            merged.push(id.clone());
        }
    }
    merged.truncate(12);

    let mut sections: Map<String, Value> = snapshot
        .get("sections")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    sections.insert(
        "recentlySeenIds".into(),
        Value::Array(merged.iter().cloned().map(Value::String).collect()),
    );
    sections.insert(
        "spotlightIds".into(),
        Value::Array(merged.iter().cloned().map(Value::String).collect()),
    );

    let mut out = snapshot.as_object().cloned().unwrap_or_default();
    out.insert("cards".into(), Value::Array(cards));
    out.insert("sections".into(), Value::Object(sections));
    Value::Object(out)
}

/// `recentIdsFromUrl(url)` — `parseIdList(recentCardIds || recent, 24)`.
pub fn recent_ids_from_url(query: &pokoin_api_common::http::Query) -> Vec<String> {
    let raw = query
        .search_param("recentCardIds")
        .filter(|v| !v.is_empty())
        .or_else(|| query.search_param("recent").filter(|v| !v.is_empty()));
    react_card::parse_id_list(raw.unwrap_or(""), 24)
}

/// `mergeHomeDisplayCards(newestCards, availableCards, limit = 140)`.
pub fn merge_home_display_cards(
    newest_cards: &[Value],
    available_cards: &[Value],
    limit: usize,
) -> Vec<Value> {
    let mut by_id: Map<String, Value> = Map::new();
    for card in newest_cards {
        let id = js::string_or_empty(js::get(card, "id"));
        if !id.is_empty() {
            by_id.insert(id, card.clone());
        }
    }
    for card in available_cards {
        let id = js::string_or_empty(js::get(card, "id"));
        if !id.is_empty() {
            by_id.insert(id, card.clone());
        }
    }
    by_id.values().cloned().take(limit).collect()
}
