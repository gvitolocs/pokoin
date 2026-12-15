//! Custom collections — the seller's own named lists of cards and the value
//! series of each one.
//!
//! A collection is a list the seller writes by hand: it may hold cards they do
//! not own, and it keeps no record of when anything was acquired, so its daily
//! series is a backtest of one basket. The pricing rules are therefore *the same
//! functions* the main graph uses — [`crate::domain::portfolio_history`]'s slice
//! keys, sold price book and carry-forward — fed with rows shaped like the stock
//! rows of [`crate::domain::portfolio_history::HOLDINGS_SQL`] rather than database
//! rows. Nothing here queries a database or speaks HTTP;
//! [`crate::handlers::portfolio_collections`] does.
//!
//! Stored one document per collection in Firestore `portfolio_collections`, read
//! back by a `uid` equality query, so no composite index is needed.

use std::collections::HashMap;

use serde_json::{json, Map, Value as Json};

use crate::error::ApiError;
use crate::firestore::{
    new_document_id, DocData, Document, FieldValue, Firestore, Query as FirestoreQuery, Value,
};

use super::collection::iso_timestamp;
use super::marketplace_game::{is_pokemon_ingest_game, normalize_ingest_game};
use super::poko_market_math::{normalize_language, parse_iso_millis, CONDITIONS};
use super::portfolio_history::{
    add_utc_days, condition_key, holding_slices, language_key, last_sold_for, num, round2,
    sold_slice_key, value_holdings_on, Holding, PricePoint, HISTORY_DAYS, PRICE_BASIS,
};
use super::portfolio_segments::{POKEMON, UNKNOWN_GAME};

/// `ApiError` is wide, so every fallible function here hands the refusal over
/// boxed and the handler answers from the unboxed error, as
/// [`crate::handlers::poko_market`]'s boxed tools do — including the helpers called
/// inside [`Firestore::run_transaction`], whose body fixes its error to an unboxed
/// `ApiError`: each moves the refusal out of its box at that one boundary, never
/// rebuilds it.
type Result<T> = std::result::Result<T, Box<ApiError>>;

/// Firestore collection of the seller's own card lists: one document per
/// collection, found by `uid`.
pub const COLLECTION: &str = "portfolio_collections";

/// How many lists one seller keeps. Past this the dashboard draws more lines than
/// a screen shows and the graph stops being readable.
pub const MAX_COLLECTIONS: usize = 20;
/// How many cards one list holds — the ceiling an active seller's whole stock is
/// expected to stay inside.
pub const MAX_ITEMS: usize = 300;
/// How many copies of one card, the same ceiling a listing carries.
pub const MAX_QUANTITY: i64 = 999;
/// How long a collection name is.
pub const MAX_NAME_LEN: usize = 40;
/// How long a card or set title stored for display is.
pub const MAX_DISPLAY_LEN: usize = 120;

/// The `group` every collection def carries, so the client draws the lists as one
/// block beside the era and set blocks.
pub const GROUP: &str = "collection";

/// One query for a seller's collections. [`MAX_COLLECTIONS`] is the real ceiling;
/// the headroom keeps a document written under an older, looser limit readable.
const READ_LIMIT: i64 = 64;

/// The facet a saved item takes when the client leaves it out. Both are already the
/// vocabulary their own rule answers with — `NM` is one of
/// [`crate::domain::poko_market_math::CONDITIONS`] and `EN` one of its `LANGUAGES` —
/// so the round trip is the slice the price book is filed under either way.
const DEFAULT_CONDITION: &str = "NM";
const DEFAULT_LANGUAGE: &str = "EN";

/// How long either facet may be written, counted before anything is normalised: a
/// card name pasted into the condition field is a mistake, not a slice, and no price
/// key is ever that long.
const MAX_FACET_LEN: usize = 24;

/// Every slice's sold medians, oldest first — the one book the main series and
/// all of this seller's collections are priced out of.
pub type Book = HashMap<String, Vec<PricePoint>>;

/// The segment key one collection draws under, beside the era and set keys of
/// [`crate::domain::portfolio_segments`].
pub fn segment_key(id: &str) -> String {
    format!("collection:{id}")
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

fn name_missing_error() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "A collection needs a name of 1–{MAX_NAME_LEN} characters."
        ))
        .with_code("collection_name_required"),
    )
}

fn limit_error() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "You can keep {MAX_COLLECTIONS} collections. Delete one first."
        ))
        .with_code("collection_limit"),
    )
}

fn items_limit_error() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!("A collection holds at most {MAX_ITEMS} cards."))
            .with_code("collection_items_limit"),
    )
}

/// The refused card is named by its position in the request, which is the only
/// way a seller finds it in a list of 300.
fn item_error(index: usize) -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "Collection card {} needs a card id of 1–12 digits and a quantity of \
             1–{MAX_QUANTITY}.",
            index + 1
        ))
        .with_code("collection_item_invalid"),
    )
}

fn items_shape_error() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request("The cards of a collection must be a list.")
            .with_code("collection_item_invalid"),
    )
}

/// A facet of one card the price book has no slice for. The card is named by its
/// position, like [`item_error`], because a list of 300 is found line by line.
fn facet_error(facet: &str, index: usize) -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "Collection card {} has a {facet} the price book has no slice for.",
            index + 1
        ))
        .with_code("collection_item_invalid"),
    )
}

/// A field of a body card that is not the type this route reads: refused, not
/// coerced, so `{"graded": "true"}` cannot quietly mean `false` and `{"game":
/// ["riftbound"]}` cannot mean the default game. The card is named by position and
/// the field by name, like [`facet_error`], and the code is the one every card
/// refusal of a save carries.
fn item_field_type_error(field: &str, index: usize) -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(format!(
            "Collection card {} has a {field} that is not the type a collection stores.",
            index + 1
        ))
        .with_code("collection_item_invalid"),
    )
}

/// The id of the list a save replaces, sent as something other than a string. It is
/// not read as a create: a body that means to replace one list must not write a
/// second one because its client serialized the id wrong.
fn save_id_type_error() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request("A collection save names the list it replaces with an id string.")
            .with_code("collection_item_invalid"),
    )
}

/// An unknown id, an already-deleted id and another seller's id answer this, so a
/// collection id never leaks through an error.
fn missing_error() -> Box<ApiError> {
    Box::new(ApiError::not_found("Collection not found.").with_code("collection_not_found"))
}

fn name_taken_error() -> Box<ApiError> {
    Box::new(
        ApiError::conflict("You already have a collection with that name.")
            .with_code("collection_name_taken"),
    )
}

// ---------------------------------------------------------------------------
// Text and fields
// ---------------------------------------------------------------------------

/// Control characters out, ends trimmed, inner whitespace runs collapsed to one
/// space, so a pasted title draws the way the seller typed it. A line break between
/// two words is a space, not a glue: `Charizard\n  ex` is "Charizard ex".
pub fn clean_text(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_whitespace() || !character.is_control())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn text_of(value: Option<&Json>) -> String {
    match value {
        Some(Json::String(text)) => text.clone(),
        Some(Json::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

fn bool_of(object: &Map<String, Json>, key: &str) -> bool {
    object.get(key).and_then(Json::as_bool).unwrap_or(false)
}

/// A field this route reads as text: a string, or the field absent. A `null` that is
/// *present* is not the absence — it is a value of a type no reading of this field has,
/// so it lands here as not-text and the caller answers it the way it answers a number or
/// a flag in this place.
fn not_text(value: Option<&Json>) -> bool {
    !matches!(value, None | Some(Json::String(_)))
}

/// The JSON type a field of a save body is read as. Only a field that is *absent* is
/// the documented default: one that is present — a JSON `null` included — must be of
/// the type named here, or [`require_body_types`] refuses it rather than coercing it
/// into a text or a flag it does not mean.
#[derive(Clone, Copy)]
enum FieldType {
    /// Text, or nothing.
    Text,
    /// A JSON `true` or `false`, or nothing.
    Flag,
    /// Digits in a string, or a whole number that is not negative.
    Id,
    /// A count: a JSON number, or the digits of one in a string. A fraction is the
    /// right type and the wrong value, so it fits here and is refused by value
    /// afterwards.
    Count,
}

impl FieldType {
    fn fits(self, value: &Json) -> bool {
        match (self, value) {
            (FieldType::Text, Json::String(_)) | (FieldType::Flag, Json::Bool(_)) => true,
            (FieldType::Id, Json::String(_)) => true,
            (FieldType::Id, Json::Number(number)) => {
                number.as_i64().is_some_and(|whole| whole >= 0)
            }
            (FieldType::Count, Json::Number(_)) => true,
            (FieldType::Count, Json::String(text)) => {
                let text = text.trim();
                !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
            }
            _ => false,
        }
    }
}

/// Every field of a body card whose type is checked, aliases included. The order is
/// the order a card that carries two wrong fields is reported in. `quantity` is here
/// for its type alone: the value rules that read it are unchanged, so a fraction or a
/// count past the cap stays the refusal by value it always was.
const BODY_FIELDS: &[(&str, FieldType)] = &[
    ("game", FieldType::Text),
    ("cardId", FieldType::Id),
    ("card_id", FieldType::Id),
    ("condition", FieldType::Text),
    ("language", FieldType::Text),
    ("reverse", FieldType::Flag),
    ("firstEdition", FieldType::Flag),
    ("first_edition", FieldType::Flag),
    ("graded", FieldType::Flag),
    ("quantity", FieldType::Count),
    ("name", FieldType::Text),
    ("setName", FieldType::Text),
    ("set_name", FieldType::Text),
];

/// Refuse a body card that carries one of [`BODY_FIELDS`] as a type this route does
/// not read it as, a JSON `null` included: a field that is there and empty of a value
/// is not a field that was left out, and the default it would take is a statement the
/// seller never made. Only a body is checked: a stored document is read leniently
/// whatever type a field happens to have, so a line written before this rule, or by
/// another writer, still draws instead of vanishing from the seller's list.
fn require_body_types(object: &Map<String, Json>, index: usize) -> Result<()> {
    for (field, kind) in BODY_FIELDS {
        if let Some(value) = object.get(*field) {
            if !kind.fits(value) {
                return Err(item_field_type_error(field, index));
            }
        }
    }
    Ok(())
}

/// A collection name: cleaned, and 1 to [`MAX_NAME_LEN`] characters.
pub fn sanitize_name(value: Option<&Json>) -> Result<String> {
    let name = clean_text(&text_of(value));
    if name.is_empty() || name.chars().count() > MAX_NAME_LEN {
        return Err(name_missing_error());
    }
    Ok(name)
}

/// Display-only text (a card or a set title): cleaned and capped, never refused.
pub fn sanitize_display(value: Option<&Json>) -> String {
    clean_text(&text_of(value))
        .chars()
        .take(MAX_DISPLAY_LEN)
        .collect()
}

/// A public `card_id`: at most 12 ASCII digits, and not zero. Leading zeros come
/// off, so `0012` is stored, answered, merged and looked up as the `12` the catalog
/// carries — two spellings of one card must not become two lines that each price.
fn sanitize_card_id(value: Option<&Json>) -> Option<String> {
    let text = text_of(value);
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let digits = text.trim_start_matches('0');
    if digits.is_empty() || digits.len() > 12 {
        return None;
    }
    Some(digits.to_string())
}

/// An owned quantity: a whole number 1..=[`MAX_QUANTITY`], or one when the field
/// is absent.
fn sanitize_quantity(value: Option<&Json>) -> Option<i64> {
    let quantity = match value {
        None | Some(Json::Null) => 1,
        Some(Json::Number(number)) => match number.as_i64() {
            Some(whole) => whole,
            None => {
                let float = number.as_f64()?;
                if float.fract() != 0.0 {
                    return None;
                }
                float as i64
            }
        },
        Some(Json::String(text)) => text.trim().parse().ok()?,
        Some(_) => return None,
    };
    (1..=MAX_QUANTITY).contains(&quantity).then_some(quantity)
}

/// A facet a stored document carries that a body would be refused for: kept, so the
/// seller still sees the line they wrote, and capped so it cannot bloat the answer.
fn kept_facet(raw: &str) -> String {
    clean_text(raw).chars().take(MAX_FACET_LEN).collect()
}

/// The condition an item is stored and answered with: one of
/// [`crate::domain::poko_market_math::CONDITIONS`], the scale the listing forms and
/// the sold rows are filed in. [`condition_key`] is the accept-list, so `Near Mint`,
/// `near mint` and `NM` are one slice and `poor`, `PO` and `Poor` one more; a wear
/// phrase it does not understand names no slice, so a body is refused and a stored
/// card keeps its line at nothing.
fn sanitize_condition(value: Option<&Json>, at: Where) -> Result<String> {
    let raw = text_of(value);
    if clean_text(&raw).is_empty() {
        return Ok(DEFAULT_CONDITION.to_string());
    }
    if raw.chars().count() > MAX_FACET_LEN {
        return at.refused("condition", || kept_facet(&raw));
    }
    let key = condition_key(&raw);
    match CONDITIONS.iter().find(|name| condition_key(name) == key) {
        Some(name) => Ok((*name).to_string()),
        None => at.refused("condition", || kept_facet(&raw)),
    }
}

/// The language an item is stored and answered with, as the code the sold book is
/// filed under: `English`, `english`, `en` and `EN` are the one `EN` slice, `ja` and
/// `Japanese` the one `JP`, `zh-tw` the one `ZHT`. The marketplace's own normalizer is
/// the accept-list, and a code that is not two or three ASCII letters keys no slice at
/// all — so a body is refused rather than filed under a key no sale has, and a stored
/// card keeps its line at nothing.
///
/// The rule is the *shape* of the code, deliberately, and not membership in the
/// normalizer's `LANGUAGES`: that list is what *it* can answer, which is narrower than
/// what the marketplace files sales under. The seller's own picker offers `TH` and `VI`
/// (`market/src/card-desk.js`, `LIST_LANGS`) and the sold writer files a Thai listing
/// under `TH` (`apps/cardtrader-sold/src/listing.rs`), so a closed list would answer
/// `collection_item_invalid` to a card its own database prices, and lock a list that
/// already stores one out of ever being saved again.
fn sanitize_language(value: Option<&Json>, at: Where) -> Result<String> {
    let raw = text_of(value);
    if clean_text(&raw).is_empty() {
        return Ok(DEFAULT_LANGUAGE.to_string());
    }
    if raw.chars().count() > MAX_FACET_LEN {
        return at.refused("language", || kept_facet(&raw));
    }
    let guess = normalize_language(&raw);
    let code = if guess.matched {
        guess.code.to_string()
    } else {
        language_key(&raw)
    };
    let letters = code.bytes().all(|byte| byte.is_ascii_alphabetic());
    if !letters || code.len() < 2 || code.len() > 3 {
        return at.refused("language", || kept_facet(&raw));
    }
    Ok(code)
}

/// What [`crate::firestore::new_document_id`] writes: an id outside that shape
/// cannot exist, and sending it to the REST API would answer a 400 that reads as
/// a server failure. The store's own marker shape — `__` on both ends, as
/// `__namespace__` and the Datastore conversion ids are spelled — is refused with
/// it, so a name the backend reserves for itself never even reaches it: the caller
/// gets the same 404 it gets for a list that is not there.
pub fn is_collection_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 32
        && !is_reserved_id(value)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// A name the Firestore wire gives its own markers, so it is never a list id — not
/// even the two characters alone, which is what a truncated marker looks like.
fn is_reserved_id(value: &str) -> bool {
    value.starts_with("__") && value.ends_with("__")
}

/// Where a card of a collection was read from: a `?action=save` body, named by its
/// position, or a stored document. A body refuses anything the price book has no
/// slice for; a document keeps it, so a list written under an older or wider rule
/// still draws its line — held and unpriced — instead of losing the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Where {
    Body(usize),
    Stored,
}

impl Where {
    /// The refusal of a card that is not a card at all: a body names the position,
    /// which is the only way a seller finds it in a list of 300; a stored document
    /// has no position, and [`Item::stored`] drops the refusal either way.
    fn unusable(self) -> Box<ApiError> {
        item_error(match self {
            Where::Body(index) => index,
            Where::Stored => 0,
        })
    }

    /// The refusal this source answers for a facet it cannot use. Only a body
    /// refuses: a stored card is kept whatever it says.
    fn refused(self, facet: &str, kept: impl FnOnce() -> String) -> Result<String> {
        match self {
            Where::Body(index) => Err(facet_error(facet, index)),
            Where::Stored => Ok(kept()),
        }
    }
}

/// The game an item is stored, answered and priced by: the id the platform's own
/// game table carries, so a listing written `one-piece` and one written
/// `One Piece` find the `one_piece` database, and Pokémon when the field is absent.
/// A game the table does not list — and a `null`, which is a game that is there and
/// names none — has no database to price from: a body is refused, and a stored row is
/// kept because
/// [`crate::domain::portfolio_segments::game_of`] reads it as `unknown` — held and
/// unpriced, never looked up in the Pokémon catalog by a card id that only looks
/// alike.
fn sanitize_game(value: Option<&Json>, at: Where) -> Result<String> {
    if not_text(value) {
        return match at {
            Where::Body(index) => Err(item_field_type_error("game", index)),
            // A stored game that is not text names no game the platform knows, and
            // the lenient reading must not be the one a body means by saying
            // nothing: `unknown`, so the card is held and unpriced rather than
            // looked up in the Pokémon catalog by an id that only looks alike.
            Where::Stored => Ok(UNKNOWN_GAME.to_string()),
        };
    }
    let raw = text_of(value);
    if clean_text(&raw).is_empty() {
        return Ok(POKEMON.to_string());
    }
    let game = normalize_ingest_game(&raw);
    if !game.is_empty() {
        return Ok(game);
    }
    // The compacted alias list folds an accent to an underscore, so the platform's
    // own game misses its own alias; the name as written still matches.
    if is_pokemon_ingest_game(&raw.to_ascii_lowercase()) {
        return Ok(POKEMON.to_string());
    }
    at.refused("game", || clean_text(&raw))
}

// ---------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------

/// One card of one collection, as stored: what the card *is*, never what it is
/// worth. Every price is computed on the read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub game: String,
    pub card_id: String,
    pub condition: String,
    pub language: String,
    pub reverse: bool,
    pub first_edition: bool,
    pub graded: bool,
    pub quantity: i64,
    /// Display only: stored and answered, never used to find a price.
    pub name: String,
    pub set_name: String,
}

impl Item {
    /// One card as a `?action=save` body names it, or the error naming which card
    /// was refused.
    pub fn from_input(value: &Json, index: usize) -> Result<Self> {
        let object = value.as_object().ok_or_else(|| item_error(index))?;
        Self::read(object, Where::Body(index))
    }

    /// One card as a stored document holds it. `None` only for a card that cannot
    /// be drawn at all — no id, no usable quantity — never for a facet: a list
    /// written before a rule existed keeps every line it has.
    pub fn stored(value: &Json) -> Option<Self> {
        value
            .as_object()
            .and_then(|object| Self::read(object, Where::Stored).ok())
    }

    fn read(object: &Map<String, Json>, at: Where) -> Result<Self> {
        if let Where::Body(index) = at {
            require_body_types(object, index)?;
        }
        let card_id = sanitize_card_id(object.get("cardId").or_else(|| object.get("card_id")))
            .ok_or_else(|| at.unusable())?;
        let quantity = sanitize_quantity(object.get("quantity")).ok_or_else(|| at.unusable())?;
        Ok(Self {
            game: sanitize_game(object.get("game"), at)?,
            card_id,
            condition: sanitize_condition(object.get("condition"), at)?,
            language: sanitize_language(object.get("language"), at)?,
            reverse: bool_of(object, "reverse"),
            first_edition: bool_of(object, "firstEdition") || bool_of(object, "first_edition"),
            graded: bool_of(object, "graded"),
            quantity,
            name: sanitize_display(object.get("name")),
            set_name: sanitize_display(object.get("setName").or_else(|| object.get("set_name"))),
        })
    }

    /// The stored and answered shape. Every key here is one [`Item::from_input`]
    /// reads, so a document round-trips through the sanitiser unchanged.
    pub fn to_json(&self) -> Json {
        json!({
            "game": self.game,
            "cardId": self.card_id,
            "condition": self.condition,
            "language": self.language,
            "reverse": self.reverse,
            "firstEdition": self.first_edition,
            "graded": self.graded,
            "quantity": self.quantity,
            "name": self.name,
            "setName": self.set_name,
        })
    }

    /// The same item plus its price on the reported day. `null` when its slice has
    /// never sold — the gap the `cardsPriced` count of the series misses.
    pub fn to_priced_json(&self, price_pkn: Option<f64>) -> Json {
        let mut item = self.to_json();
        if let Some(object) = item.as_object_mut() {
            object.insert("pricePkn".into(), price_pkn.map_or(Json::Null, num));
        }
        item
    }

    /// A row in the shape `HOLDINGS_SQL` answers, so the sold machinery prices a
    /// collection unchanged. `blueprint_id` is empty until the handler resolves it
    /// out of the card's own game.
    pub fn row(&self) -> Json {
        json!({
            "game": self.game,
            "card_id": self.card_id,
            "blueprint_id": "",
            "condition": self.condition,
            "language": self.language,
            "reverse": self.reverse,
            "first_edition": self.first_edition,
            "graded": self.graded,
            "quantity": self.quantity,
        })
    }

    /// Two items of one slice sell for one price, so they are one line.
    fn is_same_slice(&self, other: &Item) -> bool {
        self.game == other.game
            && self.card_id == other.card_id
            && self.condition == other.condition
            && self.language == other.language
            && self.reverse == other.reverse
            && self.first_edition == other.first_edition
            && self.graded == other.graded
    }
}

/// Items of the same slice merge into the first of them: quantities add, capped
/// at [`MAX_QUANTITY`], position kept.
pub fn merge_items(items: Vec<Item>) -> Vec<Item> {
    let mut merged: Vec<Item> = Vec::with_capacity(items.len());
    for item in items {
        match merged.iter_mut().find(|kept| kept.is_same_slice(&item)) {
            Some(kept) => {
                kept.quantity = kept
                    .quantity
                    .saturating_add(item.quantity)
                    .min(MAX_QUANTITY);
            }
            None => merged.push(item),
        }
    }
    merged
}

/// Every card of a save, each refused by its own index, then merged by slice.
pub fn sanitize_items(values: &[Json]) -> Result<Vec<Item>> {
    if values.len() > MAX_ITEMS {
        return Err(items_limit_error());
    }
    let mut items = Vec::with_capacity(values.len());
    for (index, value) in values.iter().enumerate() {
        items.push(Item::from_input(value, index)?);
    }
    Ok(merge_items(items))
}

// ---------------------------------------------------------------------------
// Collections
// ---------------------------------------------------------------------------

/// One stored collection, with the timestamps it was written with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    pub id: String,
    pub name: String,
    pub items: Vec<Item>,
    /// ISO 8601 UTC, empty when the document carries no timestamp.
    pub created_at: String,
    pub updated_at: String,
}

impl Collection {
    pub fn key(&self) -> String {
        segment_key(&self.id)
    }
}

fn stored_iso(document: &Document, field: &str) -> String {
    document
        .get(field)
        .and_then(|value| iso_timestamp(&value))
        .unwrap_or_default()
}

/// A stored document as a collection. A card with no id or no usable quantity is
/// dropped one by one rather than failing the read: a document written before a
/// limit existed must still show the seller the cards in it that are fine. Every
/// other oddity of a stored card — a game the platform stopped listing, a facet no
/// slice carries — is kept, so the line stays on the graph at nothing rather than
/// disappearing.
///
/// The items are merged by slice like a write's are, because two stored rows can
/// name one slice after a rule changed underneath them: a `0012` and a `12` written
/// before the zeros came off, or two copies one later sanitiser folds into one
/// facet. Read apart they price the same sales twice and the graph counts the card
/// twice; merged they are one line with the copies added.
///
/// The merged list is then cut at [`MAX_ITEMS`]. A write cannot store past it, so a
/// document that holds more is an old or a hand-made one, and the ceiling the pricing,
/// the day maths and the answer body are all sized for is a promise this read keeps
/// whatever the document says.
pub fn collection_from_document(document: &Document) -> Collection {
    let mut items = match document.get("items") {
        Some(Value::Array(values)) => merge_items(
            values
                .iter()
                .filter_map(|value| Item::stored(&value.to_plain_json()))
                .collect(),
        ),
        _ => Vec::new(),
    };
    items.truncate(MAX_ITEMS);
    Collection {
        id: document.id(),
        name: clean_text(&document.get_str("name"))
            .chars()
            .take(MAX_NAME_LEN)
            .collect(),
        items,
        created_at: stored_iso(document, "createdAt"),
        updated_at: stored_iso(document, "updatedAt"),
    }
}

/// The document a collection is stored as. The whole document is written on every
/// save, so a field an earlier write set and this one dropped cannot linger.
pub fn doc_data(
    uid: &str,
    name: &str,
    items: &[Item],
    created_at_ms: i64,
    updated_at_ms: i64,
) -> DocData {
    DocData::new()
        .string("uid", uid)
        .string("name", name)
        .array(
            "items",
            items
                .iter()
                .map(|item| Value::from_plain_json(&item.to_json()))
                .collect(),
        )
        .timestamp("createdAt", created_at_ms)
        .timestamp("updatedAt", updated_at_ms)
}

/// The document, but only when it is this seller's. A Firestore miss (`Ok(None)`)
/// and another seller's document answer the same way, so an id never leaks.
pub fn owned_document<'a>(document: Option<&'a Document>, uid: &str) -> Option<&'a Document> {
    document.filter(|document| document.get_str("uid") == uid)
}

/// The documents of a listing query that pass the very check [`owned_document`]
/// applies to a read-by-id. The equality the store was asked for is not evidence:
/// `where_eq("uid", …)` answers whatever its index holds, and a document that got
/// into this seller's answer would be drawn as their list, counted against their cap,
/// refused a name for colliding with it, and priced from their market reads. What
/// fails is left out, and the query says so once — a store handing back what it was
/// not asked for is not something a seller can act on, and not something to log sixty
/// times for one request. The uid is always one this route verified from the token,
/// never the empty string that is what a document with no `uid` reads as.
fn owned_documents<'a>(documents: &'a [Document], uid: &str) -> Vec<&'a Document> {
    let mut kept = Vec::with_capacity(documents.len());
    let mut skipped = 0usize;
    for document in documents {
        match owned_document(Some(document), uid) {
            Some(document) => kept.push(document),
            None => skipped += 1,
        }
    }
    if skipped > 0 {
        tracing::warn!(
            skipped,
            uid,
            "a portfolio collections query answered documents whose uid is not the caller's; they are left out of the answer"
        );
    }
    kept
}

/// What a `?action=save` body asks for: the list to write, already cleaned and
/// merged, and the id it replaces when the client sent one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Save {
    pub id: Option<String>,
    pub name: String,
    pub items: Vec<Item>,
}

impl Save {
    /// The body of a `?action=save`, read strictly: every field it carries must be
    /// the type this route stores, so nothing is defaulted into meaning something
    /// else — `null` is one of the types it does not store, and only `items` is
    /// exempted, where it means the empty list. See [`require_body_types`] for the
    /// cards and [`save_id_type_error`] for the id.
    pub fn from_body(body: &Json) -> Result<Self> {
        // A name sent as anything but text names no list; it is the refusal the
        // seller gets for a missing one, because this route reads no name out of it.
        if not_text(body.get("name")) {
            return Err(name_missing_error());
        }
        let name = sanitize_name(body.get("name"))?;
        let id = match body.get("id") {
            None => None,
            Some(Json::String(text)) => {
                let text = clean_text(text);
                if text.is_empty() {
                    None
                } else if is_collection_id(&text) {
                    Some(text)
                } else {
                    // An id outside the shape Firestore writes cannot exist, and
                    // asking for it must read as "not yours", not as a bad request.
                    return Err(missing_error());
                }
            }
            // Not a string — a `null` included, which is an id that is present and
            // says nothing — so not an id: refused rather than read as a create.
            Some(_) => return Err(save_id_type_error()),
        };
        // The one field of a body that may be sent as null: an empty list is what it
        // says, the same thing its absence says.
        let items = match body.get("items") {
            None | Some(Json::Null) => Vec::new(),
            Some(Json::Array(values)) => sanitize_items(values)?,
            Some(_) => return Err(items_shape_error()),
        };
        Ok(Self { id, name, items })
    }
}

/// What a `?action=delete` body names. An id that is absent or not a string gets
/// the same 404 every other seller's id answers with: the request cannot say which
/// list it means, and saying so must not distinguish it from a list that is not
/// yours.
pub fn delete_body_id(body: &Json) -> Result<String> {
    let text = match body.get("id") {
        None | Some(Json::Null) => String::new(),
        Some(value @ Json::String(_)) => clean_text(&text_of(Some(value))),
        Some(_) => return Err(missing_error()),
    };
    if text.is_empty() {
        return Err(missing_error());
    }
    Ok(text)
}

/// Two names the seller would read as one list. The compare is case-insensitive
/// because the dashboard draws names as titles, so `Vault` and `VAULT` are the same
/// line to whoever looks at the graph.
pub fn names_collide(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// This seller's collections, oldest first — the order the graph draws them in.
/// Firestore answers a `where_eq` query in document-id order and the auto ids are
/// not monotonic, so the stored creation time is what orders them. Whatever the
/// query answers goes through [`owned_documents`] first: the equality is what the
/// store was asked for, not what this seller owns.
pub async fn list_collections(firestore: &Firestore, uid: &str) -> Result<Vec<Collection>> {
    let documents = firestore
        .run_query(
            &FirestoreQuery::collection(COLLECTION)
                .where_eq("uid", uid)
                .limit(READ_LIMIT),
        )
        .await?;
    Ok(sorted_collections(
        owned_documents(&documents, uid)
            .into_iter()
            .map(collection_from_document),
    ))
}

/// The order every answer of this route lists the seller's lists in, and the filter
/// that drops a document with no id. Both the store read and a write's in-memory
/// after-state go through it, so a committed save answers the same order a re-read
/// would.
fn sorted_collections(items: impl Iterator<Item = Collection>) -> Vec<Collection> {
    let mut collections: Vec<Collection> = items
        .filter(|collection| !collection.id.is_empty())
        .collect();
    sort_collections(&mut collections);
    collections
}

/// Oldest first by creation instant, and by document id where two lists carry one
/// instant between them.
///
/// The order holds because `new_list_created_at` stamps a new list with the current
/// instant, or with one millisecond past the newest of the lists the save read when the
/// current instant is not later than that newest: a new list is always later than every
/// stored list of that seller whose creation instant can be read, and the id decides
/// only between stored lists that already share one.
fn sort_collections(collections: &mut [Collection]) {
    collections.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// The lists one answer values: at most [`MAX_COLLECTIONS`], oldest first.
///
/// The store read and a write's after-state already hand the lists over in that
/// order, so this is only the cut. A read reaches further than the allowance on
/// purpose — the write check has to count what it would overwrite or evict — but
/// pricing a seller's whole history on every request is not a thing the answer does:
/// the ceiling is the same one a save refuses at, and what goes past it is the
/// newest, never a hole in the middle.
pub fn valued_collections(collections: &[Collection]) -> &[Collection] {
    &collections[..collections.len().min(MAX_COLLECTIONS)]
}

/// The document path of one list — what a transaction reads and writes it at.
fn doc_path(id: &str) -> String {
    format!("{COLLECTION}/{id}")
}

/// Why this save cannot be written, decided from the lists the transaction read.
/// The replaced document is not compared against itself: a rename keeps one list.
///
/// It refuses in the module's boxed [`Result`] rather than the transaction body's
/// unboxed one — a fallible function returning a wide `ApiError` by value is the
/// thing [`crate::error`] exists to avoid — and the body unboxes what it gets.
fn check_save(collections: &[Collection], existing: Option<&Document>, save: &Save) -> Result<()> {
    let replaced = existing.map(Document::id);
    for collection in collections {
        if replaced.as_deref() == Some(collection.id.as_str()) {
            continue;
        }
        if names_collide(&collection.name, &save.name) {
            return Err(name_taken_error());
        }
    }
    if existing.is_none() && collections.len() >= MAX_COLLECTIONS {
        return Err(limit_error());
    }
    Ok(())
}

/// The document a write commits, read back as a collection without another trip to
/// the store: the same [`doc_data`] bytes go to the store and into the answer, so a
/// committed save answers exactly what a re-read would — same timestamps, same
/// merged lines, same reader.
fn written_collection(
    id: &str,
    uid: &str,
    name: &str,
    items: &[Item],
    created_at_ms: i64,
    updated_at_ms: i64,
) -> Collection {
    let data = doc_data(uid, name, items, created_at_ms, updated_at_ms);
    let mut fields = Map::new();
    for (key, value) in &data.fields {
        if let FieldValue::Value(value) = value {
            fields.insert(key.clone(), value.to_json());
        }
    }
    collection_from_document(&Document {
        name: doc_path(id),
        create_time: None,
        update_time: None,
        fields: Some(fields),
    })
}

/// The lists of the transaction's read with this write applied in memory — a
/// replace in its place, a new list where the creation order puts it.
fn place_written(collections: &mut Vec<Collection>, written: Collection) {
    let id = written.id.clone();
    match collections.iter_mut().find(|slot| slot.id == id) {
        Some(slot) => *slot = written,
        None => {
            collections.push(written);
            sort_collections(collections);
        }
    }
}

/// The creation instant a **new** list is written with, out of the lists the
/// transaction read and the current instant: the current instant, or one millisecond
/// past the newest creation instant of those lists when that is the same or later.
///
/// Two lists that carry one instant are ordered by their document id alone, and the
/// last characters of an auto id are random, so two saves of one millisecond would come
/// back in either order. A list whose `created_at` is empty or reads as no instant is
/// left out of the newest, and the step past it saturates rather than overflows.
fn new_list_created_at(collections: &[Collection], now_ms: i64) -> i64 {
    let newest = collections
        .iter()
        .filter_map(|collection| parse_iso_millis(&collection.created_at))
        .max();
    match newest {
        Some(newest) => now_ms.max(newest.saturating_add(1)),
        None => now_ms,
    }
}

/// Write one collection and answer the seller's lists as they are *after* it, with
/// the id written. `id` replaces in place, keeping the creation time it was written
/// with.
///
/// A new list is stamped with the current instant, or with one millisecond past the
/// newest creation instant of the lists that same attempt read when the current instant
/// is not later than that newest, and its last change is that same instant: the order an
/// answer gives is the order the lists were saved in, and no list is older than its last
/// change. The stamp is worked out inside the closure from the lists that attempt read,
/// so a transaction the store aborted works it out again from what that attempt saw
/// rather than reusing an instant of one that never landed.
///
/// The reads (the list being replaced and every other list of this seller), the
/// checks (ownership, the name, the cap) and the write are **one transaction**, so
/// two saves that would each fit alone cannot both land: whichever commits second
/// sees the other's document or has its commit aborted for reading a collection that
/// moved, retries from the top, and is refused. A replace of a document someone
/// deleted in between is the same story — its read is inside the transaction, so the
/// retry finds nothing and answers the 404 rather than resurrecting the list.
///
/// Nothing is read again after the commit: the answer is the state the transaction
/// read, with this write applied to it in memory, so a store that fails one call
/// later cannot turn a write that did happen into an error the client would retry.
///
/// The two write forms are the two cases, not one form with a flag: a replace
/// `update`s and a create `create`s, so the commit itself carries the precondition
/// the read only checked — `exists` for the one, `!exists` for the other. A replace
/// then cannot write a list back from nothing even if the store had answered the
/// read differently from the commit.
pub async fn apply_save(
    firestore: &Firestore,
    uid: &str,
    save: &Save,
    now_ms: i64,
) -> Result<(Vec<Collection>, String)> {
    let firestore = firestore.clone();
    let uid = uid.to_string();
    let save = save.clone();
    firestore
        .run_transaction(move |transaction| {
            let uid = uid.clone();
            let save = save.clone();
            Box::pin(async move {
                let existing = match save.id.as_deref() {
                    None => None,
                    Some(id) => {
                        let reference = transaction.doc(&doc_path(id));
                        let document = transaction.get_doc(&reference).await?;
                        Some(
                            owned_document(document.as_ref(), &uid)
                                .cloned()
                                .ok_or_else(|| *missing_error())?,
                        )
                    }
                };
                let documents = transaction
                    .get_query(
                        &FirestoreQuery::collection(COLLECTION)
                            .where_eq("uid", uid.as_str())
                            .limit(READ_LIMIT),
                    )
                    .await?;
                let mut collections = sorted_collections(
                    owned_documents(&documents, &uid)
                        .into_iter()
                        .map(collection_from_document),
                );
                check_save(&collections, existing.as_ref(), &save).map_err(|error| *error)?;
                let (created_at_ms, updated_at_ms) = match existing.as_ref() {
                    // A replace keeps the creation instant it was stored with, and the
                    // instant now when that document carries none.
                    Some(document) => (
                        document.get_timestamp_millis("createdAt").unwrap_or(now_ms),
                        now_ms,
                    ),
                    None => {
                        let created_at_ms = new_list_created_at(&collections, now_ms);
                        (created_at_ms, created_at_ms)
                    }
                };
                let data = doc_data(&uid, &save.name, &save.items, created_at_ms, updated_at_ms);
                let id = match &existing {
                    Some(document) => {
                        let id = document.id();
                        let reference = transaction.doc(&doc_path(&id));
                        transaction.update(&reference, data)?;
                        id
                    }
                    None => {
                        let id = new_document_id();
                        let reference = transaction.doc(&doc_path(&id));
                        transaction.create(&reference, data)?;
                        id
                    }
                };
                place_written(
                    &mut collections,
                    written_collection(
                        &id,
                        &uid,
                        &save.name,
                        &save.items,
                        created_at_ms,
                        updated_at_ms,
                    ),
                );
                Ok((collections, id))
            })
        })
        .await
        .map_err(Box::new)
}

/// Delete one collection and answer the lists that remain. An id that is not this
/// seller's answers the same 404 as an id that never was, and the read that decides
/// it is inside the transaction: a list deleted after that read is not quietly
/// written back, the commit aborts and the retry answers 404.
pub async fn delete_collection(
    firestore: &Firestore,
    uid: &str,
    id: &str,
) -> Result<Vec<Collection>> {
    if !is_collection_id(id) {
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
                let documents = transaction
                    .get_query(
                        &FirestoreQuery::collection(COLLECTION)
                            .where_eq("uid", uid.as_str())
                            .limit(READ_LIMIT),
                    )
                    .await?;
                let mut collections = sorted_collections(
                    owned_documents(&documents, &uid)
                        .into_iter()
                        .map(collection_from_document),
                );
                transaction.delete(&reference);
                collections.retain(|collection| collection.id != id);
                Ok(collections)
            })
        })
        .await
        .map_err(Box::new)
}

// ---------------------------------------------------------------------------
// The backtest
// ---------------------------------------------------------------------------

/// Every item of every collection as one row list, each collection keeping its
/// range inside it. The handler resolves blueprints into the flat list once — that
/// is what a non-Pokémon card's own database is asked for, and one pass over all
/// the rows is what keeps the per-game caps and timeouts of the main series — and
/// the series and the answered prices read the ranges back out.
#[derive(Debug, Clone, Default)]
pub struct Rows {
    all: Vec<Json>,
    ranges: Vec<(String, usize, usize)>,
}

impl Rows {
    pub fn new(collections: &[Collection]) -> Self {
        let mut all: Vec<Json> = Vec::new();
        let mut ranges: Vec<(String, usize, usize)> = Vec::with_capacity(collections.len());
        for collection in collections {
            let start = all.len();
            for item in &collection.items {
                all.push(item.row());
            }
            ranges.push((collection.id.clone(), start, all.len() - start));
        }
        Self { all, ranges }
    }

    /// Every row, for the blueprint resolution and the sold query.
    pub fn rows(&self) -> &[Json] {
        &self.all
    }

    pub fn rows_mut(&mut self) -> &mut Vec<Json> {
        &mut self.all
    }

    /// `(collection id, its rows)` in the order the collections came in.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[Json])> {
        self.ranges
            .iter()
            .map(|(id, start, len)| (id.as_str(), &self.all[*start..*start + *len]))
    }

    /// The segment keys, in the same order.
    pub fn keys(&self) -> Vec<String> {
        self.ranges
            .iter()
            .map(|(id, _, _)| segment_key(id))
            .collect()
    }
}

/// Write a resolved blueprint onto a row. Empty is an answer too: a card of a game
/// whose catalog could not be read holds unpriced rather than borrowing a Pokémon
/// price off a colliding id.
pub fn set_blueprint(row: &mut Json, blueprint: &str) {
    if let Some(object) = row.as_object_mut() {
        object.insert("blueprint_id".into(), json!(blueprint));
    }
}

/// The day the series is drawn from: the earliest sold print of any slice of any
/// collection, never older than the window the dashboard draws, and `today` when
/// nothing has ever sold.
pub fn series_start(rows: &Rows, book: &Book, today: &str) -> String {
    let floor = add_utc_days(today, -(HISTORY_DAYS - 1));
    let mut start = today.to_string();
    for row in rows.rows() {
        let day = book
            .get(&sold_slice_key(row))
            .and_then(|points| points.first())
            .map(|point| point.day.as_str())
            .unwrap_or("");
        if !day.is_empty() {
            let day = day.max(floor.as_str());
            if day < start.as_str() {
                start = day.to_string();
            }
        }
    }
    start
}

/// What every collection held on `day`, out of holdings that are already keyed, as
/// one `segments` map, or nothing when no collection held anything.
///
/// A slice key is a fact about a row — its blueprint, condition, language, foil and
/// edition — never about a day, so it is built once per collection by
/// [`collection_holdings`] and this reads what that produced. A window of up to
/// [`HISTORY_DAYS`] days drawing the same keys again per day is the same work done
/// four hundred times over.
pub fn day_segments_on(
    holdings: &[(String, Vec<Holding>)],
    book: &Book,
    day: &str,
) -> Option<Json> {
    let mut segments = Map::new();
    for (id, held) in holdings {
        if let Some(value) = value_holdings_on(held, book, day) {
            segments.insert(
                segment_key(id),
                json!([
                    num(round2(value.cards_value_pkn)),
                    value.cards_priced,
                    value.cards_held,
                ]),
            );
        }
    }
    (!segments.is_empty()).then(|| json!({ "date": day, "segments": segments }))
}

/// Every collection's holdings, each group keyed once for the whole request.
pub fn collection_holdings(rows: &Rows) -> Vec<(String, Vec<Holding>)> {
    rows.iter()
        .map(|(id, item_rows)| (id.to_string(), holding_slices(item_rows)))
        .collect()
}

/// [`day_segments_on`] for rows, which keys them first: what one day of one list
/// costs, asked directly.
pub fn day_segments(rows: &Rows, book: &Book, day: &str) -> Option<Json> {
    day_segments_on(&collection_holdings(rows), book, day)
}

/// The daily series of every collection at once, from [`series_start`] to `today`.
///
/// Nothing of it is stored: a list changes the moment the seller edits it, and a
/// stored copy of a basket the seller deleted is a graph of nothing. A day no
/// collection appears in is left out, and an empty collection never enters
/// `segments` while keeping its def.
pub fn collection_days(rows: &Rows, book: &Book, today: &str) -> Vec<Json> {
    let holdings = collection_holdings(rows);
    let mut days = Vec::new();
    let mut day = series_start(rows, book, today);
    for _ in 0..=HISTORY_DAYS {
        if day.as_str() > today {
            break;
        }
        if let Some(entry) = day_segments_on(&holdings, book, &day) {
            days.push(entry);
        }
        let next = add_utc_days(&day, 1);
        if next.is_empty() || next.as_str() <= day.as_str() {
            break;
        }
        day = next;
    }
    days
}

/// The day the answer reports prices as of: the last day of the series, or `today`
/// when there is no series at all.
pub fn last_day(days: &[Json], today: &str) -> String {
    days.last()
        .and_then(|day| day.get("date"))
        .and_then(Json::as_str)
        .unwrap_or(today)
        .to_string()
}

fn iso_or_null(value: &str) -> Json {
    value
        .is_empty()
        .then_some(Json::Null)
        .unwrap_or(json!(value))
}

/// The `collections` array: what each list holds, each card with its price on
/// `day`.
pub fn collections_json(
    collections: &[Collection],
    rows: &Rows,
    book: &Book,
    day: &str,
) -> Vec<Json> {
    collections
        .iter()
        .zip(rows.iter())
        .map(|(collection, (_, item_rows))| {
            let items = collection
                .items
                .iter()
                .zip(item_rows.iter())
                .map(|(saved, row)| {
                    saved.to_priced_json(last_sold_for(row, book, day).map(|point| point.pkn))
                })
                .collect::<Vec<_>>();
            json!({
                "id": collection.id,
                "name": collection.name,
                "createdAt": iso_or_null(&collection.created_at),
                "updatedAt": iso_or_null(&collection.updated_at),
                "items": items,
            })
        })
        .collect()
}

/// The ordered list the client draws: one def per collection, in creation order,
/// whether or not any day carries it.
pub fn collection_defs(collections: &[Collection]) -> Vec<Json> {
    collections
        .iter()
        .map(|collection| {
            json!({
                "key": collection.key(),
                "group": GROUP,
                "label": collection.name,
            })
        })
        .collect()
}

/// What the client is held to, so its own form can bound the same numbers.
pub fn limits() -> Json {
    json!({
        "collections": MAX_COLLECTIONS,
        "items": MAX_ITEMS,
        "quantity": MAX_QUANTITY,
        "name": MAX_NAME_LEN,
    })
}

/// The whole answer body, keys in the order the contract lists them. `day` is what
/// each item's `pricePkn` is read as of — the last day of `days`.
pub fn answer_body(
    collections: &[Collection],
    rows: &Rows,
    book: &Book,
    days: &[Json],
    day: &str,
    saved: Option<&str>,
) -> Json {
    let mut body = Map::new();
    body.insert("priceBasis".into(), json!(PRICE_BASIS));
    body.insert("limits".into(), limits());
    if let Some(saved) = saved {
        body.insert("saved".into(), json!(saved));
    }
    body.insert(
        "collections".into(),
        json!(collections_json(collections, rows, book, day)),
    );
    body.insert("segmentDefs".into(), json!(collection_defs(collections)));
    body.insert("days".into(), json!(days));
    Json::Object(body)
}
