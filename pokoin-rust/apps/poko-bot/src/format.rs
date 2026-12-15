use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

pub const TELEGRAM_TEXT_LIMIT: usize = 4096;
pub const DISCORD_CHUNK_LIMIT: usize = 1800;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    #[serde(default)]
    pub card_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub set_name: String,
    #[serde(default)]
    pub card_number: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub canonical_path: String,
    #[serde(default)]
    pub image_url: String,
    pub price_pkn: Option<f64>,
}

pub fn clean_telegram_text(value: &str, max_length: usize) -> String {
    value.trim().chars().take(max_length).collect()
}

pub fn telegram_html(value: &str) -> String {
    let text = clean_telegram_text(value, TELEGRAM_TEXT_LIMIT);
    let mut placeholders = Vec::new();
    let mut with_placeholders = text;
    for pattern in [bold_stars(), bold_underscores()] {
        with_placeholders = pattern
            .replace_all(&with_placeholders, |caps: &regex::Captures<'_>| {
                let inner = caps.get(1).map(|match_| match_.as_str()).unwrap_or("");
                let placeholder = format!("\u{0}{}\u{0}", placeholders.len());
                placeholders.push(format!("<b>{}</b>", escape_telegram_html(inner)));
                placeholder
            })
            .into_owned();
    }
    let mut escaped = escape_telegram_html(&with_placeholders);
    for (index, replacement) in placeholders.iter().enumerate() {
        escaped = escaped.replace(&format!("\u{0}{index}\u{0}"), replacement);
    }
    escaped
}

fn escape_telegram_html(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn bold_stars() -> &'static Regex {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\*\*([^\n*][\s\S]*?[^\n*])\*\*").expect("bold stars"));
    &RE
}

fn bold_underscores() -> &'static Regex {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"__([^\n_][\s\S]*?[^\n_])__").expect("bold underscores"));
    &RE
}

pub fn card_lines(cards: &[Card], discord: bool) -> Vec<String> {
    cards
        .iter()
        .filter_map(|card| card_line(card, discord))
        .take(3)
        .collect()
}

fn card_line(card: &Card, discord: bool) -> Option<String> {
    let path = if !card.canonical_path.is_empty() {
        card.canonical_path.as_str()
    } else {
        card.path.as_str()
    };
    if path.is_empty() {
        return None;
    }
    let mut line = String::from("🃏");
    if !card.name.is_empty() {
        line.push(' ');
        line.push_str(&card.name);
    }
    if !card.set_name.is_empty() {
        line.push_str(" · ");
        line.push_str(&card.set_name);
    }
    if !card.card_number.is_empty() {
        line.push_str(" #");
        line.push_str(&card.card_number);
    }
    line.push_str(" — ");
    if discord {
        line.push('<');
    }
    line.push_str("https://pokoin.com");
    line.push_str(path);
    if discord {
        line.push('>');
    }
    Some(line)
}

/// Drop Hermes `[[cards: …]]` marker lines, then trailing blank lines.
pub fn strip_card_markers(reply: &str) -> String {
    let mut kept: Vec<&str> = reply
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !(trimmed.starts_with("[[cards:") && trimmed.ends_with("]]"))
        })
        .collect();
    while kept.last().is_some_and(|line| line.trim().is_empty()) {
        kept.pop();
    }
    kept.join("\n")
}

pub fn append_cards(reply: &str, cards: &[Card], discord: bool) -> String {
    let lines = card_lines(cards, discord);
    if lines.is_empty() {
        return reply.to_string();
    }
    let body = reply.trim_end();
    if body.is_empty() {
        lines.join("\n")
    } else {
        format!("{body}\n\n{}", lines.join("\n"))
    }
}

pub fn discord_chunks(text: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if rest.chars().count() <= DISCORD_CHUNK_LIMIT {
            chunks.push(rest.to_string());
            break;
        }
        let split_at = split_point(rest, DISCORD_CHUNK_LIMIT);
        let (head, tail) = split_chars(rest, split_at);
        let head = head.trim_end_matches(['\n', '\r']);
        if head.is_empty() {
            let (hard, next) = split_chars(rest, DISCORD_CHUNK_LIMIT.min(rest.chars().count()));
            chunks.push(hard.to_string());
            rest = next;
            continue;
        }
        chunks.push(head.to_string());
        rest = tail.trim_start_matches(['\n', '\r']);
    }
    if chunks.is_empty() {
        chunks.push(String::new());
    }
    chunks
}

fn split_point(text: &str, limit: usize) -> usize {
    let window: String = text.chars().take(limit).collect();
    if let Some(index) = window.rfind("\n\n") {
        if index > 0 {
            return window[..index].chars().count();
        }
    }
    if let Some(index) = window.rfind('\n') {
        if index > 0 {
            return window[..index].chars().count();
        }
    }
    limit
}

fn split_chars(text: &str, chars: usize) -> (&str, &str) {
    let mut end = text.len();
    for (index, (byte, _)) in text.char_indices().enumerate() {
        if index == chars {
            end = byte;
            break;
        }
    }
    text.split_at(end)
}
