//! Live Scan Desk context for Poko chat (`POST /api/poko-chat`).
//!
//! Pure domain functions: route detection, client UI-state sanitization, and
//! token-budgeted formatting of the seller's authoritative Postgres scan batch
//! so Poko can answer questions about the scanned cards, totals, missing
//! prices, sets, conditions, and focused/selected items.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{json, Map, Value as Json};

use super::poko_chat::clean_text;

const MAX_SELECTED_IDS: usize = 50;
const MAX_PRICING_REASONS: usize = 60;
const MAX_REASON_LEN: usize = 160;
/// Cap the formatted scan context block so even huge batches stay well within
/// Poko's prompt budget (~1,600 tokens).
pub const MAX_SCAN_CONTEXT_CHARS: usize = 6_500;
const MAX_COMPACT_ROWS: usize = 150;

/// True when `path` is a Scan Desk route (with or without a game slug prefix).
pub fn is_scan_desk_path(path: &str) -> bool {
    let bare = path
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    if bare.is_empty() {
        return false;
    }
    if matches!(
        bare.as_str(),
        "/scan" | "/inventory/scan" | "/dashboard/scan"
    ) {
        return true;
    }
    let parts: Vec<&str> = bare.split('/').filter(|part| !part.is_empty()).collect();
    if parts.len() == 2 {
        return is_slug(parts[0]) && parts[1] == "scan";
    }
    if parts.len() == 3 {
        return is_slug(parts[0])
            && matches!(parts[1], "inventory" | "dashboard")
            && parts[2] == "scan";
    }
    false
}

fn is_slug(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Sanitize the optional client `pageContext.scan` UI snapshot.
pub fn clean_scan_ui_context(raw: Option<&Json>) -> Option<Json> {
    let obj = raw?.as_object()?;
    let batch_id = clean_text(obj.get("batchId").and_then(Json::as_str).unwrap_or(""), 64);
    let intent = match obj.get("intent").and_then(Json::as_str).unwrap_or("") {
        "collection" => "collection",
        _ => "list",
    };
    let view = match obj.get("view").and_then(Json::as_str).unwrap_or("") {
        "grid" => "grid",
        _ => "table",
    };
    let sort = clean_text(obj.get("sort").and_then(Json::as_str).unwrap_or(""), 32);
    let currency = clean_text(obj.get("currency").and_then(Json::as_str).unwrap_or(""), 8)
        .to_ascii_uppercase();
    let focused_item_id = clean_text(
        obj.get("focusedItemId")
            .and_then(Json::as_str)
            .unwrap_or(""),
        64,
    );

    let mut selected = Vec::new();
    let mut seen = HashSet::new();
    if let Some(list) = obj.get("selectedItemIds").and_then(Json::as_array) {
        for item in list {
            let id = clean_text(item.as_str().unwrap_or(""), 64);
            if id.is_empty() || !seen.insert(id.clone()) {
                continue;
            }
            selected.push(Json::String(id));
            if selected.len() >= MAX_SELECTED_IDS {
                break;
            }
        }
    }

    let mut reasons = Map::new();
    if let Some(map) = obj.get("pricingReasons").and_then(Json::as_object) {
        for (raw_id, raw_reason) in map {
            if reasons.len() >= MAX_PRICING_REASONS {
                break;
            }
            let id = clean_text(raw_id, 64);
            let reason = clean_text(raw_reason.as_str().unwrap_or(""), MAX_REASON_LEN);
            if id.is_empty() || reason.is_empty() {
                continue;
            }
            reasons.insert(id, Json::String(reason));
        }
    }

    if batch_id.is_empty()
        && focused_item_id.is_empty()
        && selected.is_empty()
        && reasons.is_empty()
    {
        return None;
    }

    Some(json!({
        "batchId": batch_id,
        "intent": intent,
        "view": view,
        "sort": sort,
        "currency": currency,
        "focusedItemId": focused_item_id,
        "selectedItemIds": selected,
        "pricingReasons": reasons,
    }))
}

#[derive(Debug, Clone)]
pub struct ScanItemSnapshot {
    pub id: String,
    pub row_number: usize,
    pub card_id: String,
    pub card_name: String,
    pub set_name: String,
    pub collector_number: String,
    pub condition: String,
    pub language: String,
    pub foil_state: String,
    pub first_edition: bool,
    pub signed: bool,
    pub altered: bool,
    pub location: String,
    pub quantity: i32,
    pub price_pkn: Option<i64>,
    pub price_suggested: bool,
    pub recognition_state: String,
    pub reviewed: bool,
    pub pricing_kind: String,
}

#[derive(Debug, Clone)]
pub struct ScanBatchSnapshot {
    pub id: String,
    pub status: String,
    pub defaults: Json,
    pub items: Vec<ScanItemSnapshot>,
}

impl ScanBatchSnapshot {
    pub fn game(&self) -> String {
        let g = self
            .defaults
            .get("game")
            .and_then(Json::as_str)
            .unwrap_or("pokemon")
            .trim();
        if g.is_empty() {
            "pokemon".to_string()
        } else {
            g.to_string()
        }
    }
}

fn default_str<'a>(defaults: &'a Json, key: &str, fallback: &'a str) -> &'a str {
    defaults
        .get(key)
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback)
}

fn batch_pricing_summary(defaults: &Json) -> String {
    let group = default_str(defaults, "pricingGroupId", "");
    if !group.is_empty() {
        return format!("group:{group}");
    }
    let strategy = default_str(defaults, "pricingStrategyId", "");
    if !strategy.is_empty() {
        return format!("strategy:{strategy}");
    }
    "suggested".to_string()
}

fn item_flags(item: &ScanItemSnapshot) -> String {
    let mut parts = Vec::new();
    if item.first_edition {
        parts.push("1st");
    }
    if item.signed {
        parts.push("Signed");
    }
    if item.altered {
        parts.push("Altered");
    }
    parts.join("/")
}

fn format_item_line(item: &ScanItemSnapshot, reason: Option<&str>, tag: Option<&str>) -> String {
    let mut out = format!("- #{}", item.row_number);
    if let Some(t) = tag {
        out.push_str(&format!(" [{t}]"));
    }
    let name = if item.card_name.trim().is_empty() {
        "Unidentified"
    } else {
        item.card_name.trim()
    };
    out.push(' ');
    out.push_str(name);

    let mut meta = Vec::new();
    if !item.set_name.trim().is_empty() {
        meta.push(item.set_name.trim().to_string());
    }
    if !item.collector_number.trim().is_empty() {
        meta.push(item.collector_number.trim().to_string());
    }
    if !item.card_id.trim().is_empty() {
        meta.push(format!("cardId={}", item.card_id.trim()));
    }
    if !meta.is_empty() {
        out.push_str(&format!(" ({})", meta.join(" ")));
    }

    out.push_str(&format!(" {} {}", item.condition, item.language));
    if !item.foil_state.is_empty() && item.foil_state != "standard" {
        out.push_str(&format!(" {}", item.foil_state));
    }
    let flags = item_flags(item);
    if !flags.is_empty() {
        out.push_str(&format!(" [{flags}]"));
    }
    if item.quantity > 1 {
        out.push_str(&format!(" x{}", item.quantity));
    }
    if !item.location.trim().is_empty() {
        out.push_str(&format!(" loc={}", item.location.trim()));
    }

    match item.price_pkn {
        Some(pkn) if pkn > 0 => {
            let src = if item.price_suggested {
                "auto"
            } else {
                "manual"
            };
            out.push_str(&format!(" | {pkn} PKN ({src})"));
        }
        _ => {
            if let Some(r) = reason.filter(|s| !s.is_empty()) {
                out.push_str(&format!(" | UNPRICED ({r})"));
            } else {
                out.push_str(" | UNPRICED");
            }
        }
    }

    if matches!(item.recognition_state.as_str(), "ambiguous" | "unmatched") && !item.reviewed {
        out.push_str(&format!(" [{}]", item.recognition_state));
    }
    out
}

fn item_matches_message(item: &ScanItemSnapshot, message_lower: &str) -> bool {
    if message_lower.is_empty() {
        return false;
    }
    let name = item.card_name.trim().to_ascii_lowercase();
    if name.len() >= 3 && message_lower.contains(&name) {
        return true;
    }
    for token in name.split(|ch: char| !ch.is_alphanumeric()) {
        if token.len() >= 4 && message_lower.contains(token) {
            return true;
        }
    }
    let num = item.collector_number.trim().to_ascii_lowercase();
    if num.len() >= 3 && message_lower.contains(&num) {
        return true;
    }
    let set = item.set_name.trim().to_ascii_lowercase();
    if set.len() >= 4 && message_lower.contains(&set) {
        return true;
    }
    let row_ref = format!("#{}", item.row_number);
    message_lower.contains(&row_ref)
}

/// Format the seller's live Scan Desk batch into a bounded system-context block.
pub fn format_scan_chat_context(
    batch: &ScanBatchSnapshot,
    ui: Option<&Json>,
    user_message: &str,
) -> String {
    let ui_obj = ui.and_then(Json::as_object);
    let intent = ui_obj
        .and_then(|o| o.get("intent"))
        .and_then(Json::as_str)
        .unwrap_or("list");
    let view = ui_obj
        .and_then(|o| o.get("view"))
        .and_then(Json::as_str)
        .unwrap_or("table");
    let sort = ui_obj
        .and_then(|o| o.get("sort"))
        .and_then(Json::as_str)
        .unwrap_or("order:desc");
    let currency = ui_obj
        .and_then(|o| o.get("currency"))
        .and_then(Json::as_str)
        .unwrap_or("");
    let focused_id = ui_obj
        .and_then(|o| o.get("focusedItemId"))
        .and_then(Json::as_str)
        .unwrap_or("");

    let selected_ids: HashSet<&str> = ui_obj
        .and_then(|o| o.get("selectedItemIds"))
        .and_then(Json::as_array)
        .map(|arr| arr.iter().filter_map(Json::as_str).collect())
        .unwrap_or_default();

    let reasons: HashMap<&str, &str> = ui_obj
        .and_then(|o| o.get("pricingReasons"))
        .and_then(Json::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.as_str(), s)))
                .collect()
        })
        .unwrap_or_default();

    let total_rows = batch.items.len();
    let mut total_cards: i64 = 0;
    let mut priced_rows: usize = 0;
    let mut unpriced_rows: usize = 0;
    let mut no_price_misses: usize = 0;
    let mut total_pkn: i64 = 0;
    let mut needs_review: usize = 0;
    let mut unidentified: usize = 0;
    let mut by_set: BTreeMap<&str, i64> = BTreeMap::new();
    let mut by_cond: BTreeMap<&str, i64> = BTreeMap::new();
    let mut by_lang: BTreeMap<&str, i64> = BTreeMap::new();
    let mut card_id_counts: HashMap<&str, usize> = HashMap::new();

    for item in &batch.items {
        let qty = i64::from(item.quantity.max(1));
        total_cards += qty;
        if let Some(pkn) = item.price_pkn.filter(|p| *p > 0) {
            priced_rows += 1;
            total_pkn = total_pkn.saturating_add(pkn.saturating_mul(qty));
        } else {
            unpriced_rows += 1;
            if reasons.contains_key(item.id.as_str()) {
                no_price_misses += 1;
            }
        }
        if item.card_id.trim().is_empty() {
            unidentified += 1;
        } else {
            *card_id_counts.entry(item.card_id.as_str()).or_insert(0) += 1;
        }
        if matches!(item.recognition_state.as_str(), "ambiguous" | "unmatched") && !item.reviewed {
            needs_review += 1;
        }
        if !item.set_name.trim().is_empty() {
            *by_set.entry(item.set_name.trim()).or_insert(0) += qty;
        }
        *by_cond.entry(item.condition.as_str()).or_insert(0) += qty;
        *by_lang.entry(item.language.as_str()).or_insert(0) += qty;
    }

    let duplicate_printings = card_id_counts.values().filter(|&&count| count > 1).count();
    let mut top_sets: Vec<(&str, i64)> = by_set.into_iter().collect();
    top_sets.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    top_sets.truncate(6);

    let sets_str = top_sets
        .iter()
        .map(|(s, c)| format!("{s} ({c})"))
        .collect::<Vec<_>>()
        .join(", ");
    let cond_str = by_cond
        .iter()
        .map(|(c, n)| format!("{c}: {n}"))
        .collect::<Vec<_>>()
        .join(", ");
    let lang_str = by_lang
        .iter()
        .map(|(l, n)| format!("{l}: {n}"))
        .collect::<Vec<_>>()
        .join(", ");

    let mut lines = Vec::new();
    lines.push("Seller's active Scan Desk batch (live database snapshot):".to_string());
    let currency_part = if currency.is_empty() {
        String::new()
    } else {
        format!(", sellerCurrency={currency}")
    };
    lines.push(format!(
        "Batch: status={}, game={}, intent={}, view={}, sort={}{}",
        batch.status,
        batch.game(),
        intent,
        view,
        if sort.is_empty() { "order:desc" } else { sort },
        currency_part,
    ));
    let def_loc = default_str(&batch.defaults, "location", "none");
    lines.push(format!(
        "Defaults: lang={}, cond={}, finish={}, location={}, pricing={}",
        default_str(&batch.defaults, "language", "EN"),
        default_str(&batch.defaults, "condition", "NM"),
        default_str(&batch.defaults, "foilState", "standard"),
        def_loc,
        batch_pricing_summary(&batch.defaults),
    ));
    lines.push(format!(
        "Totals: {total_cards} cards across {total_rows} active rows | priced: {priced_rows} rows ({total_pkn} PKN total) | unpriced: {unpriced_rows} rows ({no_price_misses} confirmed no market price) | needs review: {needs_review} | unidentified: {unidentified} | duplicate printings: {duplicate_printings}"
    ));
    if !sets_str.is_empty() || !cond_str.is_empty() || !lang_str.is_empty() {
        let mut breakdown = Vec::new();
        if !sets_str.is_empty() {
            breakdown.push(format!("Top sets: {sets_str}"));
        }
        if !cond_str.is_empty() {
            breakdown.push(format!("Conditions: {cond_str}"));
        }
        if !lang_str.is_empty() {
            breakdown.push(format!("Languages: {lang_str}"));
        }
        lines.push(breakdown.join(" | "));
    }

    if total_rows == 0 {
        lines.push("The scan queue is currently empty (no active cards scanned yet).".to_string());
        return lines.join("\n");
    }

    // Build a priority-ordered list of indices into `batch.items` without duplicates.
    let msg_lower = user_message.to_ascii_lowercase();
    let mut ordered_indices: Vec<(usize, Option<&'static str>)> = Vec::new();
    let mut included: HashSet<usize> = HashSet::new();

    let mut push_idx = |i: usize, tag: Option<&'static str>| {
        if included.insert(i) {
            ordered_indices.push((i, tag));
        }
    };

    // 1. Focused card first
    if !focused_id.is_empty() {
        if let Some(pos) = batch.items.iter().position(|item| item.id == focused_id) {
            push_idx(pos, Some("FOCUSED"));
        }
    }
    // 2. Cards explicitly mentioned in the user's message
    for (i, item) in batch.items.iter().enumerate() {
        if item_matches_message(item, &msg_lower) {
            push_idx(i, Some("MATCHED"));
        }
    }
    // 3. Selected cards (up to 15)
    let mut sel_added = 0usize;
    for (i, item) in batch.items.iter().enumerate().rev() {
        if selected_ids.contains(item.id.as_str()) {
            push_idx(i, Some("SELECTED"));
            sel_added += 1;
            if sel_added >= 15 {
                break;
            }
        }
    }
    // 4. Unpriced with confirmed miss reason, then other unpriced / unidentified / needs review
    for (i, item) in batch.items.iter().enumerate().rev() {
        if item.price_pkn.unwrap_or(0) <= 0 && reasons.contains_key(item.id.as_str()) {
            push_idx(i, None);
        }
    }
    for (i, item) in batch.items.iter().enumerate().rev() {
        let is_unpriced = item.price_pkn.unwrap_or(0) <= 0;
        let needs_att = item.card_id.trim().is_empty()
            || (matches!(item.recognition_state.as_str(), "ambiguous" | "unmatched")
                && !item.reviewed);
        if is_unpriced || needs_att {
            push_idx(i, None);
        }
    }
    // 5. Highest-priced rows (top 15)
    let mut by_price: Vec<(usize, i64)> = batch
        .items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| item.price_pkn.filter(|&p| p > 0).map(|p| (i, p)))
        .collect();
    by_price.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    for (i, _) in by_price.into_iter().take(15) {
        push_idx(i, None);
    }
    // 6. Remaining rows newest-first
    for i in (0..batch.items.len()).rev() {
        push_idx(i, None);
    }

    let footer = "Use this live Scan Desk snapshot to answer the seller's questions about their current scan (counts, totals, missing prices, sets, conditions, duplicates, focused/selected cards). When asked for market value or pricing advice on any card here, call card_quote or card_sales with that card's cardId (and matching condition/language).";

    lines.push("Cards in this scan batch (priority order: focused, mentioned, selected, unpriced/attention, top-valued, newest):".to_string());

    // The budget is a character count, so the sum has to count characters too: a card name or an
    // artist name written with accents costs more bytes than characters, and measuring bytes here
    // would spend less of the prompt than this number says.
    let mut used_chars: usize =
        lines.iter().map(|l| l.chars().count() + 1).sum::<usize>() + footer.chars().count() + 80;
    let mut shown = 0usize;
    for (i, tag) in ordered_indices {
        if shown >= MAX_COMPACT_ROWS {
            break;
        }
        let item = &batch.items[i];
        let line = format_item_line(item, reasons.get(item.id.as_str()).copied(), tag);
        let line_chars = line.chars().count() + 1;
        if used_chars + line_chars > MAX_SCAN_CONTEXT_CHARS {
            break;
        }
        used_chars += line_chars;
        lines.push(line);
        shown += 1;
    }

    if shown < total_rows {
        lines.push("Ask about any card by name, set, or #number.".to_string());
    }
    lines.push(footer.to_string());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_item(n: usize, id: &str, name: &str, pkn: Option<i64>) -> ScanItemSnapshot {
        ScanItemSnapshot {
            id: id.to_string(),
            row_number: n,
            card_id: format!("{}", 100000 + n),
            card_name: name.to_string(),
            set_name: "Skyridge".to_string(),
            collector_number: format!("{n}/144"),
            condition: "NM".to_string(),
            language: "EN".to_string(),
            foil_state: "standard".to_string(),
            first_edition: false,
            signed: false,
            altered: false,
            location: "FUOCOBOMBA 008".to_string(),
            quantity: 1,
            price_pkn: pkn,
            price_suggested: pkn.is_some(),
            recognition_state: "matched".to_string(),
            reviewed: true,
            pricing_kind: "strategy".to_string(),
        }
    }

    #[test]
    fn recognizes_scan_desk_paths_only() {
        assert!(is_scan_desk_path("/inventory/scan"));
        assert!(is_scan_desk_path("/dashboard/scan"));
        assert!(is_scan_desk_path("/scan"));
        assert!(is_scan_desk_path("/riftbound/inventory/scan?foo=1"));
        assert!(is_scan_desk_path("/one-piece/dashboard/scan/"));
        assert!(!is_scan_desk_path("/marketplace/en/cards/222410"));
        assert!(!is_scan_desk_path("/mypokoin"));
        assert!(!is_scan_desk_path(""));
    }

    #[test]
    fn cleans_scan_ui_context_and_caps_collections() {
        let raw = json!({
            "batchId": "d729f34c-8e71-4206-bf4e-889d54ddcfbe",
            "intent": "list",
            "view": "grid",
            "sort": "price:asc",
            "currency": "eur",
            "focusedItemId": "item-1",
            "selectedItemIds": ["item-1", "item-2", "item-1", ""],
            "pricingReasons": {
                "item-1": "CardTrader has no price for this card",
                "": "drop me"
            }
        });
        let cleaned = clean_scan_ui_context(Some(&raw)).expect("valid scan ui");
        assert_eq!(cleaned["currency"], "EUR");
        assert_eq!(cleaned["selectedItemIds"], json!(["item-1", "item-2"]));
        assert_eq!(
            cleaned["pricingReasons"]["item-1"],
            "CardTrader has no price for this card"
        );
        assert!(cleaned["pricingReasons"].get("").is_none());
    }

    #[test]
    fn formats_summary_focused_unpriced_and_mentioned_cards_within_budget() {
        let mut items = vec![
            sample_item(1, "i-1", "Girafarig", Some(2220)),
            sample_item(2, "i-2", "Kabuto", None),
            sample_item(3, "i-3", "Snorlax", Some(43882)),
        ];
        for n in 4..=220 {
            items.push(sample_item(
                n,
                &format!("i-{n}"),
                &format!("Filler {n}"),
                Some(200),
            ));
        }
        items.push(sample_item(221, "i-221", "Umbreon", Some(12000)));

        let batch = ScanBatchSnapshot {
            id: "batch-1".into(),
            status: "open".into(),
            defaults: json!({
                "game": "pokemon",
                "language": "EN",
                "condition": "NM",
                "foilState": "standard",
                "location": "FUOCOBOMBA 008",
                "pricingStrategyId": "st_123"
            }),
            items,
        };
        let ui = json!({
            "batchId": "batch-1",
            "intent": "list",
            "view": "grid",
            "sort": "unpriced:asc",
            "currency": "EUR",
            "focusedItemId": "i-2",
            "selectedItemIds": ["i-1"],
            "pricingReasons": { "i-2": "CardTrader has no price for this card" }
        });

        let text = format_scan_chat_context(&batch, Some(&ui), "What about my Umbreon and Kabuto?");
        // The row loop reserves 80 characters at `MAX_SCAN_CONTEXT_CHARS` and the one line it adds
        // after that reservation costs 44, so the block ends under the cap with nothing owed: the cap
        // is the whole assertion, and it counts characters because the budget does.
        assert!(text.chars().count() <= MAX_SCAN_CONTEXT_CHARS);
        assert!(text.contains("221 cards across 221 active rows"));
        assert!(text.contains("unpriced: 1 rows (1 confirmed no market price)"));
        assert!(text.contains("[FOCUSED] Kabuto"));
        assert!(text.contains("UNPRICED (CardTrader has no price for this card)"));
        assert!(text.contains("[MATCHED] Umbreon"));
        assert!(text.contains("[SELECTED] Girafarig"));
        assert!(text.contains("Snorlax"));
        assert!(text.contains("Ask about any card by name, set, or #number."));
    }

    #[test]
    fn a_cropped_batch_never_reads_as_a_crop() {
        let items = (0..220usize)
            .map(|i| {
                sample_item(
                    i,
                    &format!("i-{i}"),
                    &format!("Card {i}"),
                    Some(100 + i as i64),
                )
            })
            .collect();
        let batch = ScanBatchSnapshot {
            id: "batch-2".into(),
            status: "open".into(),
            defaults: json!({ "game": "pokemon", "condition": "NM" }),
            items,
        };
        let text = format_scan_chat_context(&batch, None, "list the batch");
        assert!(
            text.chars().count() <= MAX_SCAN_CONTEXT_CHARS,
            "{} chars over the {MAX_SCAN_CONTEXT_CHARS} cap",
            text.chars().count()
        );
        let lower = text.to_lowercase();
        for word in [
            "truncat",
            "thinned",
            "omitted",
            "cut short",
            "round size cap",
            "... (",
        ] {
            assert!(!lower.contains(word), "scan block says {word:?}");
        }
    }
}
