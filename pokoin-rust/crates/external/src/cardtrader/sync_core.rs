//! Pure CardTrader ↔ Pokoin inventory sync rules — native port of
//! `_cardtrader_inventory_sync_core.js`. No I/O in this module so every
//! invariant is unit-testable. Invariant: CardTrader inventory ⊆ Pokoin
//! inventory for a connected seller; incomplete/failed exports never
//! destroy linked stock.

use std::collections::{HashMap, HashSet};

use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::Deserializer as _;
use serde_json::{json, Value};

use crate::error::{clean_text, clean_text_value, f64_field, i64_field, truthy, ValueExt};

pub const POKEMON_GAME_ID: i64 = 5;
pub const SOURCE_IMPORT: &str = "cardtrader_seller_import";
pub const CT_PREFIX: &str = "ct:";
pub const PKN_USDT_PRICE: f64 = 0.005;
/// Sale evidence window for products that left the export between reconciles.
pub const SALE_EVIDENCE_DAYS: i64 = 30;

pub fn marketplace_game_by_cardtrader_id(game_id: i64) -> &'static str {
    match game_id {
        1 => "magic",
        4 => "yugioh",
        5 => "pokemon",
        6 => "flesh_and_blood",
        8 => "digimon",
        9 => "dragon_ball_super",
        10 => "vanguard",
        15 => "one_piece",
        18 => "lorcana",
        20 => "star_wars",
        21 => "union_arena",
        22 => "riftbound",
        23 => "gundam",
        24 => "sorcery",
        26 => "palworld",
        27 => "cyberpunk",
        _ => "",
    }
}

pub fn ct_condition_to_pokoin(raw: &str) -> &'static str {
    match raw.trim().to_lowercase().as_str() {
        "mint" | "near mint" | "nm" => "NM",
        "slightly played" | "sp" | "lp" => "SP",
        "lightly played" | "moderately played" | "mp" => "MP",
        "played" | "heavily played" | "hp" | "pl" => "PL",
        "poor" | "po" => "Poor",
        _ => "NM",
    }
}

pub fn ct_language_to_pokoin(raw: &str) -> &'static str {
    match raw.trim().to_lowercase().as_str() {
        "en" => "EN",
        "it" => "IT",
        "de" => "DE",
        "fr" => "FR",
        "es" => "ES",
        "pt" => "PT",
        "jp" | "ja" => "JP",
        "kr" | "ko" => "KO",
        "zh" | "zh-cn" => "ZH",
        "zh-tw" | "zht" => "ZHT",
        "ru" => "RU",
        "nl" => "NL",
        "pl" => "PL",
        "id" => "ID",
        "th" => "TH",
        "vi" => "VI",
        _ => "EN",
    }
}

pub fn empty_summary() -> Value {
    json!({
        "inventory": 0,
        "supportedInventory": 0,
        "pokemonInventory": 0,
        "alreadyLinked": 0,
        "consolidating": 0,
        "matchedExisting": 0,
        "imported": 0,
        "updated": 0,
        "removed": 0,
        "unresolved": 0,
        "skippedNonPokemon": 0,
        "errors": 0,
        "unresolvedItems": [],
        "errorItems": [],
        "ghostOffSale": 0,
        "ghostsDestroyed": 0,
        "ghostDestroyFailed": 0,
        "ghostOffSaleItems": [],
        "awaitingDecision": 0,
        "keptCtOnly": 0,
        "removedFromCt": 0,
        "pokoNotified": 0,
    })
}

fn properties_of(product: &Value) -> &Value {
    product
        .get("properties_hash")
        .filter(|v| v.is_object())
        .or_else(|| product.get("properties").filter(|v| v.is_object()))
        .unwrap_or(&Value::Null)
}

/// `eurPriceFromProduct` — EUR number, price_cents object (EUR first), cents.
pub fn eur_price_from_product(product: &Value) -> Option<f64> {
    if let Some(price) = f64_field(product, &["price"]) {
        return Some(price);
    }
    if let Some(cents) = product.get("price_cents") {
        if let Some(map) = cents.as_object() {
            let eur = map.get("EUR").or_else(|| map.get("eur"));
            if let Some(eur) = eur.and_then(Value::as_f64) {
                return Some(eur / 100.0);
            }
            let first = map.values().find_map(Value::as_f64);
            if let Some(first) = first {
                return Some(first / 100.0);
            }
        }
        if let Some(cents) = cents.as_f64() {
            return Some(cents / 100.0);
        }
    }
    None
}

pub fn pkn_from_product(product: &Value) -> Option<f64> {
    let eur = eur_price_from_product(product)?;
    if eur <= 0.0 {
        return None;
    }
    Some((eur / PKN_USDT_PRICE * 100.0).round() / 100.0)
}

/// CT blueprint id → Pokoin public card_id (ct_id × 2).
pub fn public_card_id_from_blueprint(blueprint_id: &str) -> Option<String> {
    let raw = clean_text(Some(blueprint_id), 80);
    if raw.is_empty() || !raw.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let value: u128 = raw.parse().ok()?;
    if value == 0 || value > u64::MAX as u128 {
        return None;
    }
    Some((value * 2).to_string())
}

/// A CardTrader product id as the export must carry it: a positive integer.
/// Anything else (`""` from an unread id, `"12.0"`, `"abc"`) means the export
/// row was not understood and must never count as "present" or "absent".
pub fn is_ct_product_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_digit())
}

pub fn ct_source_listing_id(product_id: &str) -> String {
    let id = clean_text(Some(product_id), 80);
    if id.is_empty() {
        String::new()
    } else {
        format!("{CT_PREFIX}{id}")
    }
}

pub fn parse_ct_product_id(source_listing_id: &str) -> String {
    let raw = clean_text(Some(source_listing_id), 160).to_lowercase();
    for prefix in ["ct:", "cardtrader:"] {
        if let Some(rest) = raw.strip_prefix(prefix) {
            if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                return rest.to_string();
            }
        }
    }
    String::new()
}

/// `pokoin:<uuid>` user_data_field → listing id.
pub fn parse_pokoin_listing_id(user_data_field: &str) -> String {
    let raw = clean_text(Some(user_data_field), 160);
    if let Some(rest) = raw.strip_prefix("pokoin:") {
        if rest.len() == 36 {
            let ok = rest.chars().enumerate().all(|(index, c)| {
                if matches!(index, 8 | 13 | 18 | 23) {
                    c == '-'
                } else {
                    c.is_ascii_hexdigit()
                }
            });
            if ok {
                return rest.to_lowercase();
            }
        }
    }
    String::new()
}

/// Safe storage location extracted from a CardTrader product's `user_data_field`.
/// Rejects empty strings, Pokoin's own `pokoin:<uuid>` back-link, and purely
/// numeric IDs (which Power Tools writes as `ptProduct._id`, e.g. `"5076892"`).
pub fn location_from_user_data_field(raw: &str) -> Option<String> {
    let text = clean_text(Some(raw), 120);
    if text.is_empty() {
        return None;
    }
    if text.to_ascii_lowercase().starts_with("pokoin:") {
        return None;
    }
    if text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let formatted = crate::powertools::format_unambiguous_pt_location(&text);
    (!formatted.is_empty()).then_some(formatted)
}

/// The normalized product the reconcile works with (`normalizeProduct`).
/// It holds only what Pokoin reads, never the export row: a 12,523-product
/// export kept as JSON took the job from 25 MB to 1.77 GB (Pi, 2026-10-10).
#[derive(Clone, Debug)]
pub struct NormalizedProduct {
    pub id: String,
    pub blueprint_id: String,
    pub game_id: Option<i64>,
    pub quantity: i64,
    pub name: String,
    pub condition: &'static str,
    /// CardTrader's own condition word as the export row sent it (`""` when the
    /// row carries none): what the product says on CardTrader today.
    pub ct_condition: String,
    pub language: &'static str,
    pub reverse: bool,
    pub first_edition: bool,
    pub signed: bool,
    pub altered: bool,
    pub graded: bool,
    pub price_pkn: Option<f64>,
    pub user_data_field: String,
    pub description: String,
    /// Properties name a Pokémon facet (pokemon_language / pokemon_reverse).
    pub pokemon_properties: bool,
    /// Property collector_number / pokemon_number (Power Tools matching).
    pub collector_number: String,
    /// expansion.name_en / expansion_name (Power Tools set hint).
    pub expansion_name: String,
    /// CardTrader's own properties as sent, keys sorted (`{"condition":
    /// "Mint", …}`): two products with the same value are the same thing on
    /// CardTrader, whatever Pokoin maps them to (Mint and Near Mint are both NM).
    pub properties_key: String,
}

pub fn normalize_product(product: &Value) -> NormalizedProduct {
    let props = properties_of(product);
    // CardTrader sends ids as JSON numbers: Node read them with String(value).
    let id = crate::error::clean_text_value(product.get("id").unwrap_or(&Value::Null), 80);
    let blueprint_id = crate::error::clean_text_value(
        product
            .get("blueprint_id")
            .or_else(|| product.get("blueprintId"))
            .unwrap_or(&Value::Null),
        80,
    );
    let game_id = i64_field(product, &["game_id", "gameId"]);
    let quantity = i64_field(product, &["quantity", "qty"]).unwrap_or(0).max(0);
    let name = clean_text(
        product
            .get("name_en")
            .and_then(Value::as_str)
            .or_else(|| product.get("name").and_then(Value::as_str))
            .or_else(|| product.pointer("/blueprint/name").and_then(Value::as_str)),
        240,
    );
    let condition_raw = props
        .get("condition")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let condition = ct_condition_to_pokoin(condition_raw);
    // Every game names its own facets (`riftbound_language`, `lorcana_foil`,
    // `fow_first_edition`, …); reading only Pokémon's and Magic's made every
    // other game's copy English and non-foil, so a pushed French foil
    // Riftbound card never matched its own product.
    let game_property = |suffix: &str| {
        props.as_object().and_then(|map| {
            map.iter()
                .find(|(name, _)| name.ends_with(suffix))
                .map(|(_, value)| value)
        })
    };
    let language_raw = props
        .get("pokemon_language")
        .or_else(|| props.get("mtg_language"))
        .or_else(|| props.get("language"))
        .or_else(|| game_property("_language"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let language = ct_language_to_pokoin(language_raw);
    let boolean =
        |value: &Value| matches!(value, Value::Bool(true)) || value.as_str() == Some("true");
    let reverse = props.get("pokemon_reverse").map(truthy).unwrap_or(false)
        || props.get("mtg_foil").map(truthy).unwrap_or(false)
        || props.get("foil").map(truthy).unwrap_or(false)
        || game_property("_foil").is_some_and(boolean);
    let first_edition = props
        .get("pokemon_first_edition")
        .map(truthy)
        .unwrap_or(false)
        || props.get("first_edition").map(truthy).unwrap_or(false)
        || game_property("_first_edition").is_some_and(boolean);
    let graded = product.get("graded").map(truthy).unwrap_or(false);
    NormalizedProduct {
        id,
        blueprint_id,
        game_id,
        quantity,
        name,
        condition,
        ct_condition: clean_text(Some(condition_raw), 40),
        language,
        reverse,
        first_edition,
        signed: props.get("signed").map(truthy).unwrap_or(false),
        altered: props.get("altered").map(truthy).unwrap_or(false),
        graded,
        price_pkn: pkn_from_product(product),
        user_data_field: clean_text(
            product
                .get("user_data_field")
                .or_else(|| product.get("userDataField"))
                .and_then(Value::as_str),
            160,
        ),
        description: clean_text(product.get("description").and_then(Value::as_str), 500),
        pokemon_properties: props.get("pokemon_language").is_some()
            || props.get("pokemon_reverse").is_some(),
        collector_number: clean_text(
            props
                .get("collector_number")
                .or_else(|| props.get("pokemon_number"))
                .and_then(Value::as_str),
            40,
        ),
        expansion_name: product
            .pointer("/expansion/name_en")
            .or_else(|| product.get("expansion_name"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        properties_key: props
            .as_object()
            .map(|map| {
                serde_json::to_string(&map.iter().collect::<std::collections::BTreeMap<_, _>>())
                    .unwrap_or_default()
            })
            .unwrap_or_default(),
    }
}

pub fn is_pokemon_product(product: &NormalizedProduct) -> bool {
    match product.game_id {
        None => product.pokemon_properties || !product.blueprint_id.is_empty(),
        Some(id) => id == POKEMON_GAME_ID,
    }
}

/// Top-level keys of a `/products/export` row that Pokoin reads
/// (`normalize_product`, the dry-run sample). Any other key is skipped while
/// the body is parsed, never built as JSON.
pub const EXPORT_ROW_KEYS: &[&str] = &[
    "id",
    "blueprint_id",
    "blueprintId",
    "game_id",
    "gameId",
    "quantity",
    "qty",
    "name_en",
    "name",
    "blueprint",
    "properties_hash",
    "properties",
    "graded",
    "price",
    "price_cents",
    "priceCents",
    "user_data_field",
    "userDataField",
    "description",
    "expansion",
    "expansion_name",
    "state",
];

/// Export rows kept as slim JSON for the dry-run sample.
pub const EXPORT_SAMPLE_ROWS: usize = 10;

/// A `/products/export` read row by row (`fetchProductsExport`).
#[derive(Debug, Default)]
pub struct ProductsExport {
    /// Rows whose id is a CardTrader product id, normalized.
    pub products: Vec<NormalizedProduct>,
    /// Rows whose id was not understood. Such an export cannot say which
    /// products are absent, so it never allows a destructive step.
    pub unparsed_rows: usize,
    /// The first rows, cut to [`EXPORT_ROW_KEYS`].
    pub sample: Vec<Value>,
}

impl ProductsExport {
    /// Every row of the export, parsed or not.
    pub fn rows(&self) -> usize {
        self.products.len() + self.unparsed_rows
    }

    /// An export already held as JSON rows (tests, fixtures).
    pub fn from_rows(rows: &[Value]) -> Self {
        let mut export = Self::default();
        for row in rows {
            export.push(slim_export_row(row));
        }
        export
    }

    /// Parse a JSON array one row at a time; only one row is ever held as
    /// JSON. Errs when the body is not exactly one JSON array.
    pub fn from_reader(reader: impl std::io::Read) -> serde_json::Result<Self> {
        let mut deserializer = serde_json::Deserializer::from_reader(reader);
        let export = (&mut deserializer).deserialize_seq(ExportVisitor)?;
        deserializer.end()?;
        Ok(export)
    }

    fn push(&mut self, row: Value) {
        if self.sample.len() < EXPORT_SAMPLE_ROWS {
            self.sample.push(row.clone());
        }
        let product = normalize_product(&row);
        if is_ct_product_id(&product.id) {
            self.products.push(product);
        } else {
            self.unparsed_rows += 1;
        }
    }
}

/// An export row cut to [`EXPORT_ROW_KEYS`]; a row that is not an object
/// has no readable id and becomes `null`.
pub fn slim_export_row(row: &Value) -> Value {
    match row.as_object() {
        Some(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| EXPORT_ROW_KEYS.contains(&key.as_str()))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        ),
        None => Value::Null,
    }
}

struct ExportVisitor;

impl<'de> Visitor<'de> for ExportVisitor {
    type Value = ProductsExport;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("an array of CardTrader products")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut rows: A) -> Result<ProductsExport, A::Error> {
        let mut export = ProductsExport::default();
        while let Some(row) = rows.next_element_seed(ExportRowSeed)? {
            export.push(row);
        }
        Ok(export)
    }
}

/// One export row as [`slim_export_row`] would cut it, built straight from
/// the parser.
struct ExportRowSeed;

impl<'de> DeserializeSeed<'de> for ExportRowSeed {
    type Value = Value;

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(ExportRowSeed)
    }
}

impl<'de> Visitor<'de> for ExportRowSeed {
    type Value = Value;

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("a CardTrader product")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut fields: A) -> Result<Value, A::Error> {
        let mut row = serde_json::Map::new();
        while let Some(ExportRowKey(key)) = fields.next_key()? {
            match key {
                Some(key) => {
                    row.insert(key.to_string(), fields.next_value()?);
                }
                None => {
                    fields.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(Value::Object(row))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Value, A::Error> {
        while items.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Value::Null)
    }

    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_i64<E: serde::de::Error>(self, _: i64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_u64<E: serde::de::Error>(self, _: u64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_unit<E: serde::de::Error>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
}

/// A row key: its [`EXPORT_ROW_KEYS`] entry, or `None` to skip the value.
struct ExportRowKey(Option<&'static str>);

impl<'de> serde::Deserialize<'de> for ExportRowKey {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyVisitor;
        impl Visitor<'_> for KeyVisitor {
            type Value = ExportRowKey;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a product field name")
            }

            fn visit_str<E: serde::de::Error>(self, key: &str) -> Result<ExportRowKey, E> {
                Ok(ExportRowKey(
                    EXPORT_ROW_KEYS.iter().copied().find(|known| *known == key),
                ))
            }
        }
        deserializer.deserialize_str(KeyVisitor)
    }
}

pub fn marketplace_game_for_product(product: &NormalizedProduct) -> &'static str {
    match product.game_id {
        None => {
            if is_pokemon_product(product) {
                "pokemon"
            } else {
                ""
            }
        }
        Some(id) => marketplace_game_by_cardtrader_id(id),
    }
}

/// `facetKey` — card + condition + language + boolean facet columns.
#[allow(clippy::too_many_arguments)]
pub fn facet_key(
    card_id: &str,
    condition: &str,
    language: &str,
    reverse: bool,
    first_edition: bool,
    signed: bool,
    altered: bool,
    graded: bool,
) -> String {
    [
        clean_text(Some(card_id), 80),
        if condition.trim().is_empty() {
            "NM".to_string()
        } else {
            clean_text(Some(condition), 20).to_uppercase()
        },
        if language.trim().is_empty() {
            "EN".to_string()
        } else {
            clean_text(Some(language), 10).to_uppercase()
        },
        (if reverse { "1" } else { "0" }).to_string(),
        (if first_edition { "1" } else { "0" }).to_string(),
        (if signed { "1" } else { "0" }).to_string(),
        (if altered { "1" } else { "0" }).to_string(),
        (if graded { "1" } else { "0" }).to_string(),
    ]
    .join("|")
}

pub fn is_ct_linked_source(source_listing_id: &str) -> bool {
    clean_text(Some(source_listing_id), 160).starts_with(CT_PREFIX)
}

/// One seller listing row as the planner sees it (a
/// `marketplace_user_listings` row in JS-object form).
#[derive(Clone, Debug, PartialEq)]
pub struct ListingRow {
    pub id: String,
    pub card_id: String,
    pub quantity_available: i64,
    pub status: String,
    pub source_listing_id: String,
    /// created_at as unix ms (the sale-evidence lower bound).
    pub created_ms: Option<i64>,
}

pub fn listing_row(value: &Value) -> ListingRow {
    ListingRow {
        id: clean_text_value(value.get("id").unwrap_or(&Value::Null), 80),
        card_id: clean_text_value(value.get("card_id").unwrap_or(&Value::Null), 80),
        quantity_available: i64_field(value, &["quantity_available"]).unwrap_or(0),
        status: clean_text_value(value.get("status").unwrap_or(&Value::Null), 40),
        source_listing_id: clean_text_value(
            value.get("source_listing_id").unwrap_or(&Value::Null),
            160,
        ),
        created_ms: value
            .get("created_at")
            .and_then(Value::as_str)
            .and_then(crate::time_util::ms_from_iso),
    }
}

/// A linked listing an earlier complete run already settled as gone from
/// CardTrader: sold out at zero, its product link already marked missing.
/// Removing it again changes nothing, yet it re-fetched up to 5,000 CardTrader
/// orders and rewrote every such row on every run (2026-10-10: 400 rows).
pub fn settled_absent(
    listing: &ListingRow,
    product_id: &str,
    link_missing: &HashMap<String, bool>,
) -> bool {
    listing.status == "sold_out"
        && listing.quantity_available <= 0
        && link_missing.get(product_id) == Some(&true)
}

/// `destructiveReconcileGate`.
pub fn destructive_reconcile_gate(
    complete: bool,
    export_ok: bool,
    products_array: bool,
) -> (bool, &'static str) {
    if !export_ok {
        return (false, "export_failed");
    }
    if !complete {
        return (false, "incomplete_snapshot");
    }
    if !products_array {
        return (false, "invalid_products");
    }
    (true, "complete_ok")
}

/// How one CT product attaches given existing seller listings (`resolveProductAttachment`).
#[derive(Clone, Debug, PartialEq)]
pub enum Attachment {
    AlreadyLinked {
        listing: ListingRow,
    },
    LinkExisting {
        listing: ListingRow,
        facet_key: Option<String>,
    },
    Unresolved {
        reason: &'static str,
        candidates: usize,
    },
    Import,
}

pub struct AttachmentIndex {
    /// One row per linked product: its oldest member, carrying the copies of
    /// every member (several identical listings share one product,
    /// cardtrader::group).
    pub by_source_id: HashMap<String, ListingRow>,
    /// Every member listing of each linked product.
    pub members: HashMap<String, Vec<ListingRow>>,
    pub by_listing_id: HashMap<String, ListingRow>,
    pub unlinked_by_facet: HashMap<String, Vec<ListingRow>>,
}

impl AttachmentIndex {
    pub fn build(listings: &[ListingRow]) -> Self {
        let mut members: HashMap<String, Vec<ListingRow>> = HashMap::new();
        let mut by_listing_id = HashMap::new();
        let mut unlinked_by_facet: HashMap<String, Vec<ListingRow>> = HashMap::new();
        for row in listings {
            let row = row.clone();
            by_listing_id.insert(row.id.clone(), row.clone());
            if is_ct_linked_source(&row.source_listing_id) {
                members
                    .entry(row.source_listing_id.clone())
                    .or_default()
                    .push(row);
            } else if row.status == "active" || row.status == "paused" || row.status.is_empty() {
                let facet = listing_facet(&row);
                unlinked_by_facet.entry(facet).or_default().push(row);
            }
        }
        let by_source_id = members
            .iter()
            .map(|(source, rows)| (source.clone(), group_row(rows)))
            .collect();
        Self {
            by_source_id,
            members,
            by_listing_id,
            unlinked_by_facet,
        }
    }
}

/// A product's members as one row: the oldest member, the copies of all, and
/// `sold_out` only when every member is.
fn group_row(rows: &[ListingRow]) -> ListingRow {
    let mut oldest = rows
        .iter()
        .min_by(|a, b| {
            a.created_ms
                .unwrap_or(i64::MAX)
                .cmp(&b.created_ms.unwrap_or(i64::MAX))
                .then(a.id.cmp(&b.id))
        })
        .cloned()
        .unwrap_or_else(|| rows[0].clone());
    if rows.len() > 1 {
        oldest.quantity_available = rows.iter().map(|row| row.quantity_available.max(0)).sum();
        if let Some(live) = rows
            .iter()
            .find(|row| row.status == "active")
            .or_else(|| rows.iter().find(|row| row.status == "paused"))
        {
            oldest.status = live.status.clone();
        }
    }
    oldest
}

fn members_of(rows: &[ListingRow], primary: &str) -> Vec<crate::cardtrader::group::Member> {
    rows.iter()
        .map(|row| crate::cardtrader::group::Member {
            id: row.id.clone(),
            quantity: row.quantity_available,
            primary: row.id == primary,
            created_ms: row.created_ms.unwrap_or(0),
        })
        .collect()
}

fn listing_facet(row: &ListingRow) -> String {
    facet_key(&row.card_id, "", "", false, false, false, false, false)
}

fn row_bool(value: &Value, key: &str) -> bool {
    match value.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "t",
        _ => false,
    }
}

/// facet key computed from a full listing JS row (uses stored facet columns).
pub fn facet_key_of_row(row: &Value) -> String {
    facet_key(
        &clean_text_value(
            row.get("card_id")
                .or_else(|| row.get("cardId"))
                .unwrap_or(&Value::Null),
            80,
        ),
        &clean_text_value(row.get("condition").unwrap_or(&Value::Null), 20),
        &clean_text_value(row.get("language").unwrap_or(&Value::Null), 10),
        // The finish its CardTrader product carries (foil_state included).
        crate::cardtrader::push::push_foil(row) || row_bool(row, "reverse"),
        row_bool(row, "first_edition") || row_bool(row, "firstEdition"),
        row_bool(row, "signed"),
        row_bool(row, "altered"),
        row_bool(row, "graded"),
    )
}

pub fn resolve_product_attachment(
    product: &NormalizedProduct,
    index: &mut AttachmentIndex,
) -> Attachment {
    let source_id = ct_source_listing_id(&product.id);
    let card_id = public_card_id_from_blueprint(&product.blueprint_id);

    if let Some(listing) = index.by_source_id.get(&source_id).cloned() {
        return Attachment::AlreadyLinked { listing };
    }

    let pokoin_id = parse_pokoin_listing_id(&product.user_data_field);
    if !pokoin_id.is_empty() {
        if let Some(listing) = index.by_listing_id.get(&pokoin_id).cloned() {
            // A listing sells one CardTrader product; re-linking it here made one plan link
            // and remove it, or flip the link every run; see specs/logika/ReconcilePlan.sc.
            let linked_ct_id = parse_ct_product_id(&listing.source_listing_id);
            if !linked_ct_id.is_empty() && linked_ct_id != product.id {
                return Attachment::Unresolved {
                    reason: "listing_linked_elsewhere",
                    candidates: 0,
                };
            }
            return Attachment::LinkExisting {
                listing,
                facet_key: None,
            };
        }
    }

    if let Some(ref card_id) = card_id {
        let facet = facet_key(
            card_id,
            product.condition,
            product.language,
            product.reverse,
            product.first_edition,
            product.signed,
            product.altered,
            product.graded,
        );
        let candidates = index
            .unlinked_by_facet
            .get(&facet)
            .cloned()
            .unwrap_or_default();
        if candidates.len() == 1 {
            return Attachment::LinkExisting {
                listing: candidates[0].clone(),
                facet_key: Some(facet),
            };
        }
        if candidates.len() > 1 {
            return Attachment::Unresolved {
                reason: "ambiguous_facet_match",
                candidates: candidates.len(),
            };
        }
    }

    if card_id.is_none() {
        return Attachment::Unresolved {
            reason: "unmapped_blueprint",
            candidates: 0,
        };
    }

    Attachment::Import
}

/// Planned action for one reconcile pass (`planInventoryReconcile`).
#[derive(Clone, Debug)]
pub enum PlannedAction {
    Noop {
        product_id: String,
        listing_id: String,
    },
    UpdateQty {
        product_id: String,
        listing_id: String,
        quantity: i64,
    },
    /// CardTrader's quantity of a product several listings share, spread over
    /// them (`group::distribute`): (listing id, its new quantity).
    UpdateGroupQty {
        product_id: String,
        primary_id: String,
        changes: Vec<(String, i64)>,
    },
    Link {
        product_id: String,
        listing_id: String,
    },
    Import {
        product_id: String,
        card_id: String,
        listing_id: String,
    },
    Remove {
        product_id: String,
        listing_id: String,
        source_id: String,
    },
    Unresolved {
        product_id: String,
        reason: &'static str,
    },
}

pub struct ReconcilePlan {
    pub allow_destructive: bool,
    pub gate_reason: &'static str,
    pub summary: Value,
    pub actions: Vec<PlannedAction>,
    pub pokoin_only_ids: Vec<String>,
}

/// `link_missing`: CardTrader product id → its product link's
/// `missing_from_ct`, for [`settled_absent`].
pub fn plan_inventory_reconcile(
    export: &ProductsExport,
    listings: &[ListingRow],
    link_missing: &HashMap<String, bool>,
    export_complete: bool,
    export_ok: bool,
) -> ReconcilePlan {
    plan_inventory_reconcile_with(
        export,
        listings,
        link_missing,
        Some(&HashSet::new()),
        export_complete,
        export_ok,
    )
}

/// [`plan_inventory_reconcile`], leaving the quantity of the products in
/// `consolidating` alone (an open `job cardtrader-group-products` group:
/// its members already hold copies CardTrader gets back only at the end).
/// `None`: the open groups could not be read, so no product several listings
/// share has its quantity touched this run (fail closed); a product of one
/// listing still syncs.
pub fn plan_inventory_reconcile_with(
    export: &ProductsExport,
    listings: &[ListingRow],
    link_missing: &HashMap<String, bool>,
    consolidating: Option<&HashSet<String>>,
    export_complete: bool,
    export_ok: bool,
) -> ReconcilePlan {
    let (allow_destructive, gate_reason) =
        destructive_reconcile_gate(export_complete, export_ok, true);
    let mut summary = empty_summary();
    summary["inventory"] = json!(export.products.len());

    let mut index = AttachmentIndex::build(listings);
    // Listings linked before this run: the mass-removal guard's denominator.
    // Planned imports and links must not dilute it (specs/tla/ct-reconcile),
    // and neither may rows already settled as sold out.
    let linked_before = index
        .members
        .iter()
        .flat_map(|(source_id, rows)| rows.iter().map(move |row| (source_id, row)))
        .filter(|(source_id, row)| {
            !settled_absent(row, &parse_ct_product_id(source_id), link_missing)
        })
        .count();
    let mut pokoin_only_ids: HashSet<String> = HashSet::new();
    for row in listings {
        if !is_ct_linked_source(&row.source_listing_id) {
            pokoin_only_ids.insert(row.id.clone());
        }
    }

    let mut actions = Vec::new();
    let mut seen_product_ids: HashSet<String> = HashSet::new();
    let unparsed_rows = export.unparsed_rows;

    for product in &export.products {
        // Present in the export, whatever its game: a skipped product is not
        // a vanished one, so its linked listing must never be removed.
        seen_product_ids.insert(product.id.clone());
        let game = marketplace_game_for_product(product);
        if game.is_empty() {
            summary["skippedNonPokemon"].incr(1);
            continue;
        }
        summary["supportedInventory"].incr(1);
        if game == "pokemon" {
            summary["pokemonInventory"].incr(1);
        }
        let source_id = ct_source_listing_id(&product.id);
        let decision = resolve_product_attachment(product, &mut index);
        match decision {
            Attachment::Unresolved { reason, candidates } => {
                summary["unresolved"].incr(1);
                let mut item = json!({ "ctProductId": product.id, "reason": reason });
                if candidates > 0 {
                    item["candidates"] = json!(candidates);
                }
                summary["unresolvedItems"]
                    .as_array_mut()
                    .unwrap()
                    .push(item);
                actions.push(PlannedAction::Unresolved {
                    product_id: product.id.clone(),
                    reason,
                });
            }
            Attachment::AlreadyLinked { listing } => {
                summary["alreadyLinked"].incr(1);
                let group = index.members.get(&source_id).filter(|rows| rows.len() > 1);
                let held = match consolidating {
                    Some(open) => open.contains(&product.id),
                    None => group.is_some(),
                };
                if held {
                    summary["consolidating"].incr(1);
                    actions.push(PlannedAction::Noop {
                        product_id: product.id.clone(),
                        listing_id: listing.id.clone(),
                    });
                } else if let Some(rows) = group {
                    let primary = parse_pokoin_listing_id(&product.user_data_field);
                    let changes = crate::cardtrader::group::distribute(
                        &members_of(rows, &primary),
                        product.quantity,
                    );
                    if changes.is_empty() {
                        actions.push(PlannedAction::Noop {
                            product_id: product.id.clone(),
                            listing_id: listing.id.clone(),
                        });
                    } else {
                        summary["updated"].incr(1);
                        actions.push(PlannedAction::UpdateGroupQty {
                            product_id: product.id.clone(),
                            primary_id: if rows.iter().any(|row| row.id == primary) {
                                primary
                            } else {
                                listing.id.clone()
                            },
                            changes,
                        });
                    }
                } else if listing.quantity_available != product.quantity {
                    summary["updated"].incr(1);
                    actions.push(PlannedAction::UpdateQty {
                        product_id: product.id.clone(),
                        listing_id: listing.id.clone(),
                        quantity: product.quantity,
                    });
                } else {
                    actions.push(PlannedAction::Noop {
                        product_id: product.id.clone(),
                        listing_id: listing.id.clone(),
                    });
                }
            }
            Attachment::LinkExisting { listing, facet_key } => {
                summary["matchedExisting"].incr(1);
                if let Some(facet) = facet_key {
                    index.unlinked_by_facet.insert(facet, Vec::new());
                }
                index
                    .by_source_id
                    .insert(source_id.clone(), listing.clone());
                index
                    .members
                    .insert(source_id.clone(), vec![listing.clone()]);
                if let Some(entry) = index.by_listing_id.get_mut(&listing.id) {
                    entry.source_listing_id = source_id.clone();
                }
                pokoin_only_ids.remove(&listing.id);
                actions.push(PlannedAction::Link {
                    product_id: product.id.clone(),
                    listing_id: listing.id.clone(),
                });
            }
            Attachment::Import => {
                summary["imported"].incr(1);
                let card_id =
                    public_card_id_from_blueprint(&product.blueprint_id).unwrap_or_default();
                let synthetic = format!("import:{}", product.id);
                index.by_source_id.insert(
                    source_id.clone(),
                    ListingRow {
                        id: synthetic.clone(),
                        card_id: String::new(),
                        quantity_available: 0,
                        status: String::new(),
                        source_listing_id: source_id.clone(),
                        created_ms: None,
                    },
                );
                actions.push(PlannedAction::Import {
                    product_id: product.id.clone(),
                    card_id,
                    listing_id: synthetic,
                });
            }
        }
    }

    // Safety beyond Node: an export with any row whose id was not understood
    // cannot say which products are absent, so nothing may be removed
    // because of it (2026-10-09: numeric ids read as "" removed 12,918).
    let mut allow_destructive = allow_destructive;
    let mut gate_reason = gate_reason;
    if unparsed_rows > 0 {
        allow_destructive = false;
        gate_reason = "unparsed_export";
        summary["unparsedRows"] = json!(unparsed_rows);
    }
    if allow_destructive {
        // Every member of a vanished product is removed, not only one.
        let mut linked: Vec<(String, ListingRow)> = index
            .by_source_id
            .iter()
            .flat_map(|(source_id, row)| match index.members.get(source_id) {
                Some(rows) if !rows.is_empty() => rows
                    .iter()
                    .map(|member| (source_id.clone(), member.clone()))
                    .collect::<Vec<_>>(),
                _ => vec![(source_id.clone(), row.clone())],
            })
            .collect();
        linked.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
        for (source_id, listing) in linked {
            let product_id = parse_ct_product_id(&source_id);
            if product_id.is_empty() || seen_product_ids.contains(&product_id) {
                continue;
            }
            if !is_ct_linked_source(if listing.source_listing_id.is_empty() {
                &source_id
            } else {
                &listing.source_listing_id
            }) {
                continue;
            }
            if settled_absent(&listing, &product_id, link_missing) {
                continue;
            }
            summary["removed"].incr(1);
            actions.push(PlannedAction::Remove {
                product_id,
                listing_id: listing.id.clone(),
                source_id,
            });
        }
    }

    // Safety beyond Node: one run never removes most of a seller's linked
    // listings. A real mass delisting needs a second look, not a timer.
    let removals = actions
        .iter()
        .filter(|a| matches!(a, PlannedAction::Remove { .. }))
        .count();
    let linked_total = linked_before;
    if removals > MASS_REMOVAL_MIN && removals * 2 > linked_total {
        tracing::error!(
            removals,
            linked_total,
            "cardtrader reconcile mass removal blocked"
        );
        actions.retain(|a| !matches!(a, PlannedAction::Remove { .. }));
        summary["removed"] = json!(0);
        summary["massRemovalBlocked"] = json!(removals);
        allow_destructive = false;
        gate_reason = "mass_removal_guard";
    }

    ReconcilePlan {
        allow_destructive,
        gate_reason,
        summary,
        actions,
        pokoin_only_ids: pokoin_only_ids.into_iter().collect(),
    }
}

/// Above this many removals in one run, removing more than half of a seller's
/// linked listings is refused (`mass_removal_guard`).
pub const MASS_REMOVAL_MIN: usize = 100;

/// Order states that are not a completed sale.
pub fn order_is_sale(order: &Value) -> bool {
    let state = clean_text(order.get("state").and_then(Value::as_str), 40).to_lowercase();
    !matches!(
        state.as_str(),
        "pending" | "canceled" | "cancelled" | "request_for_cancel_accepted"
    )
}

/// Order keys sale evidence and sale records read.
const SALE_ORDER_KEYS: &[&str] = &["id", "code", "state", "order_items"];
/// Order item keys sale evidence and sale records read.
const SALE_ITEM_KEYS: &[&str] = &[
    "id",
    "order_item_id",
    "orderItemId",
    "product_id",
    "productId",
    "seller_product_id",
    "sellerProductId",
    "product",
    "quantity",
    "qty",
    "seller_price",
    "name",
    "created_at",
    "blueprint_id",
    "blueprintId",
    "user_data_field",
    "userDataField",
];

/// A seller order cut to what the reconcile reads (`sale_items_by_product`,
/// `record_cardtrader_sale`); buyer, addresses and totals are dropped.
pub fn slim_sale_order(order: Value) -> Value {
    let Value::Object(fields) = order else {
        return order;
    };
    Value::Object(
        fields
            .into_iter()
            .filter(|(key, _)| SALE_ORDER_KEYS.contains(&key.as_str()))
            .map(|(key, value)| match value {
                Value::Array(items) if key == "order_items" => (
                    key,
                    Value::Array(
                        items
                            .into_iter()
                            .map(|item| keep_keys(item, SALE_ITEM_KEYS))
                            .collect(),
                    ),
                ),
                value => (key, value),
            })
            .collect(),
    )
}

fn keep_keys(value: Value, keys: &[&str]) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .filter(|(key, _)| keys.contains(&key.as_str()))
                .collect(),
        ),
        other => other,
    }
}

/// productId → [{order, item}] for every real CardTrader seller sale. The
/// pair's order is the order without its items: each item used to carry a
/// copy of every other item of its order.
pub fn sale_items_by_product(orders: &[Value]) -> HashMap<String, Vec<(Value, Value)>> {
    let mut by_product: HashMap<String, Vec<(Value, Value)>> = HashMap::new();
    for order in orders {
        if !order_is_sale(order) {
            continue;
        }
        let Some(items) = order.get("order_items").and_then(Value::as_array) else {
            continue;
        };
        let header = match order.as_object() {
            Some(fields) => Value::Object(
                fields
                    .iter()
                    .filter(|(key, _)| key.as_str() != "order_items")
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            ),
            None => order.clone(),
        };
        for item in items {
            let product_id = crate::error::clean_text_value(
                item.get("product_id")
                    .or_else(|| item.get("productId"))
                    .or_else(|| item.pointer("/product/id"))
                    .unwrap_or(&Value::Null),
                80,
            );
            if product_id.is_empty() {
                continue;
            }
            by_product
                .entry(product_id)
                .or_default()
                .push((header.clone(), item.clone()));
        }
    }
    by_product
}

/// `classifyVanishedProduct` — sold only with sale evidence after linking.
#[derive(Clone, Debug, PartialEq)]
pub enum VanishedVerdict {
    Sold { sales: Vec<(Value, Value)> },
    Delisted,
    Unknown,
}

pub fn classify_vanished_product(
    product_id: &str,
    listing_created_at: Option<i64>,
    sales: Option<&HashMap<String, Vec<(Value, Value)>>>,
) -> VanishedVerdict {
    let Some(sales) = sales else {
        return VanishedVerdict::Unknown;
    };
    let matches = sales
        .get(product_id)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, item)| {
            match (
                listing_created_at,
                item.get("created_at")
                    .and_then(Value::as_str)
                    .and_then(crate::time_util::ms_from_iso),
            ) {
                (Some(listed), Some(sold)) => sold >= listed,
                _ => true,
            }
        })
        .collect::<Vec<_>>();
    if matches.is_empty() {
        VanishedVerdict::Delisted
    } else {
        VanishedVerdict::Sold { sales: matches }
    }
}

/// `oneDayReadyAssetRow`.
pub fn one_day_ready_asset_row(product: &NormalizedProduct, card_id: &str, meta: &Value) -> Value {
    let clean_meta = |key: &str| clean_text_value(meta.get(key).unwrap_or(&Value::Null), 240);
    json!({
        "ctProductId": product.id.clone(),
        "blueprintId": product.blueprint_id.clone(),
        "cardId": clean_text(Some(card_id), 80),
        "cardName": if product.name.is_empty() { clean_meta("card_name") } else { product.name.clone() },
        "setName": clean_text_value(meta.get("set_name").unwrap_or(&Value::Null), 240),
        "collectorNumber": clean_text_value(meta.get("collector_number").unwrap_or(&Value::Null), 80),
        "cardImageUrl": clean_text_value(meta.get("card_image_url").unwrap_or(&Value::Null), 800),
        "condition": product.condition,
        "language": product.language,
        "reverse": product.reverse,
        "firstEdition": product.first_edition,
        "signed": product.signed,
        "altered": product.altered,
        "graded": product.graded,
        "quantity": product.quantity.clamp(0, 999_999),
        "pricePkn": product.price_pkn.filter(|p| *p > 0.0).unwrap_or(0.0),
    })
}

/// `marketPricePkn` — only a real sold median is a price.
pub fn market_price_pkn(row: &Value) -> Option<f64> {
    let market = f64_field(row, &["market_pkn", "marketPkn"])?;
    if market <= 0.0 {
        return None;
    }
    Some((market * 100.0).round() / 100.0)
}

/// `oneDayReadyTotals`.
pub fn one_day_ready_totals(rows: &[Value]) -> Value {
    let mut products = 0i64;
    let mut cards = 0i64;
    let mut priced_cards = 0i64;
    let mut value_pkn = 0.0;
    for row in rows {
        let qty = i64_field(row, &["quantity"]).unwrap_or(0).max(0);
        if qty == 0 {
            continue;
        }
        products += 1;
        cards += qty;
        let price = f64_field(row, &["pricePkn", "price_pkn"])
            .unwrap_or(0.0)
            .max(0.0);
        if price > 0.0 {
            priced_cards += qty;
        }
        value_pkn += qty as f64 * price;
    }
    json!({
        "products": products,
        "cards": cards,
        "pricedCards": priced_cards,
        "valuePkn": (value_pkn * 100.0).round() / 100.0,
    })
}

/// `quantityVisibleAfterSync` — CT quantity minus units an open checkout holds.
pub fn quantity_visible_after_sync(ct_quantity: i64, reserved_quantity: i64) -> i64 {
    (ct_quantity.clamp(0, 999_999) - reserved_quantity.max(0)).max(0)
}

/// `productLinkNeedsRefresh` — avoid rewriting links on safety syncs.
pub fn product_link_needs_refresh(
    link: Option<&Value>,
    listing_id: &str,
    blueprint_id: &str,
    quantity: i64,
    missing_from_ct: bool,
) -> bool {
    let Some(link) = link else { return true };
    let link_listing = clean_text_value(link.get("listing_id").unwrap_or(&Value::Null), 80);
    if link_listing != listing_id {
        return true;
    }
    let link_blueprint = clean_text_value(link.get("blueprint_id").unwrap_or(&Value::Null), 80);
    if link_blueprint != clean_text(Some(blueprint_id), 80) {
        return true;
    }
    let link_qty = i64_field(link, &["last_ct_quantity"]).unwrap_or(0);
    if link_qty != quantity {
        return true;
    }
    let link_missing = link.get("missing_from_ct").map(truthy).unwrap_or(false);
    link_missing != missing_from_ct
}

#[cfg(test)]
mod udf_location_tests {
    use super::*;

    #[test]
    fn location_from_user_data_field_rejects_numeric_and_pokoin_links() {
        assert_eq!(location_from_user_data_field(""), None);
        assert_eq!(location_from_user_data_field("   "), None);
        assert_eq!(location_from_user_data_field("5076892"), None);
        assert_eq!(
            location_from_user_data_field("pokoin:9f8b7c6d-5e4f-4a3b-2c1d-0e9f8a7b6c5d"),
            None
        );
        assert_eq!(
            location_from_user_data_field("POKOIN:9f8b7c6d-5e4f-4a3b-2c1d-0e9f8a7b6c5d"),
            None
        );
        assert_eq!(
            location_from_user_data_field("FUOCOBOMBA 004 - 68").as_deref(),
            Some("FUOCOBOMBA 004·68")
        );
        assert_eq!(
            location_from_user_data_field("Binder A·2").as_deref(),
            Some("Binder A·2")
        );
    }
}
