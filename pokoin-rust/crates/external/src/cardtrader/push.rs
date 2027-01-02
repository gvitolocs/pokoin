#![allow(clippy::result_large_err)]

//! Native CardTrader product push (`_cardtrader_seller_listings.js`
//! `pushListingToCardTrader` / `pushAndLinkListing`), shared by the listings
//! sync engine and Scan Connect submit.

use serde_json::{json, Value};
use sqlx::PgPool;

use crate::cardtrader::client::CardTraderClient;
use crate::cardtrader::integration;
use crate::error::{ApiError, ApiResult};
use crate::firebase::FirestoreStore;

fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64().map(|n| n != 0.0).unwrap_or(false),
        _ => true,
    }
}

/// `String(value || '').trim().slice(0, max)` (UTF-16 units).
fn text(value: &Value, max: usize) -> String {
    let raw = if truthy(value) {
        js_string(value)
    } else {
        String::new()
    };
    raw.trim()
        .chars()
        .scan(0usize, |used, ch| {
            *used += ch.len_utf16();
            (*used <= max).then_some(ch)
        })
        .collect()
}

fn field(value: &Value, key: &str, max: usize) -> String {
    text(&value[key], max)
}

fn first(value: &Value, keys: &[&str], max: usize) -> String {
    keys.iter()
        .find_map(|key| value.get(*key).filter(|v| truthy(v)))
        .map(|v| text(v, max))
        .unwrap_or_default()
}

/// JS `Number(value)`.
fn number(value: &Value) -> f64 {
    match value {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => pokoin_api_common::http::js_number(s).unwrap_or(f64::NAN),
        _ => f64::NAN,
    }
}

fn json_number(n: f64) -> Value {
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15 {
        json!(n as i64)
    } else {
        serde_json::Number::from_f64(n)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    }
}

/// Public card id -> CardTrader blueprint id (public ids are leftover × 2).
pub fn blueprint(card: &str) -> Option<i64> {
    let n = card.trim().parse::<i64>().ok()?;
    (n > 0).then_some(if n % 2 == 0 { n / 2 } else { n })
}

/// EUR price CardTrader gets for a PKN price (200 PKN = 1 EUR), to the cent.
/// `None` when that is not a positive amount. A plain conversion: a Pokoin
/// price goes to CardTrader through [`ct_ask_eur`], never this.
pub fn eur_price(pkn: f64) -> Option<f64> {
    let price = (pkn * 0.005 * 100.0).round() / 100.0;
    (price.is_finite() && price > 0.0).then_some(price)
}

/// The CardTrader ask for a Pokoin price: the smallest whole-cent ask that,
/// after the seller's CardTrader commission and its VAT, nets the Pokoin price
/// (`ct_fees::FeeRule::gross_cents`). A Pokoin price is already net of the
/// commission (docs/PRICING.md); listing it unchanged on CardTrader took the
/// commission a second time (2026-10-21: Spiderling 26 PKN went up at €0.13
/// and netted €0.1178; at €0.14 it nets €0.1278 = 26 PKN).
pub fn ct_ask_eur(pkn: f64, channel: crate::ct_fees::Channel) -> Option<f64> {
    crate::ct_fees::rule()
        .gross_eur(pkn, channel)
        .filter(|price| *price > 0.0)
}

/// The seller's CardTrader channel a listing carries for a write
/// (`ctChannel`, set by whoever resolved it); Zero, the higher rate, when
/// unknown, so a seller always nets at least the Pokoin price.
pub fn listing_channel(listing: &Value) -> crate::ct_fees::Channel {
    crate::ct_fees::Channel::parse(&first(listing, &["ctChannel"], 30))
}

/// CardTrader `PUT /products/:id` body for a Pokoin price edit: the ask that
/// nets that price for this seller.
pub fn price_body(pkn: f64, channel: crate::ct_fees::Channel) -> Option<Value> {
    ct_ask_eur(pkn, channel).map(|price| json!({ "price": json_number(price) }))
}

/// The properties a Pokémon product carries: condition, language and the
/// printing flags, spelled the way CardTrader's Pokémon blueprint wants them.
/// The condition is the one [`crate::price_check::condition_key`] gives a
/// listing, so every stored spelling reaches the right CardTrader word. One
/// mapping for both a create ([`product_body`]) and a facet edit of a live
/// product ([`facet_body`]).
pub fn pokemon_properties(listing: &Value) -> serde_json::Map<String, Value> {
    let language = match field(listing, "language", 10).to_uppercase().as_str() {
        "JP" | "JA" | "JPN" => "jp",
        "KO" | "KR" => "ko",
        "ZH" | "CN" | "ZHS" => "zh",
        "ZHT" | "TW" => "zht",
        "FR" => "fr",
        "DE" => "de",
        "IT" => "it",
        "ES" => "es",
        "PT" => "pt",
        "ID" => "id",
        "TH" => "th",
        _ => "en",
    };
    let mut properties = serde_json::Map::new();
    properties.insert("condition".into(), json!(pokemon_condition(listing)));
    properties.insert("pokemon_language".into(), json!(language));
    properties.insert("signed".into(), json!(listing["signed"] == true));
    properties.insert("altered".into(), json!(listing["altered"] == true));
    if first(listing, &["foilState", "foil_state"], 40).eq_ignore_ascii_case("reverse")
        || listing["reverse"] == true
    {
        properties.insert("pokemon_reverse".into(), json!(true));
    }
    if listing["firstEdition"] == true || listing["first_edition"] == true {
        properties.insert("pokemon_first_edition".into(), json!(true));
    }
    properties
}

/// The condition word a Pokémon product carries for a listing, from
/// [`crate::price_check::condition_key`]: what [`pokemon_properties`] says.
fn pokemon_condition(listing: &Value) -> String {
    match crate::price_check::condition_key(&field(listing, "condition", 20)).as_str() {
        "SP" => "Slightly Played",
        "MP" => "Moderately Played",
        "PL" => "Heavily Played",
        "Poor" => "Poor",
        // NM, an unset condition, and anything `condition_key` does not know.
        _ => "Near Mint",
    }
    .to_string()
}

/// CardTrader `POST /products` body for a Pokoin listing.
#[allow(clippy::result_large_err)]
pub fn product_body(listing: &Value) -> ApiResult<Value> {
    let id = blueprint(&first(listing, &["cardId", "card_id"], 80)).ok_or_else(|| {
        ApiError::bad_request("CardTrader listing needs a CardTrader blueprint id.")
    })?;
    let pkn = number(
        listing
            .get("pricePkn")
            .or_else(|| listing.get("price_pkn"))
            .unwrap_or(&Value::Null),
    );
    let price = ct_ask_eur(pkn, listing_channel(listing))
        .ok_or_else(|| ApiError::bad_request("CardTrader listing needs a positive EUR price."))?;
    let qty = number(
        listing
            .get("quantityAvailable")
            .or_else(|| listing.get("quantity_available"))
            .or_else(|| listing.get("quantity"))
            .unwrap_or(&Value::Null),
    );
    let qty = if qty.is_finite() && qty != 0.0 {
        qty.trunc().max(1.0)
    } else {
        1.0
    };
    let mut body = json!({
        "blueprint_id": id,
        "price": json_number(price),
        "quantity": json_number(qty),
        "graded": listing["graded"] == true,
        "properties": Value::Object(pokemon_properties(listing)),
    });
    let id = first(listing, &["id", "listingId"], 80);
    if !id.is_empty() {
        body["user_data_field"] = json!(format!("pokoin:{id}"));
    }
    let comment = first(listing, &["sellerComment", "seller_comment"], 500);
    if !comment.is_empty() {
        body["description"] = json!(comment);
    }
    Ok(body)
}

/// A listing's game (`marketplace_game`); Pokémon when unset.
pub fn listing_game(listing: &Value) -> String {
    let raw = first(
        listing,
        &["marketplace_game", "marketplaceGame", "game"],
        40,
    );
    crate::db::normalize_game(if raw.is_empty() { "pokemon" } else { &raw })
}

/// The finish a listing's CardTrader product gets: `pokemon_reverse` for a
/// Pokémon listing ([`product_body`]: `foil_state = 'reverse'` or `reverse`;
/// a holo is its own blueprint), the game's `*_foil` for the others
/// ([`other_game_foil`]). The group key and the twin facet read this, so two
/// listings group only when their products would carry the same finish.
pub fn push_foil(listing: &Value) -> bool {
    if listing_game(listing) == "pokemon" {
        first(listing, &["foilState", "foil_state"], 40).eq_ignore_ascii_case("reverse")
            || listing["reverse"] == true
    } else {
        other_game_foil(listing)
    }
}

/// A graded slab (any grading field set): never grouped with another copy,
/// each slab is its own CardTrader product.
pub fn is_graded(listing: &Value) -> bool {
    listing["graded"] == true
        || listing["graded"] == "t"
        || [
            "grading_company",
            "gradingCompany",
            "grade",
            "certification_id",
            "certificationId",
        ]
        .iter()
        .any(|key| match &listing[*key] {
            Value::String(text) => !text.trim().is_empty(),
            Value::Number(_) => true,
            _ => false,
        })
}

/// A Pokoin listing's foil on a game other than Pokémon: imports store it as
/// `reverse` (`foil_state = 'reverse'`), Card Rails as `foil`/`holo`.
fn other_game_foil(listing: &Value) -> bool {
    listing["reverse"] == true
        || matches!(
            first(listing, &["foilState", "foil_state"], 40)
                .to_lowercase()
                .as_str(),
            "reverse" | "foil" | "holo"
        )
}

/// CardTrader's code for a Pokoin language among a blueprint's allowed values
/// (Riftbound: `en`, `zh-CN`, `fr`, `kr`; Magic adds `zh-TW`, …).
pub fn ct_language(language: &str, possible: &[Value]) -> Option<String> {
    let wanted: &[&str] = match language.trim().to_uppercase().as_str() {
        "" | "EN" => &["en"],
        "IT" => &["it"],
        "FR" => &["fr"],
        "DE" => &["de"],
        "ES" => &["es"],
        "PT" => &["pt"],
        "JP" | "JA" | "JPN" => &["jp", "ja"],
        "KO" | "KR" => &["kr", "ko"],
        "ZH" | "CN" | "ZHS" | "ZH-CN" => &["zh-CN", "zh"],
        "ZHT" | "TW" | "ZH-TW" => &["zh-TW", "zht"],
        "RU" => &["ru"],
        "NL" => &["nl"],
        "PL" => &["pl"],
        "ID" => &["id"],
        "TH" => &["th"],
        "VI" => &["vi"],
        _ => &[],
    };
    wanted.iter().find_map(|code| {
        possible
            .iter()
            .filter_map(Value::as_str)
            .find(|value| value.eq_ignore_ascii_case(code))
            .map(str::to_string)
    })
}

/// CardTrader's condition for a Pokoin one among a blueprint's allowed values.
pub fn ct_condition(condition: &str, possible: &[Value]) -> Option<String> {
    let wanted: &[&str] = match condition.trim().to_uppercase().as_str() {
        "M" | "MT" | "MINT" => &["Mint", "Near Mint"],
        "SP" | "LP" | "EX" => &["Slightly Played"],
        "MP" | "GD" => &["Moderately Played"],
        "PL" | "HP" => &["Played", "Heavily Played"],
        "PO" | "POOR" | "DMG" => &["Poor"],
        _ => &["Near Mint"],
    };
    if possible.is_empty() {
        return wanted.first().map(|value| value.to_string());
    }
    wanted.iter().find_map(|want| {
        possible
            .iter()
            .filter_map(Value::as_str)
            .find(|value| value == want)
            .map(str::to_string)
    })
}

/// A facet the blueprint cannot carry: refuse, so nothing is created or
/// rewritten rather than listed on CardTrader as another copy.
fn facet_unsupported(what: &str) -> ApiError {
    ApiError::bad_request(format!("CardTrader has no {what} for this card."))
        .with_code("cardtrader_facet_unsupported")
}

/// The condition word a product of a game other than Pokémon carries, spelled
/// only as its blueprint's `condition` property allows (`None` keeps the default).
#[allow(clippy::result_large_err)]
fn blueprint_condition(listing: &Value, editable: &[Value]) -> ApiResult<String> {
    let condition = field(listing, "condition", 20);
    let allowed = |name: &str| {
        editable
            .iter()
            .find(|property| property["name"].as_str() == Some(name))
            .and_then(|property| property["possible_values"].as_array())
            .cloned()
    };
    match allowed("condition") {
        Some(possible) => {
            ct_condition(&condition, &possible).ok_or_else(|| facet_unsupported("such condition"))
        }
        None => Ok(ct_condition(&condition, &[]).unwrap_or_else(|| "Near Mint".into())),
    }
}

/// The properties a non-Pokémon product carries, from its blueprint's
/// `editable_properties` (`marketplace_<game>.cardtrader_blueprints`): only
/// properties the blueprint has and values it allows (`riftbound_language`,
/// `riftbound_foil`, `mtg_foil`, `first_edition`, …). A facet the blueprint
/// cannot carry is refused, so nothing is created or rewritten rather than
/// listed on CardTrader as another copy. One mapping for both a create
/// ([`product_body_for_blueprint`]) and a facet edit ([`facet_body`]).
#[allow(clippy::result_large_err)]
pub fn blueprint_properties(
    listing: &Value,
    editable: &[Value],
) -> ApiResult<serde_json::Map<String, Value>> {
    let named = |test: &dyn Fn(&str) -> bool| {
        editable
            .iter()
            .find(|property| property["name"].as_str().is_some_and(test))
    };
    let possible = |property: &Value| {
        property["possible_values"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let mut properties = serde_json::Map::new();
    properties.insert(
        "condition".into(),
        json!(blueprint_condition(listing, editable)?),
    );
    if let Some(property) = named(&|name| name.ends_with("_language")) {
        let language = field(listing, "language", 10);
        let code = ct_language(&language, &possible(property))
            .ok_or_else(|| facet_unsupported("such language"))?;
        properties.insert(
            property["name"].as_str().unwrap_or_default().to_string(),
            json!(code),
        );
    }
    let boolean = |property: &Value| property["type"] == "boolean";
    let flags: [(bool, &dyn Fn(&str) -> bool, &str); 4] = [
        (
            other_game_foil(listing),
            &|name: &str| name.ends_with("_foil"),
            "foil",
        ),
        (
            listing["firstEdition"] == true || listing["first_edition"] == true,
            &|name: &str| name == "first_edition" || name.ends_with("_first_edition"),
            "first edition",
        ),
        (
            listing["signed"] == true,
            &|name: &str| name == "signed",
            "signed copy",
        ),
        (
            listing["altered"] == true,
            &|name: &str| name == "altered",
            "altered copy",
        ),
    ];
    for (on, test, what) in flags {
        if !on {
            continue;
        }
        let property = named(test)
            .filter(|property| boolean(property))
            .ok_or_else(|| facet_unsupported(what))?;
        properties.insert(
            property["name"].as_str().unwrap_or_default().to_string(),
            json!(true),
        );
    }
    Ok(properties)
}

/// `POST /products` body for a listing of a game other than Pokémon, built on
/// [`blueprint_properties`]; the create also needs the blueprint's own
/// Pokémon-shaped fields, which `product_body` supplies.
#[allow(clippy::result_large_err)]
pub fn product_body_for_blueprint(listing: &Value, editable: &[Value]) -> ApiResult<Value> {
    let mut body = product_body(listing)?;
    body["properties"] = Value::Object(blueprint_properties(listing, editable)?);
    body["error_mode"] = json!("strict");
    Ok(body)
}

/// A blueprint whose properties we cannot read: refuse, nothing is created or
/// rewritten on it.
fn blueprint_unknown() -> ApiError {
    ApiError::bad_request("CardTrader blueprint properties are unknown for this card.")
        .with_code("cardtrader_blueprint_unknown")
}

/// The create body for any game: Pokémon's fixed properties, or the
/// blueprint's own for the other games (`None` when its blueprint is unknown:
/// refused, nothing is created).
pub fn product_body_for_game(listing: &Value, editable: Option<&[Value]>) -> ApiResult<Value> {
    if listing_game(listing) == "pokemon" {
        return product_body(listing);
    }
    match editable {
        Some(editable) => product_body_for_blueprint(listing, editable),
        None => Err(blueprint_unknown()),
    }
}

/// The properties a listing's product must carry, dispatched exactly as the
/// create body is ([`product_body_for_game`]) so the two never disagree.
#[allow(clippy::result_large_err)]
fn facet_properties(
    listing: &Value,
    editable: Option<&[Value]>,
) -> ApiResult<serde_json::Map<String, Value>> {
    if listing_game(listing) == "pokemon" {
        return Ok(pokemon_properties(listing));
    }
    match editable {
        Some(editable) => blueprint_properties(listing, editable),
        None => Err(blueprint_unknown()),
    }
}

/// CardTrader `PUT /products/:id` body that rewrites what a product *is*: its
/// condition, language and printing properties, and whether it is a slab. No
/// price, quantity or description: those follow in the same request through
/// [`price_body`] and the listing outbox.
///
/// `error_mode: "strict"` is what makes this safe to send: without it
/// CardTrader answers 200 and silently drops a property it does not take on
/// that product, which would leave the seller's listing describing a card
/// CardTrader sells as another one. With it a refused facet answers 4xx and
/// nothing changes ([docs/CARDTRADER_SELLER_SYNC.md]).
///
/// `was` is the row as it was before the edit, for the flags: the mapping
/// names a boolean only when it is on, and a `PUT` says nothing about a
/// property it does not name, so a flag that was on and is now off goes
/// explicitly as `false` under the name the mapping gave it
/// (`pokemon_reverse`, `riftbound_foil`, …). A flag that was never on stays
/// unnamed: a product whose blueprint has no such property is refused it.
#[allow(clippy::result_large_err)]
pub fn facet_body(was: &Value, listing: &Value, editable: Option<&[Value]>) -> ApiResult<Value> {
    let mut properties = facet_properties(listing, editable)?;
    for (name, value) in facet_properties(was, editable).unwrap_or_default() {
        if value.as_bool() == Some(true) && !properties.contains_key(&name) {
            properties.insert(name, json!(false));
        }
    }
    Ok(json!({
        "properties": Value::Object(properties),
        "graded": listing["graded"] == true,
        "error_mode": "strict",
    }))
}

/// The condition word one listing's product must carry, dispatched exactly as
/// `facet_properties` is, so one place per game maps a condition to a word.
#[allow(clippy::result_large_err)]
pub fn condition_word(listing: &Value, editable: Option<&[Value]>) -> ApiResult<String> {
    if listing_game(listing) == "pokemon" {
        return Ok(pokemon_condition(listing));
    }
    match editable {
        Some(editable) => blueprint_condition(listing, editable),
        None => Err(blueprint_unknown()),
    }
}

/// CardTrader `PUT /products/:id` body for a condition fix: the word
/// [`condition_word`] gives, and nothing that overwrites the seller's other facets.
#[allow(clippy::result_large_err)]
pub fn condition_body(listing: &Value, editable: Option<&[Value]>) -> ApiResult<Value> {
    Ok(json!({
        "properties": { "condition": condition_word(listing, editable)? },
        "error_mode": "strict",
    }))
}

/// What a CardTrader create did, as far as Pokoin can know.
#[derive(Debug)]
pub enum PushOutcome {
    /// Created: `{"productId", "sourceListingId"}`.
    Created(Value),
    /// Nothing was created (bad listing, no token, a 4xx answer).
    Rejected(ApiError),
    /// The product may exist (no answer, a 5xx, or no id in the answer). Its
    /// `user_data_field` (`pokoin:<listing id>`) lets the reconcile link it.
    InDoubt(ApiError),
}

/// `pushListingToCardTrader`, telling a rejected create from one in doubt.
pub async fn push_product_outcome(
    fs: &dyn FirestoreStore,
    ct: &CardTraderClient,
    uid: &str,
    listing: &Value,
) -> PushOutcome {
    push_product_outcome_on(fs, ct, uid, listing, None).await
}

/// The market book can supply the base tier. Always resolve profile VAT
/// at write time, including retries carrying a previously stored channel.
pub async fn push_product_outcome_on(
    fs: &dyn FirestoreStore,
    ct: &CardTraderClient,
    uid: &str,
    listing: &Value,
    pool: Option<&PgPool>,
) -> PushOutcome {
    push_product_outcome_for(fs, ct, uid, listing, pool, None).await
}

/// [`push_product_outcome_on`] for any game: `editable` is the blueprint's
/// `editable_properties` (required for games other than Pokémon).
pub async fn push_product_outcome_for(
    fs: &dyn FirestoreStore,
    ct: &CardTraderClient,
    uid: &str,
    listing: &Value,
    pool: Option<&PgPool>,
    editable: Option<&[Value]>,
) -> PushOutcome {
    let prepared = async {
        let doc = integration::read_pricing_doc(fs, uid).await?;
        if integration::is_one_day_ready_integration(&doc) {
            return Err(ApiError::conflict(
                "CardTrader 1-Day Ready accounts are stocked by CardTrader. List this card on Pokoin only.",
            ));
        }
        let channel = match pool {
            Some(pool) => crate::ct_fees::resolve_seller_channel_pool(pool, &doc.data).await,
            None => crate::ct_fees::seller_channel(&doc.data),
        };
        let mut listing = listing.clone();
        if listing.is_object() {
            listing["ctChannel"] = json!(channel.code());
        }
        let token = integration::decrypt_integration_token(fs, uid).await?;
        Ok((token, product_body_for_game(&listing, editable)?))
    }
    .await;
    let (token, body) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => return PushOutcome::Rejected(error),
    };
    let outcome = create_body(ct, &token, body).await;
    if let PushOutcome::Created(ref pushed) = outcome {
        let pid = field(pushed, "productId", 80);
        if !pid.is_empty() {
            sync_listing_photos_to_cardtrader(ct, &token, &pid, listing).await;
        }
    }
    outcome
}

/// Create `listing` with a token the caller already holds (the reconcile's
/// push pass). The caller has ruled out 1-Day Ready accounts.
pub async fn create_with_token(ct: &CardTraderClient, token: &str, listing: &Value) -> PushOutcome {
    create_with_token_for(ct, token, listing, None).await
}

/// [`create_with_token`] for any game: `editable` is the blueprint's
/// `editable_properties` (required for the games other than Pokémon).
pub async fn create_with_token_for(
    ct: &CardTraderClient,
    token: &str,
    listing: &Value,
    editable: Option<&[Value]>,
) -> PushOutcome {
    match product_body_for_game(listing, editable) {
        Ok(body) => create_body(ct, token, body).await,
        Err(error) => PushOutcome::Rejected(error),
    }
}

async fn create_body(ct: &CardTraderClient, token: &str, body: Value) -> PushOutcome {
    let payload = match ct.create_product(token, body).await {
        Ok(payload) => payload,
        Err(error) if crate::cardtrader::client::write_in_doubt(&error) => {
            return PushOutcome::InDoubt(error)
        }
        Err(error) => return PushOutcome::Rejected(error),
    };
    let resource = payload
        .get("resource")
        .or_else(|| payload.get("product"))
        .unwrap_or(&payload);
    let mut id = first(resource, &["id"], 80);
    if id.is_empty() {
        id = field(&payload, "id", 80);
    }
    if id.is_empty() {
        return PushOutcome::InDoubt(ApiError::new(
            502,
            "CardTrader did not return a product id.",
        ));
    }
    PushOutcome::Created(json!({ "productId": id, "sourceListingId": format!("ct:{id}") }))
}

/// `pushListingToCardTrader`: create the product with the seller's token.
pub async fn push_product(
    fs: &dyn FirestoreStore,
    ct: &CardTraderClient,
    uid: &str,
    listing: &Value,
) -> ApiResult<Value> {
    push_product_on(fs, ct, uid, listing, None).await
}

/// [`push_product`] with the shared database's pool (the seller's channel
/// from the market book).
pub async fn push_product_on(
    fs: &dyn FirestoreStore,
    ct: &CardTraderClient,
    uid: &str,
    listing: &Value,
    pool: Option<&PgPool>,
) -> ApiResult<Value> {
    match push_product_outcome_on(fs, ct, uid, listing, pool).await {
        PushOutcome::Created(pushed) => Ok(pushed),
        PushOutcome::Rejected(error) | PushOutcome::InDoubt(error) => Err(error),
    }
}

/// `source_listing_id` of a listing whose CardTrader push is claimed by outbox
/// event `event_id` and not yet linked. Not a `ct:<digits>` id, so no reconcile
/// removal, destroy or sale sync ever acts on it.
pub fn pending_source(event_id: i64) -> String {
    format!("ct:pending:{event_id}")
}

pub fn is_pending_source(source: &str) -> bool {
    source.starts_with("ct:pending:")
}

/// Statuses in which a listing must not stay for sale on CardTrader. A paused
/// listing is off sale too: it leaves its group and, standing alone on a
/// product, destroys it (docs/CARDTRADER_SELLER_SYNC.md).
pub fn off_sale(status: &str) -> bool {
    matches!(status, "inactive" | "sold_out" | "paused")
}

/// Upsert the push link row (`marketplace_cardtrader_product_links`).
pub async fn upsert_push_link(
    writer: &PgPool,
    uid: &str,
    listing: &Value,
    pushed: &Value,
    id: uuid::Uuid,
    seller: &str,
    qty: i32,
) -> ApiResult<()> {
    let bp = blueprint(&first(listing, &["cardId", "card_id"], 80))
        .map(|n| n.to_string())
        .unwrap_or_default();
    let freed = sqlx::query(crate::cardtrader::sync::FREE_STALE_LINK_SQL)
        .bind(if uid.is_empty() { seller } else { uid })
        .bind(field(pushed, "productId", 80))
        .bind(id)
        .execute(writer)
        .await;
    if let Err(error) = freed {
        if !is_missing_table(&error) {
            return Err(error.into());
        }
    }
    let linked = sqlx::query(
        "insert into public.marketplace_cardtrader_product_links (seller_uid, ct_product_id, listing_id, blueprint_id, last_ct_quantity, last_seen_at, origin, missing_from_ct, updated_at) \
         values ($1, $2, $3::uuid, $4, $5, now(), 'push', false, now()) \
         on conflict (seller_uid, ct_product_id) do update set listing_id = excluded.listing_id, blueprint_id = excluded.blueprint_id, \
         last_ct_quantity = excluded.last_ct_quantity, last_seen_at = now(), origin = 'push', missing_from_ct = false, updated_at = now()",
    )
    .bind(if uid.is_empty() { seller } else { uid })
    .bind(field(pushed, "productId", 80))
    .bind(id)
    .bind(bp)
    .bind(qty)
    .execute(writer)
    .await;
    match linked {
        Err(error) if !is_missing_table(&error) => Err(error.into()),
        _ => Ok(()),
    }
}

fn is_missing_table(error: &sqlx::Error) -> bool {
    error.as_database_error().and_then(|e| e.code()).as_deref() == Some("42P01")
}

/// Pokoin's own listing-photo origins, as the photo upload and the scan desk
/// write them. A listing's `photoUrls` is seller-editable JSON, and what is
/// picked here is fetched **by this server** and pushed to CardTrader — so
/// without this allowlist any HTTPS URL (a VPS on the Pi's own network, an
/// internal endpoint, someone else's bucket) became a server-side fetch.
fn is_pokoin_listing_photo(candidate: &str) -> bool {
    const EXTENSIONS: [&str; 4] = [".jpg", ".jpeg", ".png", ".webp"];
    let Ok(parsed) = url::Url::parse(candidate) else {
        return false;
    };
    // Exact hosts, no credentials, no port, no query or fragment:
    // `pokoin.com.evil.tld`, `evil.tld#@pokoin.com` and a proxying `:8080` must
    // all fall out.
    if parsed.scheme() != "https"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return false;
    }
    let path = parsed.path();
    let hosted = match parsed.host_str().unwrap_or("") {
        "pokoin.com" | "api.pokoin.com" => path.starts_with("/api/user-photos/listing/"),
        "cdn.pokoin.com" => path.starts_with("/user-photos/listing/"),
        _ => false,
    };
    let name = path.to_ascii_lowercase();
    hosted && EXTENSIONS.iter().any(|ext| name.ends_with(ext))
}

fn extract_listing_photo_urls(listing: &Value) -> Vec<String> {
    let raw = listing
        .get("photoUrls")
        .or_else(|| listing.get("photo_urls"))
        .and_then(Value::as_array);
    let Some(arr) = raw else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for v in arr {
        let Some(s) = v.as_str() else { continue };
        let trimmed = s.trim();
        if trimmed.is_empty() {
            continue;
        }
        let url = if trimmed.starts_with("/api/user-photos/") {
            format!("https://api.pokoin.com{trimmed}")
        } else {
            trimmed.to_string()
        };
        if !is_pokoin_listing_photo(&url) {
            continue;
        }
        if !out.iter().any(|e| e == &url) {
            out.push(url);
        }
        if out.len() >= 2 {
            break;
        }
    }
    out
}

fn stitch_two_photos_jpeg(left_bytes: &[u8], right_bytes: &[u8]) -> Option<Vec<u8>> {
    use image::imageops::FilterType;
    use image::{GenericImage, Rgba, RgbaImage};
    let left = image::load_from_memory(left_bytes).ok()?.to_rgba8();
    let right = image::load_from_memory(right_bytes).ok()?.to_rgba8();
    let target_h = left.height().max(right.height()).clamp(200, 1200);
    let scale_w = |w: u32, h: u32| -> u32 {
        (((w as f64) * (target_h as f64) / (h.max(1) as f64)).round() as u32).clamp(100, 1200)
    };
    let lw = scale_w(left.width(), left.height());
    let rw = scale_w(right.width(), right.height());
    let l_res = image::imageops::resize(&left, lw, target_h, FilterType::Lanczos3);
    let r_res = image::imageops::resize(&right, rw, target_h, FilterType::Lanczos3);
    let gap = 10u32;
    let mut canvas = RgbaImage::from_pixel(lw + gap + rw, target_h, Rgba([16, 17, 22, 255]));
    let _ = canvas.copy_from(&l_res, 0, 0);
    let _ = canvas.copy_from(&r_res, lw + gap, 0);
    let rgb = image::DynamicImage::ImageRgba8(canvas).to_rgb8();
    let mut out = std::io::Cursor::new(Vec::new());
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
    enc.encode_image(&rgb).ok()?;
    Some(out.into_inner())
}

/// Best-effort upload of 1 or 2 listing photos to a newly created CardTrader product.
/// When 2 photos (front + back) are attached, stitches them side-by-side into a single
/// JPEG so CardTrader buyers see both sides in CardTrader's single product image slot.
async fn sync_listing_photos_to_cardtrader(
    ct: &CardTraderClient,
    token: &str,
    product_id: &str,
    listing: &Value,
) {
    let urls = extract_listing_photo_urls(listing);
    if product_id.is_empty() || urls.is_empty() {
        return;
    }
    let http = match reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        // The proxy serves the bytes; a redirect would be an escape from the
        // allowlist above, so it is not followed.
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(c) => c,
        Err(_) => return,
    };
    let mut fetched: Vec<Vec<u8>> = Vec::with_capacity(urls.len());
    for url in &urls {
        let Ok(resp) = http.get(url).send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let Ok(bytes) = resp.bytes().await else {
            continue;
        };
        if !bytes.is_empty() && bytes.len() <= 10 * 1024 * 1024 {
            fetched.push(bytes.to_vec());
        }
    }
    let upload_bytes = match fetched.len() {
        0 => return,
        1 => fetched.remove(0),
        _ => {
            let b0 = fetched[0].clone();
            let b1 = fetched[1].clone();
            tokio::task::spawn_blocking(move || stitch_two_photos_jpeg(&b0, &b1))
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| fetched.remove(0))
        }
    };
    match ct
        .upload_product_image(token, product_id, upload_bytes.clone())
        .await
    {
        Ok(_) => {}
        Err(err) if err.status == 429 => {
            tokio::time::sleep(std::time::Duration::from_millis(750)).await;
            if let Err(retry_err) = ct
                .upload_product_image(token, product_id, upload_bytes)
                .await
            {
                tracing::warn!(
                    product_id,
                    status = retry_err.status,
                    message = %retry_err.message,
                    "cardtrader photo upload retry failed"
                );
            }
        }
        Err(err) => {
            tracing::warn!(
                product_id,
                status = err.status,
                message = %err.message,
                "cardtrader photo upload failed"
            );
        }
    }
}

/// Create a CardTrader product using an already-decrypted seller token, retrying
/// once on HTTP 429 rate-limit responses, and syncing attached listing photos.
#[allow(clippy::result_large_err)]
pub async fn create_with_token_retry(
    ct: &CardTraderClient,
    token: &str,
    listing: &Value,
) -> ApiResult<Value> {
    create_with_token_retry_for(ct, token, listing, None).await
}

/// [`create_with_token_retry`] for any game: `editable` is the blueprint's
/// `editable_properties` (required for games other than Pokémon).
#[allow(clippy::result_large_err)]
pub async fn create_with_token_retry_for(
    ct: &CardTraderClient,
    token: &str,
    listing: &Value,
    editable: Option<&[Value]>,
) -> ApiResult<Value> {
    let body = product_body_for_game(listing, editable)?;
    let first_attempt = create_body(ct, token, body.clone()).await;
    let pushed = match first_attempt {
        PushOutcome::Created(pushed) => pushed,
        PushOutcome::Rejected(err) | PushOutcome::InDoubt(err) if err.status == 429 => {
            tokio::time::sleep(std::time::Duration::from_millis(750)).await;
            match create_body(ct, token, body).await {
                PushOutcome::Created(pushed) => pushed,
                PushOutcome::Rejected(e) | PushOutcome::InDoubt(e) => return Err(e),
            }
        }
        PushOutcome::Rejected(err) | PushOutcome::InDoubt(err) => return Err(err),
    };
    let pid = field(&pushed, "productId", 80);
    if !pid.is_empty() {
        sync_listing_photos_to_cardtrader(ct, token, &pid, listing).await;
    }
    Ok(pushed)
}

/// Push a listing to CardTrader using an already-decrypted token and link the
/// created product id to the Pokoin listing row when `listing["id"]` is present.
#[allow(clippy::result_large_err)]
pub async fn push_and_link_with_token(
    ct: &CardTraderClient,
    writer: &PgPool,
    uid: &str,
    token: &str,
    listing: &Value,
) -> ApiResult<Value> {
    push_and_link_with_token_for(ct, writer, uid, token, listing, None).await
}

/// [`push_and_link_with_token`] for any game: `editable` is the blueprint's
/// `editable_properties` (required for games other than Pokémon).
#[allow(clippy::result_large_err)]
pub async fn push_and_link_with_token_for(
    ct: &CardTraderClient,
    writer: &PgPool,
    uid: &str,
    token: &str,
    listing: &Value,
    editable: Option<&[Value]>,
) -> ApiResult<Value> {
    let pushed = create_with_token_retry_for(ct, token, listing, editable).await?;
    let raw_id = field(listing, "id", 80);
    if raw_id.is_empty() {
        return Ok(pushed);
    }
    let id =
        uuid::Uuid::parse_str(&raw_id).map_err(|_| ApiError::bad_request("Listing id invalid."))?;
    let row = sqlx::query(
        "update public.marketplace_user_listings set source_listing_id = $2, updated_at = now() where id = $1          returning id, source_listing_id, card_id, seller_uid, quantity_available",
    )
    .bind(id)
    .bind(field(&pushed, "sourceListingId", 160))
    .fetch_optional(writer)
    .await?;
    if let Some(row) = row {
        use sqlx::Row;
        let qty = row.try_get::<i32, _>("quantity_available").unwrap_or(0);
        let seller = row.try_get::<String, _>("seller_uid").unwrap_or_default();
        upsert_push_link(writer, uid, listing, &pushed, id, &seller, qty).await?;
    }
    Ok(pushed)
}

pub async fn push_and_link(
    fs: &dyn FirestoreStore,
    ct: &CardTraderClient,
    writer: &PgPool,
    uid: &str,
    listing: &Value,
) -> ApiResult<Value> {
    let pushed = push_product_on(fs, ct, uid, listing, Some(writer)).await?;
    let raw_id = field(listing, "id", 80);
    if raw_id.is_empty() {
        return Ok(pushed);
    }
    let id =
        uuid::Uuid::parse_str(&raw_id).map_err(|_| ApiError::bad_request("Listing id invalid."))?;
    let row = sqlx::query(
        "update public.marketplace_user_listings set source_listing_id = $2, updated_at = now() where id = $1 \
         returning id, source_listing_id, card_id, seller_uid, quantity_available",
    )
    .bind(id)
    .bind(field(&pushed, "sourceListingId", 160))
    .fetch_optional(writer)
    .await?;
    if let Some(row) = row {
        use sqlx::Row;
        let qty = row.try_get::<i32, _>("quantity_available").unwrap_or(0);
        let seller = row.try_get::<String, _>("seller_uid").unwrap_or_default();
        upsert_push_link(writer, uid, listing, &pushed, id, &seller, qty).await?;
    }
    Ok(pushed)
}

#[cfg(test)]
mod condition_tests {
    use super::*;

    /// A stored condition and the CardTrader word a Pokémon product gets for it:
    /// every spelling `condition_key` knows, plus one it does not.
    const SENT: &[(&str, &str)] = &[
        ("", "Near Mint"),
        ("NM", "Near Mint"),
        ("M", "Near Mint"),
        ("MT", "Near Mint"),
        ("MINT", "Near Mint"),
        ("Near Mint", "Near Mint"),
        ("SP", "Slightly Played"),
        ("LP", "Slightly Played"),
        ("EX", "Slightly Played"),
        ("Excellent", "Slightly Played"),
        ("Slightly Played", "Slightly Played"),
        ("Lightly Played", "Slightly Played"),
        ("MP", "Moderately Played"),
        ("GD", "Moderately Played"),
        ("Good", "Moderately Played"),
        ("Moderately Played", "Moderately Played"),
        ("PL", "Heavily Played"),
        ("HP", "Heavily Played"),
        ("PLD", "Heavily Played"),
        ("Played", "Heavily Played"),
        ("Heavily Played", "Heavily Played"),
        ("PO", "Poor"),
        ("Poor", "Poor"),
        ("POOR", "Poor"),
        ("poor", "Poor"),
        ("DMG", "Poor"),
        ("Damaged", "Poor"),
        ("bent corner", "Near Mint"),
    ];

    fn pokemon_listing(condition: &str) -> Value {
        json!({
            "cardId": "41778",
            "pricePkn": 726,
            "quantityAvailable": 1,
            "condition": condition,
            "language": "EN",
        })
    }

    /// The condition word a create and a facet edit of one listing sends.
    fn sent_conditions(listing: &Value) -> (Value, Value) {
        let created = product_body(listing).expect("pokemon create body");
        let edited = facet_body(&json!({}), listing, None).expect("pokemon facet body");
        let word = |body: &Value| body["properties"]["condition"].clone();
        (word(&created), word(&edited))
    }

    #[test]
    fn stored_conditions_get_their_cardtrader_word_on_create_and_on_edit() {
        for &(stored, want) in SENT {
            let listing = pokemon_listing(stored);
            let (created, edited) = sent_conditions(&listing);
            assert_eq!(created, want, "{stored} on create");
            assert_eq!(edited, want, "{stored} on edit");
        }
    }

    #[test]
    fn a_listing_stored_as_poor_is_never_sent_as_near_mint() {
        for stored in ["Poor", "POOR", "poor", "PO", "DMG", "Damaged"] {
            let listing = pokemon_listing(stored);
            let (created, edited) = sent_conditions(&listing);
            assert_eq!(created, "Poor", "{stored} on create");
            assert_eq!(edited, "Poor", "{stored} on edit");
        }
    }

    #[test]
    fn condition_body_names_the_condition_and_no_other_property() {
        let listing = json!({
            "cardId": "41778",
            "pricePkn": 726,
            "quantityAvailable": 1,
            "condition": "SP",
            "language": "NL",
            "signed": true,
            "altered": true,
            "graded": true,
            "firstEdition": true,
        });
        let body = condition_body(&listing, None).expect("condition body");
        let sent = body.as_object().expect("body object");
        assert_eq!(sent.len(), 2);
        assert!(sent.contains_key("properties"));
        assert!(sent.contains_key("error_mode"));
        assert_eq!(body["error_mode"], "strict");
        let properties = body["properties"].as_object().expect("properties object");
        assert_eq!(properties.len(), 1);
        assert_eq!(properties["condition"], "Slightly Played");
    }
}

#[cfg(test)]
mod multigame_tests {
    use super::*;

    fn mtg_editable() -> Vec<Value> {
        vec![
            json!({"name": "condition", "type": "string", "possible_values": ["Near Mint", "Slightly Played", "Moderately Played", "Played", "Poor"]}),
            json!({"name": "mtg_language", "type": "string", "possible_values": ["en", "it", "fr", "de", "es", "jp"]}),
            json!({"name": "mtg_foil", "type": "boolean"}),
            json!({"name": "signed", "type": "boolean"}),
            json!({"name": "altered", "type": "boolean"}),
        ]
    }

    #[test]
    fn magic_product_body_emits_mtg_properties_and_strict_mode() {
        let listing = json!({
            "marketplaceGame": "magic",
            "cardId": "41778",
            "pricePkn": 726,
            "quantityAvailable": 1,
            "condition": "PL",
            "language": "IT",
            "foilState": "reverse",
            "reverse": true,
            "signed": false,
            "altered": false,
            "ctChannel": "standard_no_vat",
        });
        let body = product_body_for_game(&listing, Some(&mtg_editable())).expect("magic body");
        assert_eq!(body["error_mode"], "strict");
        assert_eq!(body["properties"]["condition"], "Played");
        assert_eq!(body["properties"]["mtg_language"], "it");
        assert_eq!(body["properties"]["mtg_foil"], true);
        assert!(body["properties"].get("pokemon_language").is_none());
        assert!(body["properties"].get("pokemon_reverse").is_none());
    }

    #[test]
    fn magic_product_body_refuses_missing_blueprint_properties() {
        let listing = json!({
            "marketplaceGame": "magic",
            "cardId": "41778",
            "pricePkn": 726,
            "condition": "PL",
            "language": "IT",
            "foilState": "foil",
        });
        let err = product_body_for_game(&listing, None).expect_err("must refuse");
        assert_eq!(err.code.as_deref(), Some("cardtrader_blueprint_unknown"));
    }

    #[test]
    fn listing_without_game_defaults_to_pokemon_properties() {
        let listing = json!({
            "cardId": "801678",
            "pricePkn": 8176,
            "quantityAvailable": 1,
            "condition": "NM",
            "language": "EN",
            "foilState": "standard",
        });
        assert_eq!(listing_game(&listing), "pokemon");
        let body = product_body(&listing).expect("pokemon body");
        assert!(body["properties"].get("pokemon_language").is_some());
    }

    #[test]
    fn magic_nonfoil_blueprint_refuses_a_reverse_finish() {
        let listing = json!({
            "marketplaceGame": "magic",
            "cardId": "837528",
            "pricePkn": 64,
            "quantityAvailable": 1,
            "condition": "NM",
            "language": "EN",
            "foilState": "reverse",
            "reverse": true,
        });
        let editable = vec![
            json!({"name": "condition", "type": "string", "possible_values": ["Near Mint"]}),
            json!({"name": "signed", "type": "boolean"}),
            json!({"name": "altered", "type": "boolean"}),
        ];
        let err = product_body_for_game(&listing, Some(&editable)).expect_err("no foil");
        assert_eq!(err.code.as_deref(), Some("cardtrader_facet_unsupported"));
        assert!(err.message.contains("foil"), "{}", err.message);
    }

    #[test]
    fn magic_listing_with_game_sends_mtg_language_not_pokemon() {
        let listing = json!({
            "marketplaceGame": "magic",
            "cardId": "801678",
            "pricePkn": 8176,
            "quantityAvailable": 1,
            "condition": "NM",
            "language": "EN",
            "foilState": "standard",
        });
        let editable = vec![
            json!({"name": "condition", "type": "string", "possible_values": ["Near Mint"]}),
            json!({"name": "mtg_language", "type": "string", "possible_values": ["en"]}),
            json!({"name": "signed", "type": "boolean"}),
            json!({"name": "altered", "type": "boolean"}),
        ];
        let body = product_body_for_game(&listing, Some(&editable)).expect("magic body");
        assert_eq!(body["properties"]["mtg_language"], "en");
        assert!(body["properties"].get("pokemon_language").is_none());
        assert!(body["properties"].get("mtg_foil").is_none());
    }

    /// Stored conditions the two mappings are asked about: one per branch of
    /// [`ct_condition`], plus words neither of them knows.
    const STORED: &[&str] = &["", "M", "SP", "LP", "MP", "PL", "PO", "bent corner"];

    /// A listing of `game` stored as `condition`, with no facet but the condition.
    fn card(game: &str, condition: &str) -> Value {
        json!({
            "marketplaceGame": game, "cardId": "41778", "pricePkn": 726,
            "quantityAvailable": 1, "condition": condition, "language": "EN",
        })
    }

    /// [`condition_word`] is the `condition` property of the mapping the same
    /// call uses, for Pokémon and for a game whose word comes from its blueprint.
    #[test]
    fn condition_word_is_the_condition_of_the_same_mapping() {
        for stored in STORED {
            let listing = card("pokemon", stored);
            let properties = pokemon_properties(&listing);
            let word = condition_word(&listing, None).expect("pokemon word");
            assert_eq!(word, properties["condition"], "{stored} of pokemon");

            let listing = card("magic", stored);
            let mapped = blueprint_properties(&listing, &mtg_editable());
            let word = condition_word(&listing, Some(&mtg_editable()));
            match (mapped, word) {
                (Ok(properties), Ok(word)) => {
                    assert_eq!(word, properties["condition"], "{stored} of magic");
                }
                (Err(first), Err(second)) => {
                    assert_eq!(first.code, second.code, "{stored} of magic");
                    assert_eq!(second.code.as_deref(), Some("cardtrader_facet_unsupported"));
                }
                _ => panic!("condition_word and blueprint_properties differ on {stored}"),
            }
        }
    }

    /// [`condition_word`] refuses as the blueprint mapping does: a condition the
    /// blueprint allows no word for, and a blueprint that cannot be read.
    #[test]
    fn condition_word_refuses_where_the_blueprint_mapping_refuses() {
        let narrow = vec![json!({"name": "condition", "possible_values": ["Mint"]})];
        let listing = card("riftbound", "SP");
        let first = blueprint_properties(&listing, &narrow).expect_err("narrow blueprint");
        let second = condition_word(&listing, Some(&narrow)).expect_err("narrow word");
        assert_eq!(first.code, second.code);
        assert_eq!(second.code.as_deref(), Some("cardtrader_facet_unsupported"));
        let err = condition_word(&listing, None).expect_err("unknown blueprint");
        assert_eq!(err.code.as_deref(), Some("cardtrader_blueprint_unknown"));
    }

    /// A condition fix of another game's product names the condition alone: its
    /// word comes from the blueprint, and none of the other properties does.
    #[test]
    fn condition_body_of_another_game_names_the_condition_alone() {
        let listing = json!({
            "marketplaceGame": "riftbound", "cardId": "41778", "pricePkn": 726,
            "condition": "PL", "language": "IT", "mtg_foil": true, "signed": true,
        });
        let body = condition_body(&listing, Some(&mtg_editable())).expect("riftbound body");
        let sent = body.as_object().expect("body object");
        assert_eq!(sent.len(), 2);
        assert!(sent.contains_key("properties"));
        assert!(sent.contains_key("error_mode"));
        assert_eq!(body["error_mode"], "strict");
        let properties = body["properties"].as_object().expect("properties object");
        assert_eq!(properties.len(), 1);
        assert_eq!(properties["condition"], "Played");
    }
}

#[cfg(test)]
mod photo_tests {
    use super::*;

    #[test]
    fn pokoin_listing_photos_are_kept() {
        for url in [
            "https://api.pokoin.com/api/user-photos/listing/uid1/ab12.jpg",
            "https://pokoin.com/api/user-photos/listing/uid1/ab12.jpeg",
            "https://cdn.pokoin.com/user-photos/listing/uid1/ab12.png",
            "https://cdn.pokoin.com/user-photos/listing/uid1/AB12.WEBP",
        ] {
            assert!(is_pokoin_listing_photo(url), "{url} is Pokoin's own");
        }
    }

    #[test]
    fn anything_else_is_not_fetched_by_the_server() {
        for url in [
            // The audit's primitive: an arbitrary HTTPS host this process would
            // fetch and hand on to CardTrader.
            "https://evil.example/frontpage.jpg",
            // Host look-alikes.
            "https://pokoin.com.evil.example/api/user-photos/listing/a.jpg",
            "https://evil.pokoin.com/api/user-photos/listing/a.jpg",
            "https://api.pokoin.com.evil.example/api/user-photos/listing/a.jpg",
            "https://user@cdn.pokoin.com/user-photos/listing/a.jpg",
            // Internal and non-TLS targets.
            "https://127.0.0.1:8080/api/user-photos/listing/a.jpg",
            "https://169.254.169.254/latest/meta-data.jpg",
            "https://[fd00::1]/api/user-photos/listing/a.jpg",
            "http://api.pokoin.com/api/user-photos/listing/a.jpg",
            // Our own host, wrong tree.
            "https://api.pokoin.com/api/user-photos/chat/uid1/a.jpg",
            "https://api.pokoin.com/api/admin/listing/a.jpg",
            "https://cdn.pokoin.com/card-images/a.jpg",
            // A port, query or fragment turns the same path into a different
            // resource (and a different host:port).
            "https://api.pokoin.com:8443/api/user-photos/listing/a.jpg",
            "https://api.pokoin.com/api/user-photos/listing/a.jpg?x=1",
            "https://api.pokoin.com/api/user-photos/listing/a.jpg#x",
            // Not an image.
            "https://api.pokoin.com/api/user-photos/listing/a.sh",
            "https://api.pokoin.com/api/user-photos/listing/a",
            // The legacy public bucket: not ours to fetch.
            "https://pokoin-user-photos.r2.dev/user-photos/listing/a.jpg",
        ] {
            assert!(!is_pokoin_listing_photo(url), "{url} must not be fetched");
        }
    }

    #[test]
    fn only_two_allowed_photos_of_a_listing_are_pushed() {
        let listing = json!({
            "photoUrls": [
                "/api/user-photos/listing/uid1/one.jpg",
                "https://evil.example/two.jpg",
                "https://cdn.pokoin.com/user-photos/listing/uid1/three.png",
                "https://api.pokoin.com/api/user-photos/listing/uid1/four.jpg",
                "https://api.pokoin.com/api/user-photos/listing/uid1/four.jpg",
            ]
        });
        assert_eq!(
            extract_listing_photo_urls(&listing),
            vec![
                "https://api.pokoin.com/api/user-photos/listing/uid1/one.jpg".to_string(),
                "https://cdn.pokoin.com/user-photos/listing/uid1/three.png".to_string(),
            ],
            "the relative path is absoluteised, the foreign URL dropped, and the cap held"
        );
        let foreign = json!({"photoUrls": ["https://evil.example/a.jpg"]});
        assert!(extract_listing_photo_urls(&foreign).is_empty());
        assert!(extract_listing_photo_urls(&json!([])).is_empty());
        let not_an_array = json!({"photo_urls": "not-an-array"});
        assert!(extract_listing_photo_urls(&not_an_array).is_empty());
    }
}
