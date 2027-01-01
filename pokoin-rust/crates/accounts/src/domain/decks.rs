//! Saved decks — user-built deck lists stored one document per deck in
//! Firestore `user_decks`.
//!
//! Reads list by a `uid` equality query and sort newest change first in memory,
//! so no composite index is needed. Writes run inside one Firestore transaction
//! so `rev` conflicts, per-user deck caps, and idempotent creation keys are
//! serialized atomically. Nothing here checks game rules or speaks HTTP;
//! [`crate::handlers::decks`] does.

use std::collections::HashSet;

use rand::RngCore;
use serde_json::{json, Map, Value as Json};
use sha2::{Digest, Sha256};

use crate::error::ApiError;
use crate::firestore::{DocData, Document, FieldValue, Firestore, Query as FirestoreQuery, Value};

use super::collection::iso_timestamp;
use super::marketplace_game::{is_pokemon_ingest_game, normalize_ingest_game};
use super::portfolio_collections::clean_text;

type Result<T> = std::result::Result<T, Box<ApiError>>;

pub const COLLECTION: &str = "user_decks";

pub const MAX_DECKS: usize = 200;
pub const MAX_ITEMS: usize = 400;
pub const MAX_QTY: i64 = 99;
pub const MAX_NAME_LEN: usize = 60;
pub const MAX_NOTE_LEN: usize = 4000;
pub const MAX_FORMAT_LEN: usize = 40;
pub const MAX_KEY_LEN: usize = 80;
pub const MAX_ITEM_KEY_LEN: usize = 80;
pub const MAX_SECTION_LEN: usize = 32;
pub const MAX_DISPLAY_LEN: usize = 120;
pub const MAX_NUMBER_LEN: usize = 40;
pub const MAX_COVER_LEN: usize = 80;

const DEFAULT_SECTION: &str = "main";
const SHARE_TOKEN_BYTES: usize = 16;

/// Slight headroom over [`MAX_DECKS`] so older documents written under a looser
/// limit stay countable on writes and visible on reads.
const READ_LIMIT: i64 = MAX_DECKS as i64 + 16;

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

fn deck_body_invalid() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request("A deck save needs a deck object.").with_code("deck_body_invalid"),
    )
}

fn deck_id_invalid() -> Box<ApiError> {
    Box::new(ApiError::bad_request("A deck id must be a string.").with_code("deck_id_invalid"))
}

fn deck_key_required() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "A new deck needs a key of 1–{MAX_KEY_LEN} letters, digits, _ or -."
        ))
        .with_code("deck_key_required"),
    )
}

fn deck_key_invalid() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "A deck key must be 1–{MAX_KEY_LEN} letters, digits, _ or -."
        ))
        .with_code("deck_key_invalid"),
    )
}

fn deck_rev_required() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request("Updating a deck needs its current rev.")
            .with_code("deck_rev_required"),
    )
}

fn deck_rev_invalid() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request("A deck rev must be a non-negative integer.")
            .with_code("deck_rev_invalid"),
    )
}

fn deck_game_invalid() -> Box<ApiError> {
    Box::new(ApiError::bad_request("A deck needs a valid game id.").with_code("deck_game_invalid"))
}

fn deck_name_required() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "A deck needs a name of 1–{MAX_NAME_LEN} characters."
        ))
        .with_code("deck_name_required"),
    )
}

fn deck_name_too_long() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "A deck name holds at most {MAX_NAME_LEN} characters."
        ))
        .with_code("deck_name_too_long"),
    )
}

fn deck_format_invalid() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "A deck format must be a string of at most {MAX_FORMAT_LEN} characters."
        ))
        .with_code("deck_format_invalid"),
    )
}

fn deck_note_invalid() -> Box<ApiError> {
    Box::new(ApiError::bad_request("A deck note must be a string.").with_code("deck_note_invalid"))
}

fn deck_note_too_long() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "A deck note holds at most {MAX_NOTE_LEN} characters."
        ))
        .with_code("deck_note_too_long"),
    )
}

fn deck_cover_invalid() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "A deck cover must be 1–{MAX_COVER_LEN} letters, digits, _ or -."
        ))
        .with_code("deck_cover_invalid"),
    )
}

fn deck_items_invalid() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request("The lines of a deck must be a list.")
            .with_code("deck_items_invalid"),
    )
}

fn deck_items_limit() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!("A deck holds at most {MAX_ITEMS} lines."))
            .with_code("deck_items_limit"),
    )
}

fn deck_limit_error() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!("You can keep {MAX_DECKS} decks. Delete one first."))
            .with_code("deck_limit"),
    )
}

fn deck_shared_invalid() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request("Sharing a deck needs a boolean shared field.")
            .with_code("deck_shared_invalid"),
    )
}

fn item_object_error(index: usize) -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!("Deck line {} must be an object.", index + 1))
            .with_code("deck_item_invalid"),
    )
}

fn item_type_error(field: &str, index: usize) -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "Deck line {} has a {field} of the wrong type.",
            index + 1
        ))
        .with_code("deck_item_type_invalid"),
    )
}

fn item_key_error(index: usize) -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "Deck line {} needs a key of 1–{MAX_ITEM_KEY_LEN} characters.",
            index + 1
        ))
        .with_code("deck_item_key_invalid"),
    )
}

fn item_card_id_error(index: usize) -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "Deck line {} needs a cardId of 1–12 digits.",
            index + 1
        ))
        .with_code("deck_item_card_id_invalid"),
    )
}

fn item_qty_error(index: usize) -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "Deck line {} needs a qty integer of 1–{MAX_QTY}.",
            index + 1
        ))
        .with_code("deck_item_qty_invalid"),
    )
}

fn item_section_error(index: usize) -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "Deck line {} needs a section of 1–{MAX_SECTION_LEN} letters, digits, _ or -.",
            index + 1
        ))
        .with_code("deck_item_section_invalid"),
    )
}

/// Same 404 for missing, invalid-shape, un-shared, forgotten, and other users'
/// decks so ids and share tokens never leak.
pub fn missing_error() -> Box<ApiError> {
    Box::new(ApiError::not_found("Deck not found.").with_code("deck_not_found"))
}

fn deck_changed_error(stored: &Deck) -> Box<ApiError> {
    Box::new(
        ApiError::conflict("This deck was changed elsewhere.")
            .with_code("deck_changed")
            .with_field("deck", stored.to_json()),
    )
}

// ---------------------------------------------------------------------------
// Identifiers and tokens
// ---------------------------------------------------------------------------

pub fn is_deck_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && !(value.starts_with("__") && value.ends_with("__"))
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

pub fn is_client_key(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_KEY_LEN
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Deterministic document id for `(uid, client_key)`. Length-prefixing `uid`
/// prevents boundary collisions between pairs like `("ab", "c")` and `("a", "bc")`.
pub fn deck_id_for_key(uid: &str, key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update((uid.len() as u64).to_be_bytes());
    hasher.update(uid.as_bytes());
    hasher.update(b":");
    hasher.update(key.as_bytes());
    let digest = hasher.finalize();
    format!("d_{}", hex::encode(&digest[..16]))
}

pub fn new_share_token() -> String {
    let mut bytes = [0u8; SHARE_TOKEN_BYTES];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    hex::encode(bytes)
}

pub fn is_share_token(value: &str) -> bool {
    value.len() == SHARE_TOKEN_BYTES * 2
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn doc_path(id: &str) -> String {
    format!("{COLLECTION}/{id}")
}

fn is_ascii_digits(value: &str) -> bool {
    !value.is_empty() && value.len() <= 12 && value.bytes().all(|byte| byte.is_ascii_digit())
}

// ---------------------------------------------------------------------------
// Text and field sanitization
// ---------------------------------------------------------------------------

fn clean_note(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\n' | '\t' => out.push(ch),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.trim().to_string()
}

fn sanitize_game_input(value: Option<&Json>) -> Result<String> {
    let raw = match value {
        Some(Json::String(text)) => text.as_str(),
        _ => return Err(deck_game_invalid()),
    };
    let cleaned = clean_text(raw);
    if cleaned.is_empty() {
        return Err(deck_game_invalid());
    }
    let normalized = normalize_ingest_game(&cleaned);
    if !normalized.is_empty() {
        return Ok(normalized);
    }
    if is_pokemon_ingest_game(&cleaned.to_ascii_lowercase()) {
        return Ok("pokemon".to_string());
    }
    Err(deck_game_invalid())
}

fn sanitize_name_input(value: Option<&Json>) -> Result<String> {
    let raw = match value {
        Some(Json::String(text)) => text.as_str(),
        _ => return Err(deck_name_required()),
    };
    let name = clean_text(raw);
    if name.is_empty() {
        return Err(deck_name_required());
    }
    if name.chars().count() > MAX_NAME_LEN {
        return Err(deck_name_too_long());
    }
    Ok(name)
}

fn sanitize_format_input(value: Option<&Json>) -> Result<String> {
    let raw = match value {
        None => return Ok(String::new()),
        Some(Json::String(text)) => text.as_str(),
        Some(_) => return Err(deck_format_invalid()),
    };
    let format = clean_text(raw);
    if format.chars().count() > MAX_FORMAT_LEN {
        return Err(deck_format_invalid());
    }
    Ok(format)
}

fn sanitize_note_input(value: Option<&Json>) -> Result<String> {
    let raw = match value {
        None => return Ok(String::new()),
        Some(Json::String(text)) => text.as_str(),
        Some(_) => return Err(deck_note_invalid()),
    };
    let note = clean_note(raw);
    if note.chars().count() > MAX_NOTE_LEN {
        return Err(deck_note_too_long());
    }
    Ok(note)
}

fn sanitize_cover_input(value: Option<&Json>) -> Result<Option<String>> {
    let raw = match value {
        None | Some(Json::Null) => return Ok(None),
        Some(Json::String(text)) => text.trim(),
        Some(_) => return Err(deck_cover_invalid()),
    };
    if raw.is_empty() {
        return Ok(None);
    }
    if raw.len() > MAX_COVER_LEN
        || !raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(deck_cover_invalid());
    }
    Ok(Some(raw.to_string()))
}

fn sanitize_display(value: Option<&Json>, cap: usize) -> String {
    match value {
        Some(Json::String(text)) => clean_text(text).chars().take(cap).collect(),
        _ => String::new(),
    }
}

fn sanitize_card_id_value(value: Option<&Json>) -> Option<String> {
    let owned;
    let text = match value {
        Some(Json::String(s)) => s.trim(),
        Some(Json::Number(n)) => {
            let whole = n.as_i64().filter(|&v| v > 0)?;
            owned = whole.to_string();
            owned.as_str()
        }
        _ => return None,
    };
    if !is_ascii_digits(text) {
        return None;
    }
    let digits = text.trim_start_matches('0');
    if digits.is_empty() {
        return None;
    }
    Some(digits.to_string())
}

fn sanitize_section_input(value: Option<&Json>, index: usize) -> Result<String> {
    let raw = match value {
        None => return Ok(DEFAULT_SECTION.to_string()),
        Some(Json::String(text)) => text.trim(),
        Some(_) => return Err(item_type_error("section", index)),
    };
    if raw.is_empty() {
        return Err(item_section_error(index));
    }
    let section = raw.to_ascii_lowercase();
    if section.len() > MAX_SECTION_LEN
        || !section.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
    {
        return Err(item_section_error(index));
    }
    Ok(section)
}

fn stored_text(object: &Map<String, Json>, key: &str, cap: usize) -> String {
    object
        .get(key)
        .and_then(Json::as_str)
        .map(|s| clean_text(s).chars().take(cap).collect())
        .unwrap_or_default()
}

fn stored_optional_string(document: &Document, field: &str) -> Option<String> {
    match document.get(field) {
        Some(Value::String(s)) if !s.is_empty() => Some(s),
        _ => None,
    }
}

fn stored_iso(document: &Document, field: &str) -> String {
    document
        .get(field)
        .and_then(|value| iso_timestamp(&value))
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Deck items and deck shape
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeckItem {
    pub key: String,
    pub card_id: String,
    pub name: String,
    pub number: String,
    pub set: String,
    pub section: String,
    pub qty: i64,
}

impl DeckItem {
    pub fn from_input(value: &Json, index: usize) -> Result<Self> {
        let object = value.as_object().ok_or_else(|| item_object_error(index))?;

        for field in ["key", "name", "number", "set", "section"] {
            if let Some(val) = object.get(field) {
                if !val.is_string() {
                    return Err(item_type_error(field, index));
                }
            }
        }
        if let Some(val) = object.get("cardId") {
            let valid_type = matches!(val, Json::String(_))
                || matches!(val, Json::Number(n) if n.as_i64().is_some_and(|v| v >= 0));
            if !valid_type {
                return Err(item_type_error("cardId", index));
            }
        }
        if let Some(val) = object.get("qty") {
            if !val.is_number() {
                return Err(item_type_error("qty", index));
            }
        }

        let key = match object.get("key").and_then(Json::as_str) {
            Some(s) => clean_text(s),
            None => return Err(item_key_error(index)),
        };
        if key.is_empty() || key.chars().count() > MAX_ITEM_KEY_LEN {
            return Err(item_key_error(index));
        }

        let card_id = sanitize_card_id_value(object.get("cardId"))
            .ok_or_else(|| item_card_id_error(index))?;

        let qty = match object.get("qty") {
            Some(Json::Number(n)) => match n.as_i64() {
                Some(q) if (1..=MAX_QTY).contains(&q) => q,
                _ => return Err(item_qty_error(index)),
            },
            _ => return Err(item_qty_error(index)),
        };

        let section = sanitize_section_input(object.get("section"), index)?;
        let name = sanitize_display(object.get("name"), MAX_DISPLAY_LEN);
        let number = sanitize_display(object.get("number"), MAX_NUMBER_LEN);
        let set = sanitize_display(object.get("set"), MAX_DISPLAY_LEN);

        Ok(Self {
            key,
            card_id,
            name,
            number,
            set,
            section,
            qty,
        })
    }

    pub fn from_stored(value: &Json) -> Option<Self> {
        let object = value.as_object()?;
        let key = stored_text(object, "key", MAX_ITEM_KEY_LEN);
        let card_id = sanitize_card_id_value(object.get("cardId"))?;
        let qty = object
            .get("qty")
            .and_then(Json::as_i64)
            .filter(|q| (1..=MAX_QTY).contains(q))?;
        let raw_section = stored_text(object, "section", MAX_SECTION_LEN).to_ascii_lowercase();
        let section = if raw_section.is_empty() {
            DEFAULT_SECTION.to_string()
        } else {
            raw_section
        };
        Some(Self {
            key,
            card_id,
            name: stored_text(object, "name", MAX_DISPLAY_LEN),
            number: stored_text(object, "number", MAX_NUMBER_LEN),
            set: stored_text(object, "set", MAX_DISPLAY_LEN),
            section,
            qty,
        })
    }

    pub fn to_json(&self) -> Json {
        json!({
            "key": self.key,
            "cardId": self.card_id,
            "name": self.name,
            "number": self.number,
            "set": self.set,
            "section": self.section,
            "qty": self.qty,
        })
    }
}

/// User-authored deck content. Compared for idempotent creates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeckContent {
    pub game: String,
    pub name: String,
    pub format: String,
    pub note: String,
    pub cover: Option<String>,
    pub items: Vec<DeckItem>,
}

impl DeckContent {
    pub fn from_json(value: &Json) -> Result<Self> {
        let object = value.as_object().ok_or_else(deck_body_invalid)?;
        let game = sanitize_game_input(object.get("game"))?;
        let name = sanitize_name_input(object.get("name"))?;
        let format = sanitize_format_input(object.get("format"))?;
        let note = sanitize_note_input(object.get("note"))?;
        let cover = sanitize_cover_input(object.get("cover"))?;
        let items = match object.get("items") {
            None | Some(Json::Null) => Vec::new(),
            Some(Json::Array(values)) => {
                if values.len() > MAX_ITEMS {
                    return Err(deck_items_limit());
                }
                let mut parsed = Vec::with_capacity(values.len());
                for (index, item) in values.iter().enumerate() {
                    parsed.push(DeckItem::from_input(item, index)?);
                }
                parsed
            }
            Some(_) => return Err(deck_items_invalid()),
        };
        Ok(Self {
            game,
            name,
            format,
            note,
            cover,
            items,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deck {
    pub id: String,
    pub rev: i64,
    pub game: String,
    pub name: String,
    pub format: String,
    pub note: String,
    pub cover: Option<String>,
    pub items: Vec<DeckItem>,
    pub share_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

impl Deck {
    pub fn from_document(document: &Document) -> Self {
        let mut items = match document.get("items") {
            Some(Value::Array(values)) => values
                .iter()
                .filter_map(|value| DeckItem::from_stored(&value.to_plain_json()))
                .collect(),
            _ => Vec::new(),
        };
        items.truncate(MAX_ITEMS);
        let share_id = stored_optional_string(document, "shareId").filter(|s| is_share_token(s));
        let cover = stored_optional_string(document, "cover");
        let rev = document.get_i64("rev").unwrap_or(1).max(1);
        Self {
            id: document.id(),
            rev,
            game: clean_text(&document.get_str("game")),
            name: clean_text(&document.get_str("name"))
                .chars()
                .take(MAX_NAME_LEN)
                .collect(),
            format: clean_text(&document.get_str("format"))
                .chars()
                .take(MAX_FORMAT_LEN)
                .collect(),
            note: clean_note(&document.get_str("note"))
                .chars()
                .take(MAX_NOTE_LEN)
                .collect(),
            cover,
            items,
            share_id,
            created_at: stored_iso(document, "createdAt"),
            updated_at: stored_iso(document, "updatedAt"),
        }
    }

    pub fn content(&self) -> DeckContent {
        DeckContent {
            game: self.game.clone(),
            name: self.name.clone(),
            format: self.format.clone(),
            note: self.note.clone(),
            cover: self.cover.clone(),
            items: self.items.clone(),
        }
    }

    pub fn same_content(&self, input: &DeckContent) -> bool {
        self.game == input.game
            && self.name == input.name
            && self.format == input.format
            && self.note == input.note
            && self.cover == input.cover
            && self.items == input.items
    }

    /// Exact contract shape: never includes owner uid or email.
    pub fn to_json(&self) -> Json {
        json!({
            "id": self.id,
            "rev": self.rev,
            "game": self.game,
            "name": self.name,
            "format": self.format,
            "note": self.note,
            "cover": self.cover,
            "items": self.items.iter().map(DeckItem::to_json).collect::<Vec<_>>(),
            "shareId": self.share_id,
            "createdAt": iso_or_null(&self.created_at),
            "updatedAt": iso_or_null(&self.updated_at),
        })
    }

    /// Summary shape for `GET /api/marketplace-decks`: omits `items` and `note`,
    /// adds `count`, `unique`, and up to 3 cardIds in `fan`.
    pub fn to_summary_json(&self) -> Json {
        let count: i64 = self.items.iter().map(|item| item.qty).sum();
        let unique = self
            .items
            .iter()
            .map(|item| item.key.as_str())
            .collect::<HashSet<_>>()
            .len();
        let mut fan: Vec<&str> = Vec::with_capacity(3);
        if let Some(cover) = self.cover.as_deref() {
            if is_ascii_digits(cover) {
                fan.push(cover);
            }
        }
        for item in &self.items {
            if fan.len() >= 3 {
                break;
            }
            if !fan.contains(&item.card_id.as_str()) {
                fan.push(item.card_id.as_str());
            }
        }
        json!({
            "id": self.id,
            "rev": self.rev,
            "game": self.game,
            "name": self.name,
            "format": self.format,
            "cover": self.cover,
            "shareId": self.share_id,
            "createdAt": iso_or_null(&self.created_at),
            "updatedAt": iso_or_null(&self.updated_at),
            "count": count,
            "unique": unique,
            "fan": fan,
        })
    }
}

fn iso_or_null(value: &str) -> Json {
    if value.is_empty() {
        Json::Null
    } else {
        Json::String(value.to_string())
    }
}

#[allow(clippy::too_many_arguments)]
fn doc_data(
    uid: &str,
    rev: i64,
    content: &DeckContent,
    share_id: Option<&str>,
    created_at_ms: i64,
    updated_at_ms: i64,
) -> DocData {
    DocData::new()
        .string("uid", uid)
        .int("rev", rev)
        .string("game", &content.game)
        .string("name", &content.name)
        .string("format", &content.format)
        .string("note", &content.note)
        .optional_string("cover", content.cover.clone())
        .array(
            "items",
            content
                .items
                .iter()
                .map(|item| Value::from_plain_json(&item.to_json()))
                .collect(),
        )
        .optional_string("shareId", share_id.map(str::to_string))
        .timestamp("createdAt", created_at_ms)
        .timestamp("updatedAt", updated_at_ms)
}

fn written_deck(
    id: &str,
    uid: &str,
    rev: i64,
    content: &DeckContent,
    share_id: Option<&str>,
    created_at_ms: i64,
    updated_at_ms: i64,
) -> Deck {
    let data = doc_data(uid, rev, content, share_id, created_at_ms, updated_at_ms);
    let mut fields = Map::new();
    for (key, value) in &data.fields {
        if let FieldValue::Value(value) = value {
            fields.insert(key.clone(), value.to_json());
        }
    }
    Deck::from_document(&Document {
        name: doc_path(id),
        create_time: None,
        update_time: None,
        fields: Some(fields),
    })
}

pub fn owned_document<'a>(document: Option<&'a Document>, uid: &str) -> Option<&'a Document> {
    document.filter(|document| document.get_str("uid") == uid)
}

fn owned_documents<'a>(documents: &'a [Document], uid: &str) -> Vec<&'a Document> {
    let mut kept = Vec::with_capacity(documents.len());
    let mut skipped = 0usize;
    for document in documents {
        match owned_document(Some(document), uid) {
            Some(doc) => kept.push(doc),
            None => skipped += 1,
        }
    }
    if skipped > 0 {
        tracing::warn!(
            skipped,
            uid,
            "a user_decks query answered documents whose uid is not the caller's; skipping them"
        );
    }
    kept
}

fn sort_decks_newest_first(decks: &mut [Deck]) {
    decks.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
}

// ---------------------------------------------------------------------------
// Request body parsers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveRequest {
    pub id: Option<String>,
    pub key: Option<String>,
    pub rev: Option<i64>,
    pub content: DeckContent,
}

impl SaveRequest {
    pub fn from_body(body: &Json) -> Result<Self> {
        let id = match body.get("id") {
            None => None,
            Some(Json::String(text)) => {
                let text = text.trim();
                if text.is_empty() {
                    None
                } else if is_deck_id(text) {
                    Some(text.to_string())
                } else {
                    return Err(missing_error());
                }
            }
            Some(_) => return Err(deck_id_invalid()),
        };

        let key = match (id.is_some(), body.get("key")) {
            (false, None) => return Err(deck_key_required()),
            (false, Some(Json::String(text))) => {
                let text = text.trim();
                if text.is_empty() {
                    return Err(deck_key_required());
                }
                if !is_client_key(text) {
                    return Err(deck_key_invalid());
                }
                Some(text.to_string())
            }
            (false, Some(_)) => return Err(deck_key_invalid()),
            (true, None) => None,
            (true, Some(Json::String(text))) => {
                let text = text.trim();
                if text.is_empty() {
                    None
                } else if is_client_key(text) {
                    Some(text.to_string())
                } else {
                    return Err(deck_key_invalid());
                }
            }
            (true, Some(_)) => return Err(deck_key_invalid()),
        };

        let rev = match (id.is_some(), body.get("rev")) {
            (true, None) => return Err(deck_rev_required()),
            (_, Some(Json::Number(n))) => {
                let Some(value) = n.as_i64().filter(|&v| v >= 0) else {
                    return Err(deck_rev_invalid());
                };
                Some(value)
            }
            (_, Some(_)) => return Err(deck_rev_invalid()),
            (false, None) => None,
        };

        let deck_value = body.get("deck").ok_or_else(deck_body_invalid)?;
        let content = DeckContent::from_json(deck_value)?;

        Ok(Self {
            id,
            key,
            rev,
            content,
        })
    }
}

pub fn id_from_body(body: &Json) -> Result<String> {
    let text = match body.get("id") {
        Some(Json::String(text)) => text.trim(),
        _ => return Err(missing_error()),
    };
    if text.is_empty() || !is_deck_id(text) {
        return Err(missing_error());
    }
    Ok(text.to_string())
}

pub fn share_from_body(body: &Json) -> Result<(String, bool)> {
    let id = id_from_body(body)?;
    let shared = body
        .get("shared")
        .and_then(Json::as_bool)
        .ok_or_else(deck_shared_invalid)?;
    Ok((id, shared))
}

// ---------------------------------------------------------------------------
// Store operations
// ---------------------------------------------------------------------------

pub async fn list_decks(firestore: &Firestore, uid: &str) -> Result<Vec<Deck>> {
    let documents = firestore
        .run_query(
            &FirestoreQuery::collection(COLLECTION)
                .where_eq("uid", uid)
                .limit(READ_LIMIT),
        )
        .await?;
    let mut decks: Vec<Deck> = owned_documents(&documents, uid)
        .into_iter()
        .map(Deck::from_document)
        .filter(|deck| !deck.id.is_empty())
        .collect();
    sort_decks_newest_first(&mut decks);
    decks.truncate(MAX_DECKS);
    Ok(decks)
}

pub async fn get_deck(firestore: &Firestore, uid: &str, id: &str) -> Result<Deck> {
    if !is_deck_id(id) {
        return Err(missing_error());
    }
    let document = firestore.doc(doc_path(id)).get().await?;
    let owned = owned_document(document.as_ref(), uid).ok_or_else(missing_error)?;
    Ok(Deck::from_document(owned))
}

pub async fn get_shared_deck(firestore: &Firestore, token: &str) -> Result<Deck> {
    if !is_share_token(token) {
        return Err(missing_error());
    }
    let documents = firestore
        .run_query(
            &FirestoreQuery::collection(COLLECTION)
                .where_eq("shareId", token)
                .limit(1),
        )
        .await?;
    // Verify the field value directly rather than trusting the index alone.
    let document = documents
        .into_iter()
        .find(|doc| doc.get_str("shareId") == token)
        .ok_or_else(missing_error)?;
    Ok(Deck::from_document(&document))
}

pub async fn apply_save(
    firestore: &Firestore,
    uid: &str,
    save: &SaveRequest,
    now_ms: i64,
) -> Result<Deck> {
    let firestore = firestore.clone();
    let uid = uid.to_string();
    let save = save.clone();
    firestore
        .run_transaction(move |transaction| {
            let uid = uid.clone();
            let save = save.clone();
            Box::pin(async move {
                match save.id.as_deref() {
                    Some(id) => {
                        let expected_rev = save.rev.ok_or_else(|| *deck_rev_required())?;
                        let reference = transaction.doc(&doc_path(id));
                        let document = transaction.get_doc(&reference).await?;
                        let existing = owned_document(document.as_ref(), &uid)
                            .ok_or_else(|| *missing_error())?;
                        let stored = Deck::from_document(existing);
                        if stored.rev != expected_rev {
                            return Err(*deck_changed_error(&stored));
                        }
                        let next_rev = stored.rev.saturating_add(1);
                        let created_at_ms =
                            existing.get_timestamp_millis("createdAt").unwrap_or(now_ms);
                        let prev_updated_ms =
                            existing.get_timestamp_millis("updatedAt").unwrap_or(0);
                        let updated_at_ms = now_ms.max(prev_updated_ms.saturating_add(1));
                        let share_id = stored.share_id.as_deref();
                        let data = doc_data(
                            &uid,
                            next_rev,
                            &save.content,
                            share_id,
                            created_at_ms,
                            updated_at_ms,
                        );
                        transaction.update(&reference, data)?;
                        Ok(written_deck(
                            id,
                            &uid,
                            next_rev,
                            &save.content,
                            share_id,
                            created_at_ms,
                            updated_at_ms,
                        ))
                    }
                    None => {
                        let key = save.key.as_deref().ok_or_else(|| *deck_key_required())?;
                        let id = deck_id_for_key(&uid, key);
                        let reference = transaction.doc(&doc_path(&id));
                        let document = transaction.get_doc(&reference).await?;
                        if let Some(doc) = document.as_ref() {
                            let existing =
                                owned_document(Some(doc), &uid).ok_or_else(|| *missing_error())?;
                            let stored = Deck::from_document(existing);
                            if stored.same_content(&save.content) {
                                return Ok(stored);
                            }
                            return Err(*deck_changed_error(&stored));
                        }
                        let documents = transaction
                            .get_query(
                                &FirestoreQuery::collection(COLLECTION)
                                    .where_eq("uid", uid.as_str())
                                    .limit(READ_LIMIT),
                            )
                            .await?;
                        let count = owned_documents(&documents, &uid).len();
                        if count >= MAX_DECKS {
                            return Err(*deck_limit_error());
                        }
                        let data = doc_data(&uid, 1, &save.content, None, now_ms, now_ms);
                        transaction.create(&reference, data)?;
                        Ok(written_deck(
                            &id,
                            &uid,
                            1,
                            &save.content,
                            None,
                            now_ms,
                            now_ms,
                        ))
                    }
                }
            })
        })
        .await
        .map_err(Box::new)
}

pub async fn delete_deck(firestore: &Firestore, uid: &str, id: &str) -> Result<()> {
    if !is_deck_id(id) {
        return Err(missing_error());
    }
    let firestore = firestore.clone();
    let uid = uid.to_string();
    let id = id.to_string();
    firestore
        .run_transaction(move |transaction| {
            let uid = uid.clone();
            let id = id.clone();
            Box::pin(async move {
                let reference = transaction.doc(&doc_path(&id));
                let document = transaction.get_doc(&reference).await?;
                if owned_document(document.as_ref(), &uid).is_none() {
                    return Err(*missing_error());
                }
                transaction.delete(&reference);
                Ok(())
            })
        })
        .await
        .map_err(Box::new)
}

pub async fn apply_share(
    firestore: &Firestore,
    uid: &str,
    id: &str,
    shared: bool,
    now_ms: i64,
) -> Result<Deck> {
    if !is_deck_id(id) {
        return Err(missing_error());
    }
    let firestore = firestore.clone();
    let uid = uid.to_string();
    let id = id.to_string();
    firestore
        .run_transaction(move |transaction| {
            let uid = uid.clone();
            let id = id.clone();
            Box::pin(async move {
                let reference = transaction.doc(&doc_path(&id));
                let document = transaction.get_doc(&reference).await?;
                let existing =
                    owned_document(document.as_ref(), &uid).ok_or_else(|| *missing_error())?;
                let stored = Deck::from_document(existing);
                let next_share = if shared {
                    Some(stored.share_id.clone().unwrap_or_else(new_share_token))
                } else {
                    None
                };
                if next_share == stored.share_id {
                    return Ok(stored);
                }
                let created_at_ms = existing.get_timestamp_millis("createdAt").unwrap_or(now_ms);
                let prev_updated_ms = existing.get_timestamp_millis("updatedAt").unwrap_or(0);
                let updated_at_ms = now_ms.max(prev_updated_ms.saturating_add(1));
                let content = stored.content();
                let data = doc_data(
                    &uid,
                    stored.rev,
                    &content,
                    next_share.as_deref(),
                    created_at_ms,
                    updated_at_ms,
                );
                transaction.update(&reference, data)?;
                Ok(written_deck(
                    &id,
                    &uid,
                    stored.rev,
                    &content,
                    next_share.as_deref(),
                    created_at_ms,
                    updated_at_ms,
                ))
            })
        })
        .await
        .map_err(Box::new)
}
