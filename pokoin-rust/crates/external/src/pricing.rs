//! The MyPokoin pricer's rules: named strategies, pricing groups and the
//! reprice plan. Pure functions, no I/O. `market/src/pricer.js` states the
//! same rules for the web; keep the two in step (docs/PRICING.md, "Pricer").
//!
//! - A **strategy** (`users/{uid}.pricingStrategies`) is a named rule for how
//!   to price: a market number (`source`, `basis`, `feeExclusive`, and on
//!   CardTrader offers the `zeroOnly` CardTrader Zero restriction), an
//!   `action` (match, undercut, premium by `amountPct` % and `amountPkn`),
//!   `rounding`, a floor (`minPkn`, which never acts under 4 PKN) and
//!   `activatePaused`. Names are unique per
//!   seller, ignoring case. Strategies have no scope any more: the seller
//!   picks the listings by putting them in a group.
//! - A **pricing group** (`seller_pricing_groups`, scripts/sql/138) is a named
//!   set of hand-picked listings priced by one strategy, optionally every day
//!   (`autoDaily`). A listing is in at most one group.

#![allow(clippy::result_large_err)]

use serde_json::{json, Map, Value};

use crate::ct_fees::{floor_price_rounded, Channel, Rounding, MAX_ASK_PKN, SCALE};
use crate::error::{clean_text, f64_field, ApiError, ApiResult};
pub use crate::price_check::Match;

/// Where a strategy's market number comes from (market/src/pricer.js
/// `PRICER_SOURCES`; docs/PRICING.md "Price sources").
pub const SOURCES: [&str; 5] = [
    "cardtrader",
    "pokoin",
    "cardmarket",
    "cardmarketoffers",
    "tcgplayer",
];
pub const ACTIONS: [&str; 3] = ["match", "undercut", "premium"];
pub const STRATEGY_ICONS: [&str; 8] = [
    "auto", "bolt", "tag", "trend", "shield", "crown", "flame", "sparkle",
];
const STRATEGY_COLORS: [&str; 8] = [
    "gold", "cyan", "emerald", "violet", "coral", "amber", "indigo", "teal",
];
const ROUNDINGS: [&str; 4] = ["none", "integer", "down", "up"];
/// What a CardTrader or Pokoin strategy prices from: the current offers (on
/// CardTrader narrowed by the `match` toggles; on Pokoin the cheapest ask) or
/// the sold median. Strategies saved before 2026-11-05 had `matched` (all
/// toggles on) and `cheapest` (all off); both read as `offers`.
pub const BASES: [&str; 2] = ["offers", "sold"];
/// Cardmarket's price-guide columns: trend, the lowest ask, and the average
/// sale price over 1, 7 and 30 days.
pub const CARDMARKET_BASES: [&str; 5] = ["trend", "low", "avg1", "avg7", "avg30"];
/// The two kinds of seller Cardmarket separates, as our own walk of its
/// listing pages recorded them: a professional (or powerseller) and a private
/// one. The guide cannot tell them apart.
pub const CARDMARKET_OFFER_BASES: [&str; 3] = ["pro", "private", "all"];
/// TCGplayer's prices (USD, converted at the day's ECB rate): market price,
/// the lowest listing and the mid price.
pub const TCGPLAYER_BASES: [&str; 3] = ["market", "low", "mid"];
/// The pricer's display and input currencies (market/src/pricer.js
/// `PRICER_CURRENCIES`): two-decimal currencies the ECB reference rates cover.
/// PKN stays the unit of the comps, the storage and the listing writes.
pub const CURRENCIES: [&str; 14] = [
    "EUR", "USD", "GBP", "DKK", "SEK", "NOK", "PLN", "CZK", "CHF", "HUF", "RON", "BGN", "CAD",
    "AUD",
];
/// The rules a strategy was saved under. Before 2 (2026-11-07) a `sold`
/// strategy ignored the toggles and a Pokoin `sold` one priced from
/// CardTrader's sold median; `upgrade_stored_strategy` keeps those prices.
pub const RULES_VERSION: u64 = 2;
/// The scope a strategy had before groups (kept as `legacyScope` and
/// turned into a group once, `migrate_strategies`).
pub const LEGACY_STATUSES: [&str; 3] = ["", "active", "paused"];
pub const MAX_STRATEGIES: usize = 50;
pub const MAX_GROUPS: usize = 200;

fn number_or(value: Option<f64>, fallback: f64, min: f64, max: f64) -> f64 {
    match value {
        Some(n) if n.is_finite() => n.clamp(min, max),
        _ => fallback,
    }
}

fn word(value: &Value, key: &str, max: usize) -> String {
    clean_text(value.get(key).and_then(Value::as_str), max).to_lowercase()
}

fn new_id(prefix: &str) -> String {
    let mut rng = rand::thread_rng();
    format!(
        "{prefix}_{}{}",
        crate::time_util::now_ms().max(0) as u64,
        crate::crypto::random_secret(4, &mut rng)
    )
}

/// The same name, ignoring case and outer space.
fn same_name(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

fn name_taken(name: &str, id: &str, others: &[Value]) -> bool {
    others.iter().any(|other| {
        other.get("id").and_then(Value::as_str) != Some(id)
            && same_name(
                other.get("name").and_then(Value::as_str).unwrap_or(""),
                name,
            )
    })
}

fn kept_text(input: &Value, existing: &Value, key: &str, max: usize) -> String {
    let provided = clean_text(input.get(key).and_then(Value::as_str), max);
    if !provided.is_empty() {
        return provided;
    }
    clean_text(existing.get(key).and_then(Value::as_str), max)
}

/// The scope fields of a strategy saved before groups, or `None` when it
/// had none (it priced every listing) or was switched off.
pub fn legacy_scope(strategy: &Value) -> Option<Value> {
    if let Some(scope) = strategy
        .get("legacyScope")
        .filter(|scope| scope.is_object())
    {
        return Some(scope.clone());
    }
    if strategy.get("enabled") == Some(&Value::Bool(false)) {
        return None;
    }
    let game = clean_text(strategy.get("game").and_then(Value::as_str), 40).to_lowercase();
    let status = word(strategy, "status", 12);
    let condition = clean_text(strategy.get("condition").and_then(Value::as_str), 8).to_uppercase();
    let language = clean_text(strategy.get("language").and_then(Value::as_str), 8).to_uppercase();
    let status = if LEGACY_STATUSES.contains(&status.as_str()) {
        status
    } else {
        String::new()
    };
    if game.is_empty() && status.is_empty() && condition.is_empty() && language.is_empty() {
        return None;
    }
    let game = if game.is_empty() {
        game
    } else {
        crate::db::normalize_game(&game)
    };
    Some(json!({ "game": game, "status": status, "condition": condition, "language": language }))
}

/// Does a pre-groups scope take this listing row? (The old
/// `pricerMatches`, used once to fill the group a scoped strategy becomes.)
pub fn legacy_scope_matches(scope: &Value, row: &Value) -> bool {
    let text = |value: &Value, keys: &[&str]| {
        keys.iter()
            .find_map(|key| value.get(*key).and_then(Value::as_str))
            .unwrap_or("")
            .trim()
            .to_string()
    };
    let status = text(row, &["status"]).to_lowercase();
    if status != "active" && status != "paused" {
        return false;
    }
    let want = |key: &str| text(scope, &[key]);
    let game = text(row, &["marketplace_game", "marketplaceGame"]).to_lowercase();
    let game = if game.is_empty() {
        "pokemon".to_string()
    } else {
        game
    };
    if !want("game").is_empty() && want("game").to_lowercase() != game {
        return false;
    }
    if !want("status").is_empty() && want("status").to_lowercase() != status {
        return false;
    }
    let condition = text(row, &["condition"]).to_uppercase();
    let condition = if condition.is_empty() {
        "NM".to_string()
    } else {
        condition
    };
    if !want("condition").is_empty() && want("condition").to_uppercase() != condition {
        return false;
    }
    if !want("language").is_empty()
        && want("language").to_uppercase() != text(row, &["language"]).to_uppercase()
    {
        return false;
    }
    true
}

/// Validate + normalize one strategy. `existing` is the stored one on an
/// edit (id, createdAt, legacyScope are kept); `others` the seller's other
/// strategies (names are unique). Unknown keys, and the old scope fields, are
/// not stored.
pub fn sanitize_strategy(
    input: &Value,
    existing: Option<&Value>,
    others: &[Value],
    now_iso: &str,
) -> ApiResult<Value> {
    let existing = existing.unwrap_or(&Value::Null);
    let id = {
        let id = kept_text(input, existing, "id", 40);
        if id.is_empty() {
            new_id("st")
        } else {
            id
        }
    };
    let name = clean_text(input.get("name").and_then(Value::as_str), 80);
    if name.is_empty() {
        return Err(
            ApiError::bad_request("Strategy name is required.").with_code("strategy_name_required")
        );
    }
    if name_taken(&name, &id, others) {
        return Err(
            ApiError::conflict(format!("You already have a strategy named “{name}”."))
                .with_code("strategy_name_taken"),
        );
    }
    let source = word(input, "source", 20);
    if !SOURCES.contains(&source.as_str()) {
        return Err(ApiError::bad_request(
            "Pricer source must be cardtrader, pokoin, cardmarket, cardmarketoffers or tcgplayer.",
        ));
    }
    let action = word(input, "action", 20);
    if !ACTIONS.contains(&action.as_str()) {
        return Err(ApiError::bad_request(
            "Strategy action must be match, undercut or premium.",
        ));
    }
    let rounding = word(input, "rounding", 20);
    let rounding = if ROUNDINGS.contains(&rounding.as_str()) {
        rounding
    } else {
        "none".to_string()
    };
    let raw_basis = word(input, "basis", 20);
    let basis = basis_for(&source, &raw_basis).to_string();
    let toggles = match_of(input, &raw_basis);
    let created_at = {
        let created = clean_text(existing.get("createdAt").and_then(Value::as_str), 40);
        if !created.is_empty() {
            created
        } else {
            let provided = clean_text(input.get("createdAt").and_then(Value::as_str), 40);
            if provided.is_empty() {
                now_iso.to_string()
            } else {
                provided
            }
        }
    };
    let mut out = Map::new();
    out.insert("id".into(), json!(id));
    out.insert("name".into(), json!(name));
    out.insert("source".into(), json!(source));
    out.insert("basis".into(), json!(basis));
    // CardTrader Zero sellers only: the setting exists on a CardTrader
    // "current offers" strategy, and reads as false anywhere else.
    // `zeroSeller` picks which CardTrader Zero tier to price from:
    // `"all"` (cheapest Zero offer across pro + normal, works across all TCGs),
    // `"pro"` (professional Zero, legacy default), or `"normal"` (private Zero).
    let is_zero_only = source == "cardtrader"
        && basis == "offers"
        && input.get("zeroOnly") == Some(&Value::Bool(true));
    let raw_zero_seller = word(input, "zeroSeller", 20);
    let zero_seller_tier = if !is_zero_only {
        "pro"
    } else if raw_zero_seller == "all" {
        "all"
    } else if raw_zero_seller == "normal" {
        "normal"
    } else {
        "pro"
    };
    out.insert("zeroOnly".into(), json!(is_zero_only));
    out.insert("zeroSeller".into(), json!(zero_seller_tier));
    out.insert("match".into(), match_json(toggles));
    // Fee-exclusive unless the seller asks for the CardTrader ask itself.
    out.insert(
        "feeExclusive".into(),
        json!(input.get("feeExclusive") != Some(&Value::Bool(false))),
    );
    out.insert("action".into(), json!(action));
    out.insert(
        "amountPct".into(),
        json!(round4(number_or(
            f64_field(input, &["amountPct"]),
            0.0,
            0.0,
            90.0
        ))),
    );
    out.insert(
        "amountPkn".into(),
        json!(round2(number_or(
            f64_field(input, &["amountPkn"]),
            0.0,
            0.0,
            1_000_000.0
        ))),
    );
    out.insert("rounding".into(), json!(rounding));
    out.insert(
        "minPkn".into(),
        json!(round2(number_or(
            f64_field(input, &["minPkn"]),
            0.0,
            0.0,
            1_000_000.0
        ))),
    );
    out.insert(
        "activatePaused".into(),
        json!(input.get("activatePaused") == Some(&Value::Bool(true))),
    );
    let raw_icon = word(input, "icon", 20);
    let icon = if STRATEGY_ICONS.contains(&raw_icon.as_str()) {
        raw_icon
    } else {
        let kept = clean_text(existing.get("icon").and_then(Value::as_str), 20).to_lowercase();
        if STRATEGY_ICONS.contains(&kept.as_str()) {
            kept
        } else {
            "auto".to_string()
        }
    };
    if icon != "auto" {
        out.insert("icon".into(), json!(icon));
    }
    let raw_color = word(input, "color", 20);
    let color = if STRATEGY_COLORS.contains(&raw_color.as_str()) {
        raw_color
    } else if input.get("color").and_then(Value::as_str) == Some("") {
        String::new()
    } else {
        let kept = clean_text(existing.get("color").and_then(Value::as_str), 20).to_lowercase();
        if STRATEGY_COLORS.contains(&kept.as_str()) {
            kept
        } else {
            String::new()
        }
    };
    if !color.is_empty() {
        out.insert("color".into(), json!(color));
    }
    if let Some(scope) = existing
        .get("legacyScope")
        .filter(|scope| scope.is_object())
    {
        out.insert("legacyScope".into(), scope.clone());
    }
    out.insert("rules".into(), json!(RULES_VERSION));
    out.insert("createdAt".into(), json!(created_at));
    out.insert("updatedAt".into(), json!(now_iso));
    Ok(Value::Object(out))
}

/// A source's bases, its default first.
pub fn source_bases(source: &str) -> &'static [&'static str] {
    match source {
        "cardmarket" => &CARDMARKET_BASES,
        "cardmarketoffers" => &CARDMARKET_OFFER_BASES,
        "tcgplayer" => &TCGPLAYER_BASES,
        _ => &BASES,
    }
}

/// `raw` if it is one of `source`'s bases, else that source's default (an
/// old `matched` / `cheapest` reads as `offers`).
pub fn basis_for(source: &str, raw: &str) -> &'static str {
    let bases = source_bases(source);
    bases
        .iter()
        .copied()
        .find(|basis| *basis == raw)
        .unwrap_or(bases[0])
}

/// The toggles a source's data can honour for a basis (`sourceSwitches`):
/// CardTrader knows every detail of its offers and sales, and so does our own
/// walk of Cardmarket's listing pages; Pokoin's sales carry condition and
/// language (its cheapest ask is any copy); Cardmarket's guide splits regular
/// and foil only; TCGplayer prices each finish and 1st edition but has no
/// condition or language. A toggle the source cannot honour stays saved and
/// reads as off.
pub fn source_switches(source: &str, basis: &str) -> Match {
    match (source, basis) {
        ("pokoin", "sold") => Match {
            condition: true,
            language: true,
            ..Match::ANY
        },
        ("pokoin", _) => Match::ANY,
        ("cardmarket", _) => Match {
            finish: true,
            ..Match::ANY
        },
        ("tcgplayer", _) => Match {
            finish: true,
            first_edition: true,
            ..Match::ANY
        },
        _ => Match::EXACT,
    }
}

/// The toggles that count for this strategy: its own, less the ones its
/// source cannot honour.
pub fn effective_match(strategy: &Value) -> Match {
    let (source, basis) = source_and_basis(strategy);
    let (m, can) = (strategy_match(strategy), source_switches(source, basis));
    Match {
        condition: m.condition && can.condition,
        language: m.language && can.language,
        finish: m.finish && can.finish,
        first_edition: m.first_edition && can.first_edition,
    }
}

/// A stored strategy's source (unknown: CardTrader) and basis.
pub fn source_and_basis(strategy: &Value) -> (&'static str, &'static str) {
    let raw = word(strategy, "source", 20);
    let source = SOURCES
        .iter()
        .copied()
        .find(|known| *known == raw)
        .unwrap_or("cardtrader");
    (source, basis_for(source, &word(strategy, "basis", 20)))
}

/// Does this strategy price only from CardTrader Zero sellers? Only a
/// CardTrader "current offers" strategy has the setting: on any other rule a
/// stored `true` reads as off, so nothing else ever asks for the Zero maps
/// (`strategy_comp`).
pub fn zero_only(strategy: &Value) -> bool {
    let (source, basis) = source_and_basis(strategy);
    source == "cardtrader"
        && basis == "offers"
        && strategy.get("zeroOnly") == Some(&Value::Bool(true))
}

/// Which CardTrader Zero seller tier a `zeroOnly` strategy prices from:
/// `"all"` (cheapest Zero offer across pro + normal), `"pro"` (professional
/// Zero, legacy default), or `"normal"` (normal/private Zero sellers).
pub fn zero_seller(strategy: &Value) -> &'static str {
    if !zero_only(strategy) {
        return "pro";
    }
    match word(strategy, "zeroSeller", 20).as_str() {
        "all" => "all",
        "normal" => "normal",
        _ => "pro",
    }
}

fn zero_match_key(strategy: &Value) -> &'static str {
    match zero_seller(strategy) {
        "all" => "ctMatchZeroAll",
        "normal" => "ctMatchZeroNormal",
        _ => "ctMatchZero",
    }
}

/// A strategy as stored before groups, read back: the rule is kept, its
/// scope (if any) moves to `legacyScope`, and a missing or duplicate name
/// gets a readable unique one. Never fails, so an old document always reads.
pub fn upgrade_stored_strategy(stored: &Value, earlier: &[Value], now_iso: &str) -> Value {
    let mut input = stored.clone();
    if !SOURCES.contains(&word(stored, "source", 20).as_str()) {
        input["source"] = json!("cardtrader");
    }
    if !ACTIONS.contains(&word(stored, "action", 20).as_str()) {
        input["action"] = json!("match");
    }
    // Saved before RULES_VERSION 2: a sold median ignored the toggles (the
    // `""` sold entry is that median), and Pokoin's "sold" was CardTrader's.
    if stored.get("rules").and_then(Value::as_u64).unwrap_or(1) < RULES_VERSION
        && word(stored, "basis", 20) == "sold"
    {
        if word(stored, "source", 20) == "pokoin" {
            input["source"] = json!("cardtrader");
        }
        input["match"] = match_json(Match::ANY);
    }
    let base = clean_text(stored.get("name").and_then(Value::as_str), 74);
    let base = if base.is_empty() {
        "Strategy".to_string()
    } else {
        base
    };
    let id = clean_text(stored.get("id").and_then(Value::as_str), 40);
    let mut name = base.clone();
    let mut n = 2;
    while name_taken(&name, &id, earlier) {
        name = format!("{base} ({n})");
        n += 1;
    }
    input["name"] = json!(name);
    let mut existing = json!({ "id": stored.get("id"), "createdAt": stored.get("createdAt") });
    if let Some(scope) = legacy_scope(stored) {
        existing["legacyScope"] = scope;
    }
    let updated_at = clean_text(stored.get("updatedAt").and_then(Value::as_str), 40);
    let when = if updated_at.is_empty() {
        now_iso
    } else {
        updated_at.as_str()
    };
    sanitize_strategy(&input, Some(&existing), earlier, when)
        .expect("an upgraded strategy has a unique name, a source and an action")
}

/// `sanitizeSettings` — `{ defaultSource, autoMarketColumn, currency }`.
/// `currency` is what the pricer shows and accepts; an unknown one reads EUR.
pub fn sanitize_settings(input: Option<&Value>) -> Value {
    let raw = input.unwrap_or(&Value::Null);
    let source = word(raw, "defaultSource", 20);
    let default_source = if SOURCES.contains(&source.as_str()) {
        source
    } else {
        "cardtrader".to_string()
    };
    let currency = word(raw, "currency", 3).to_uppercase();
    let currency = if CURRENCIES.contains(&currency.as_str()) {
        currency
    } else {
        "EUR".to_string()
    };
    json!({
        "defaultSource": default_source,
        "autoMarketColumn": raw.get("autoMarketColumn") == Some(&Value::Bool(true)),
        "currency": currency,
    })
}

/// Validate + normalize one pricing group: `{ id, name, strategyId,
/// autoDaily }`. The strategy must be one of the seller's; names are unique.
pub fn sanitize_group(
    input: &Value,
    existing: Option<&Value>,
    strategies: &[Value],
    others: &[Value],
) -> ApiResult<Value> {
    let existing = existing.unwrap_or(&Value::Null);
    let id = {
        let id = kept_text(input, existing, "id", 40);
        if id.is_empty() {
            new_id("pg")
        } else {
            id
        }
    };
    let name = clean_text(input.get("name").and_then(Value::as_str), 80);
    if name.is_empty() {
        return Err(
            ApiError::bad_request("Group name is required.").with_code("group_name_required")
        );
    }
    if name_taken(&name, &id, others) {
        return Err(
            ApiError::conflict(format!("You already have a group named “{name}”."))
                .with_code("group_name_taken"),
        );
    }
    let strategy_id = kept_text(input, existing, "strategyId", 40);
    if !strategies
        .iter()
        .any(|s| s.get("id").and_then(Value::as_str) == Some(strategy_id.as_str()))
    {
        return Err(
            ApiError::bad_request("Pick one of your strategies for this group.")
                .with_code("pricing_strategy_unknown"),
        );
    }
    let auto_daily = match input.get("autoDaily") {
        Some(Value::Bool(on)) => *on,
        _ => existing.get("autoDaily") == Some(&Value::Bool(true)),
    };
    Ok(json!({ "id": id, "name": name, "strategyId": strategy_id, "autoDaily": auto_daily }))
}

fn positive(value: Option<&Value>) -> Option<f64> {
    let number = value?.as_f64()?;
    (number.is_finite() && number > 0.0).then_some(number)
}

/// The `match` toggles of a strategy (or of an edit): the `match` object when
/// there is one (a toggle not sent is on), else from a basis saved before the
/// toggles (`cheapest`: all off; anything else: all on, the exact copy).
fn match_of(input: &Value, raw_basis: &str) -> Match {
    match input.get("match").filter(|m| m.is_object()) {
        Some(m) => {
            let on = |key: &str| m.get(key) != Some(&Value::Bool(false));
            Match {
                condition: on("condition"),
                language: on("language"),
                finish: on("finish"),
                first_edition: on("firstEdition"),
            }
        }
        None if raw_basis == "cheapest" => Match::ANY,
        None => Match::EXACT,
    }
}

/// Which attributes a strategy's CardTrader offers must share with the listing.
pub fn strategy_match(strategy: &Value) -> Match {
    match_of(strategy, &word(strategy, "basis", 20))
}

fn match_json(m: Match) -> Value {
    json!({ "condition": m.condition, "language": m.language, "finish": m.finish, "firstEdition": m.first_edition })
}

/// The toggles in words: "all exact", "any copy", or "same condition and language".
pub fn match_summary(m: Match) -> String {
    if m == Match::EXACT {
        return "all exact".into();
    }
    if m == Match::ANY {
        return "any copy".into();
    }
    let names: Vec<&str> = [
        (m.condition, "condition"),
        (m.language, "language"),
        (m.finish, "finish"),
        (m.first_edition, "1st edition"),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, name)| *name)
    .collect();
    match names.split_last() {
        Some((last, [])) => format!("same {last}"),
        Some((last, rest)) => format!("same {} and {last}", rest.join(", ")),
        None => "any copy".into(),
    }
}

/// The market number a strategy starts from, in PKN (`strategyComp`): a
/// price-check comp's fee-exclusive number, or the CardTrader ask when the
/// strategy is not fee-exclusive (an answer without the ask: the net either
/// way). CardTrader offers come from the comp's `ctMatch` entry of the
/// strategy's toggles (no entry: no such offer), or — on a `zeroOnly` strategy
/// — from the same key of `ctMatchZero`, the offers that ship through CardTrader
/// Zero (no entry: no price, never the general offer). An answer from before
/// `ctMatch` only knows the exact copy and the cheapest one. Pokoin offers:
/// the cheapest Pokoin ask, else CardTrader's sold median. Every other
/// number comes from the comp's `sources[source][basis]` entry under the key
/// of the toggles the source honours (`effective_match`); an answer from
/// before `sources` has only CardTrader's sold median, toggles ignored.
pub fn strategy_comp(comp: &Value, strategy: &Value) -> Option<f64> {
    strategy_comp_space(comp, strategy).map(|(amount, _)| amount)
}

/// One comp entry's two numbers as the rule reads them, and whether the number
/// the rule takes is the CardTrader ask: a fee-exclusive rule takes the net and
/// only ever the net, a rule with `feeExclusive: false` takes the ask and falls
/// back to the net when an answer from before `grossPkn` carries none.
fn choose_space(
    fee_exclusive: bool,
    net: Option<&Value>,
    gross: Option<&Value>,
) -> Option<(f64, bool)> {
    if fee_exclusive {
        return positive(net).map(|amount| (amount, false));
    }
    match (positive(gross), positive(net)) {
        (Some(amount), _) => Some((amount, true)),
        (None, Some(amount)) => Some((amount, false)),
        (None, None) => None,
    }
}

/// [`strategy_comp`], and whether that number is a CardTrader *ask* (an entry's
/// `grossPkn`) rather than what the seller nets. A rule with `feeExclusive:
/// false` prices from the ask, and only the ask-space answer has to come back
/// to net space before it becomes a `price_pkn`.
pub fn strategy_comp_space(comp: &Value, strategy: &Value) -> Option<(f64, bool)> {
    let fee_exclusive = strategy.get("feeExclusive") != Some(&Value::Bool(false));
    let sold = || {
        choose_space(
            fee_exclusive,
            comp.get("soldMedianPkn"),
            comp.get("soldMedianGrossPkn"),
        )
    };
    let (source, basis) = source_and_basis(strategy);
    let key = effective_match(strategy).key();
    // `None`: an answer from before the `sources` block.
    let from_sources = || -> Option<Option<(f64, bool)>> {
        let sources = comp.get("sources").filter(|sources| sources.is_object())?;
        if source == "cardmarketoffers" && basis == "all" {
            let cm = sources.get(source)?;
            let pick = |tier: &str| {
                cm.get(tier)
                    .and_then(|by_key| by_key.get(&key))
                    .and_then(|entry| {
                        choose_space(fee_exclusive, entry.get("pkn"), entry.get("grossPkn"))
                    })
                    .map(|(amount, _)| amount)
            };
            let best = match (pick("pro"), pick("private")) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            return Some(best.map(|amount| (amount, false)));
        }
        Some(
            sources
                .get(source)
                .and_then(|by_basis| by_basis.get(basis))
                .and_then(|by_key| by_key.get(&key))
                .and_then(|entry| {
                    choose_space(fee_exclusive, entry.get("pkn"), entry.get("grossPkn"))
                }),
        )
    };
    match (source, basis) {
        ("pokoin", "offers") => {
            return positive(comp.get("pokoinCheapestPkn"))
                .map(|amount| (amount, false))
                .or_else(sold);
        }
        ("cardtrader", "sold") => return from_sources().unwrap_or_else(sold),
        ("cardtrader", _) => {}
        _ => return from_sources().flatten(),
    }
    let m = strategy_match(strategy);
    if zero_only(strategy) {
        // A zero-only strategy reads the chosen Zero map (`ctMatchZero` for pro
        // Zero, `ctMatchZeroNormal` for normal Zero) and nothing else: no entry
        // (or no map at all) means no Zero offer, so no price.
        return comp
            .get(zero_match_key(strategy))
            .and_then(Value::as_object)
            .and_then(|map| map.get(&m.key()))
            .and_then(|entry| {
                choose_space(fee_exclusive, entry.get("pkn"), entry.get("grossPkn"))
            });
    }
    if let Some(map) = comp.get("ctMatch").and_then(Value::as_object) {
        return map.get(&m.key()).and_then(|entry| {
            choose_space(fee_exclusive, entry.get("pkn"), entry.get("grossPkn"))
        });
    }
    match m {
        Match::EXACT => choose_space(
            fee_exclusive,
            comp.get("ctMatchedPkn"),
            comp.get("ctMatchedGrossPkn"),
        ),
        Match::ANY => choose_space(
            fee_exclusive,
            comp.get("ctCheapestPkn"),
            comp.get("ctCheapestGrossPkn"),
        ),
        _ => None,
    }
}

/// Whether a rule's market number is the competitor's CardTrader ask rather
/// than what the seller nets: a CardTrader rule with `feeExclusive: false` whose
/// comp entry carried a `grossPkn`. A Cardmarket or TCGplayer number has no
/// commission to come back from, and an answer without `grossPkn` is already the
/// net.
pub fn comp_in_ask_space(comp: &Value, strategy: &Value) -> bool {
    source_and_basis(strategy).0 == "cardtrader"
        && strategy.get("feeExclusive") == Some(&Value::Bool(false))
        && strategy_comp_space(comp, strategy).is_some_and(|(_, gross)| gross)
}

fn rounding_of(strategy: &Value) -> Rounding {
    match strategy.get("rounding").and_then(Value::as_str) {
        Some("integer") => Rounding::Nearest,
        Some("down") => Rounding::Down,
        Some("up") => Rounding::Up,
        _ => Rounding::Exact,
    }
}

/// Minimum undercut step: 1 euro cent (2 PKN) so an `undercut` strategy
/// always lands strictly below the competitor's ask regardless of rounding
/// or small percentage calculations (unless `minPkn` floor overrides).
const MIN_UNDERCUT_PKN: f64 = 2.0;

/// The lowest price anything automatic writes: 4 PKN, two euro cents. 1 PKN is
/// half a cent, so a cheaper price cannot even be shown in money. A strategy's
/// stored `minPkn` below it keeps its value and behaves as this, a new strategy
/// starts here, and every other writer of a price nobody typed floors at it
/// (`lowest_auto_price`, `lowest_auto_price_cents`). The same number in
/// `pricer.js` (`LOWEST_AUTO_PRICE_PKN`).
pub const LOWEST_AUTO_PRICE_PKN: f64 = 4.0;

/// The floor a strategy respects: its own `minPkn`, never under
/// [`LOWEST_AUTO_PRICE_PKN`] (`pricer.js` `strategyFloor`).
fn strategy_floor(strategy: &Value) -> f64 {
    number_or(f64_field(strategy, &["minPkn"]), 0.0, 0.0, 1_000_000.0).max(LOWEST_AUTO_PRICE_PKN)
}

/// One automatic Pokoin price, whole PKN and never below
/// [`LOWEST_AUTO_PRICE_PKN`]: the CardTrader import and link price net of the
/// fee (`cardtrader::sync::net_product_prices`, `jobs::net_prices::target_pkn`),
/// the price store's listing reference the two nightly jobs read
/// (`facet_store::listing_price`) and the pro-floor reprice
/// (`jobs::reprice::plan_row_for`). A price a person typed never comes here, and
/// neither does an ask Pokoin writes to CardTrader itself.
pub fn lowest_auto_price(pkn: f64) -> f64 {
    pkn.round().max(LOWEST_AUTO_PRICE_PKN)
}

/// [`lowest_auto_price`] for a quote answered in euro cents (2 PKN = 1 cent),
/// the same two cents: `seller_api::facet_quote` and the Card Rails floors.
pub fn lowest_auto_price_cents(cents: f64) -> i64 {
    let floor = (LOWEST_AUTO_PRICE_PKN / crate::ct_fees::PKN_PER_CENT as f64) as i64;
    (cents.round() as i64).max(floor)
}

/// Target PKN for a comp under this strategy: undercut or premium, then the
/// rounding and the floor in the verified integer core
/// (`ct_fees::floor_price_rounded`), then cents. The floor is the strategy's
/// `minPkn` and never less than [`LOWEST_AUTO_PRICE_PKN`], so a comp that exists
/// always gives a price: `None` for no comp or a comp beyond the proofs' range.
pub fn evaluate_strategy_target(comp_pkn: Option<f64>, strategy: &Value) -> Option<f64> {
    let comp =
        comp_pkn.filter(|comp| comp.is_finite() && *comp > 0.0 && *comp <= MAX_ASK_PKN as f64)?;
    let pct = number_or(f64_field(strategy, &["amountPct"]), 0.0, 0.0, 90.0);
    let flat = number_or(f64_field(strategy, &["amountPkn"]), 0.0, 0.0, 1_000_000.0);
    let action = strategy.get("action").and_then(Value::as_str);
    let target = match action {
        Some("undercut") => (comp * (1.0 - pct / 100.0) - flat).min(comp - MIN_UNDERCUT_PKN),
        Some("premium") => comp * (1.0 + pct / 100.0) + flat,
        _ => comp,
    };
    let floor = strategy_floor(strategy);
    let scaled = |pkn: f64| (pkn * SCALE as f64).round() as i128;
    let floor_scaled = scaled(floor);
    let mut result = floor_price_rounded(scaled(target), rounding_of(strategy), floor_scaled);
    if action == Some("undercut") && result > floor_scaled {
        let max_undercut_scaled = scaled(comp - MIN_UNDERCUT_PKN);
        if result > max_undercut_scaled {
            result = max_undercut_scaled.max(floor_scaled);
        }
    }
    // `floor_scaled` is at least 4 PKN, so a comp always lands on a price; the
    // undercut step above never goes under it either.
    Some(round2(result as f64 / SCALE as f64))
}

/// What the plan does with one listing (`planReprice`).
#[derive(Clone, Debug, PartialEq)]
pub enum PlanOutcome {
    /// Not a live or paused listing: never repriced.
    Skipped,
    /// No market number for it: counted, never guessed.
    NoComp,
    /// Already at the target (and not to be put on sale).
    Unchanged,
    Change {
        current: f64,
        comp_pkn: f64,
        target: f64,
        activate: bool,
    },
}

/// One listing row (snake or camel case) against its comp.
pub fn plan_row(row: &Value, comp: Option<&Value>, strategy: &Value) -> PlanOutcome {
    let status = row
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("active")
        .to_lowercase();
    if status != "active" && status != "paused" {
        return PlanOutcome::Skipped;
    }
    let Some(comp_pkn) = comp.and_then(|comp| strategy_comp(comp, strategy)) else {
        return PlanOutcome::NoComp;
    };
    let Some(target) = evaluate_strategy_target(Some(comp_pkn), strategy) else {
        return PlanOutcome::NoComp;
    };
    let current = ["price_pkn", "pricePkn"]
        .iter()
        .find_map(|key| f64_field(row, &[key]))
        .filter(|price| price.is_finite())
        .unwrap_or(0.0);
    let activate = strategy.get("activatePaused") == Some(&Value::Bool(true)) && status == "paused";
    if (target - current).abs() < 0.01 && !activate {
        return PlanOutcome::Unchanged;
    }
    PlanOutcome::Change {
        current,
        comp_pkn,
        target,
        activate,
    }
}

/// [`plan_row`] for the seller's CardTrader channel.
///
/// A `feeExclusive: false` CardTrader rule undercuts the competitor's *ask*, so
/// its target is in ask space while `price_pkn` is what the seller *nets* — the
/// push grosses the commission back up
/// (`ct_fees::FeeRule::gross_at`, `cardtrader::push::ct_ask_eur`) and lands the
/// listing at or above the competitor. The target is converted back to net space
/// at the seller's channel, so the listed ask stays strictly under the
/// competitor's. With no channel (the seller has no CardTrader profile, so there
/// is no push) the plan is left as [`plan_row`] states it.
pub fn plan_row_for_channel(
    row: &Value,
    comp: Option<&Value>,
    strategy: &Value,
    channel: Option<Channel>,
) -> PlanOutcome {
    let outcome = plan_row(row, comp, strategy);
    let change = match &outcome {
        PlanOutcome::Change {
            current,
            comp_pkn,
            target,
            activate,
        } => Some((*current, *comp_pkn, *target, *activate)),
        _ => None,
    };
    let Some((current, comp_pkn, target, activate)) = change else {
        return outcome;
    };
    let priced = comp.is_some_and(|comp| comp_in_ask_space(comp, strategy));
    let net_ask = channel
        .filter(|_| priced)
        .and_then(|channel| crate::ct_fees::rule().net_ask(target, channel));
    let Some(net_ask) = net_ask else {
        return PlanOutcome::Change {
            current,
            comp_pkn,
            target,
            activate,
        };
    };
    if (net_ask - current).abs() < 0.01 && !activate {
        return PlanOutcome::Unchanged;
    }
    PlanOutcome::Change {
        current,
        comp_pkn,
        target: net_ask,
        activate,
    }
}

/// Which of the comp's `sourceStatus` keys carries the freshness of a rule's
/// start point (`price_sources.rs` `attach`). A CardTrader offer rule and a
/// Pokoin ask rule read the comp's own columns, so they have no key.
fn source_status_key(source: &str, basis: &str) -> Option<&'static str> {
    match (source, basis) {
        ("cardmarket", _) => Some("cardmarket"),
        ("cardmarketoffers", _) => Some("cardmarketoffers"),
        ("tcgplayer", _) => Some("tcgplayer"),
        ("cardtrader", "sold") => Some("cardtraderSold"),
        ("pokoin", "sold") => Some("pokoinSold"),
        _ => None,
    }
}

/// `available | empty | unavailable | unconfigured` for the rule's start point,
/// or `None` when the comp carries no status for it.
fn source_status<'a>(comp: Option<&'a Value>, source: &str, basis: &str) -> Option<&'a str> {
    let key = source_status_key(source, basis)?;
    comp?.get("sourceStatus")?.get(key)?.as_str()
}

/// The market a source reads, in the words a seller reads it: both Cardmarket
/// sources are Cardmarket, so a note about a card that got no price names the
/// market, not the setting behind it (web: `pricer.js` `priceMarketName`).
fn source_market(source: &str) -> &'static str {
    match source {
        "pokoin" => "Pokoin",
        "cardmarket" | "cardmarketoffers" => "Cardmarket",
        "tcgplayer" => "TCGplayer",
        _ => "CardTrader",
    }
}

/// Why a rule found no number, in the seller's words: `reason` is what the
/// desk shows under the row's price, so it names the market, not the field.
fn no_number_reason(
    source: &str,
    zero_only: bool,
    zero_seller: &str,
    status: Option<&str>,
) -> Option<String> {
    if zero_only {
        return Some(if zero_seller == "normal" {
            "no normal Zero offer for this card".into()
        } else {
            "no Zero offer for this card".into()
        });
    }
    let status = status?;
    let market = source_market(source);
    Some(match status {
        "unavailable" => format!("{market} data is not available right now"),
        "unconfigured" => format!("{market} is not set up"),
        _ => format!("{market} has no price for this card"),
    })
}

/// Why the plan did what it did with one row, for the apply answer: the rule
/// (`source`, `basis`, `zeroOnly`, `zeroSeller`, `matchKey`), the market number it started
/// from with the count of offers behind it (`referencePkn`, `offers`), what it
/// turned that into (`finalPkn`), how current the source was for this card
/// (`sourceStatus`), and `reason` when it found no number. Every number is
/// PKN — the storage unit, never the money a seller reads or types.
pub fn plan_explain(comp: Option<&Value>, strategy: &Value) -> Value {
    let (source, basis) = source_and_basis(strategy);
    let zero_only = zero_only(strategy);
    let zero_seller = zero_seller(strategy);
    let key = effective_match(strategy).key();
    let reference = strategy_comp(comp.unwrap_or(&Value::Null), strategy);
    let status = source_status(comp, source, basis);
    let ct_map = if zero_only {
        zero_match_key(strategy)
    } else {
        "ctMatch"
    };
    let offers = (source == "cardtrader" && basis == "offers")
        .then(|| {
            comp.and_then(|comp| comp.get(ct_map))
                .and_then(Value::as_object)
                .and_then(|map| map.get(&key))
                .and_then(|entry| entry.get("offers").and_then(Value::as_i64))
        })
        .flatten();
    json!({
        "source": source,
        "basis": basis,
        "zeroOnly": zero_only,
        "zeroSeller": zero_only.then_some(zero_seller),
        "matchKey": key,
        "offers": offers,
        "referencePkn": reference,
        "action": strategy.get("action").and_then(Value::as_str).unwrap_or("match"),
        "pct": f64_field(strategy, &["amountPct"]).unwrap_or(0.0),
        "flat": f64_field(strategy, &["amountPkn"]).unwrap_or(0.0),
        "rounding": strategy.get("rounding").and_then(Value::as_str).unwrap_or("none"),
        "minPkn": f64_field(strategy, &["minPkn"]).unwrap_or(0.0),
        "finalPkn": evaluate_strategy_target(reference, strategy),
        "sourceStatus": status,
        "reason": reference
            .is_none()
            .then(|| no_number_reason(source, zero_only, zero_seller, status))
            .flatten(),
    })
}

/// The listing update one change sends.
pub fn plan_update(target: f64, activate: bool) -> Value {
    if activate {
        json!({ "pricePkn": target, "status": "active" })
    } else {
        json!({ "pricePkn": target })
    }
}

/// One line describing a strategy (`pricerSummary`).
pub fn strategy_summary(strategy: &Value) -> String {
    let get = |key: &str| strategy.get(key).and_then(Value::as_str).unwrap_or("");
    let num = |key: &str| f64_field(strategy, &[key]).unwrap_or(0.0);
    let (source, basis) = source_and_basis(strategy);
    let (label, number) = source_words(source, basis);
    let mut parts = vec![label.to_string()];
    // CardTrader's offers read as before: "CardTrader · all exact · …",
    // naming the Zero seller tier when Zero-only is on.
    if source == "cardtrader" && basis == "offers" {
        if zero_only(strategy) {
            parts.push(
                match zero_seller(strategy) {
                    "all" => "Zero · all",
                    "normal" => "Zero · normal",
                    _ => "Zero · pro",
                }
                .to_string(),
            );
        }
    } else {
        parts.push(number.to_string());
    }
    if !(source == "pokoin" && basis == "offers") {
        parts.push(match_summary(effective_match(strategy)));
    }
    if source == "cardtrader" {
        parts.push(
            if strategy.get("feeExclusive") == Some(&Value::Bool(false)) {
                "CardTrader ask"
            } else {
                "net of CardTrader fees"
            }
            .to_string(),
        );
    }
    let flat = |sign: &str| {
        if num("amountPkn") > 0.0 {
            format!(" {sign} {} PKN", trim_number(num("amountPkn")))
        } else {
            String::new()
        }
    };
    match get("action") {
        "undercut" => parts.push(format!(
            "undercut {}%{}",
            trim_number(num("amountPct")),
            flat("−")
        )),
        "premium" => parts.push(format!("+{}%{}", trim_number(num("amountPct")), flat("+"))),
        _ => parts.push("match".into()),
    }
    match get("rounding") {
        "integer" => parts.push("whole PKN".into()),
        "down" => parts.push("rounded down".into()),
        "up" => parts.push("rounded up".into()),
        _ => {}
    }
    if num("minPkn") > 0.0 {
        parts.push(format!("min {} PKN", trim_number(num("minPkn"))));
    }
    parts.join(" · ")
}

/// A source's name and its number in words (`sourceWords`).
pub fn source_words(source: &str, basis: &str) -> (&'static str, &'static str) {
    match (source, basis) {
        ("pokoin", "sold") => ("Pokoin", "sold median (90 days)"),
        ("pokoin", _) => ("Pokoin", "cheapest Pokoin ask"),
        ("cardmarket", "low") => ("Cardmarket", "lowest ask"),
        ("cardmarket", "avg1") => ("Cardmarket", "1-day average"),
        ("cardmarket", "avg7") => ("Cardmarket", "7-day average"),
        ("cardmarket", "avg30") => ("Cardmarket", "30-day average"),
        ("cardmarket", _) => ("Cardmarket", "trend"),
        ("cardmarketoffers", "all") => ("Cardmarket sellers", "cheapest offer (all sellers)"),
        ("cardmarketoffers", "private") => ("Cardmarket sellers", "cheapest private offer"),
        ("cardmarketoffers", _) => ("Cardmarket sellers", "cheapest professional offer"),
        ("tcgplayer", "low") => ("TCGplayer", "lowest listing (USD → EUR)"),
        ("tcgplayer", "mid") => ("TCGplayer", "mid price (USD → EUR)"),
        ("tcgplayer", _) => ("TCGplayer", "market price (USD → EUR)"),
        (_, "sold") => ("CardTrader", "sold median (30 days)"),
        _ => ("CardTrader", "current offers"),
    }
}

fn trim_number(value: f64) -> String {
    let text = format!("{:.2}", value);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn round2(value: f64) -> f64 {
    (value * 100.0).round() / 100.0
}

fn round4(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn now() -> &'static str {
        "2026-11-04T00:00:00.000Z"
    }

    // The Spiderling comp of 2026-10-21: a €0.14 CardTrader ask nets 25.56 PKN.
    fn spiderling() -> Value {
        json!({"ctMatchedPkn": 25.56, "ctMatchedGrossPkn": 28, "ctCheapestPkn": 25.56, "ctCheapestGrossPkn": 28,
               "soldMedianPkn": 30, "soldMedianGrossPkn": 33, "pokoinCheapestPkn": 40})
    }

    #[test]
    fn strategies_are_named_unique_and_have_no_scope() {
        let ok = sanitize_strategy(
            &json!({"name": "Undercut 5%", "source": "cardtrader", "action": "undercut", "amountPct": 5,
                    "game": "riftbound", "condition": "NM", "enabled": false, "junk": 1}),
            None, &[], now(),
        )
        .unwrap();
        assert_eq!(ok["name"], "Undercut 5%");
        assert_eq!(ok["rounding"], "none");
        assert!(ok["id"].as_str().unwrap().starts_with("st_"));
        for gone in ["game", "condition", "status", "language", "enabled", "junk"] {
            assert!(ok.get(gone).is_none(), "{gone} is not stored");
        }
        let err = |input: Value, others: &[Value]| {
            sanitize_strategy(&input, None, others, now()).unwrap_err()
        };
        assert_eq!(
            err(json!({"source": "pokoin", "action": "match"}), &[])
                .code
                .as_deref(),
            Some("strategy_name_required")
        );
        assert_eq!(
            err(
                json!({"name": "x", "source": "ebay", "action": "match"}),
                &[]
            )
            .message,
            "Pricer source must be cardtrader, pokoin, cardmarket, cardmarketoffers or tcgplayer."
        );
        assert_eq!(
            err(
                json!({"name": "x", "source": "pokoin", "action": "nuke"}),
                &[]
            )
            .message,
            "Strategy action must be match, undercut or premium."
        );
        let taken = err(
            json!({"name": " undercut 5% ", "source": "pokoin", "action": "match"}),
            std::slice::from_ref(&ok),
        );
        assert_eq!(
            (taken.status, taken.code.as_deref()),
            (409, Some("strategy_name_taken"))
        );
        // Renaming a strategy to its own name is not a clash.
        let same = sanitize_strategy(
            &json!({"id": ok["id"], "name": "UNDERCUT 5%", "source": "pokoin", "action": "match"}),
            Some(&ok),
            std::slice::from_ref(&ok),
            now(),
        );
        assert!(same.is_ok());
    }

    #[test]
    fn an_edit_keeps_identity_and_clamps() {
        let existing = json!({"id": "st_keep", "createdAt": "2025-01-01T00:00:00.000Z", "legacyScope": {"game": "riftbound"}});
        let out = sanitize_strategy(
            &json!({"name": "Premium", "source": "pokoin", "action": "premium", "amountPct": 999, "amountPkn": -5, "basis": "magic", "feeExclusive": false}),
            Some(&existing), &[], now(),
        )
        .unwrap();
        assert_eq!(
            (out["id"].clone(), out["createdAt"].clone()),
            (json!("st_keep"), json!("2025-01-01T00:00:00.000Z"))
        );
        assert_eq!(
            (out["amountPct"].clone(), out["amountPkn"].clone()),
            (json!(90.0), json!(0.0))
        );
        assert_eq!(
            (
                out["basis"].clone(),
                out["feeExclusive"].clone(),
                out["activatePaused"].clone()
            ),
            (json!("offers"), json!(false), json!(false))
        );
        assert_eq!(
            out["match"],
            json!({"condition": true, "language": true, "finish": true, "firstEdition": true}),
            "no toggles sent: all exact"
        );
        assert_eq!(
            out["legacyScope"],
            json!({"game": "riftbound"}),
            "the old scope survives edits until it became a group"
        );
        assert_eq!(out["updatedAt"], now());
    }

    #[test]
    fn an_old_strategy_reads_back_with_its_scope_kept_aside() {
        let old = json!({"id": "st_1", "name": "Riftbound paused", "source": "cardtrader", "action": "match", "basis": "cheapest",
                         "rounding": "down", "game": "Riftbound", "status": "paused", "condition": "Poor", "activatePaused": true,
                         "enabled": true, "createdAt": "2026-10-21T00:00:00.000Z", "updatedAt": "2026-10-22T00:00:00.000Z"});
        let up = upgrade_stored_strategy(&old, &[], now());
        assert_eq!(
            up["legacyScope"],
            json!({"game": "riftbound", "status": "paused", "condition": "POOR", "language": ""})
        );
        assert_eq!(
            (
                up["rounding"].clone(),
                up["basis"].clone(),
                up["activatePaused"].clone()
            ),
            (json!("down"), json!("offers"), json!(true))
        );
        assert_eq!(
            up["match"],
            json!({"condition": false, "language": false, "finish": false, "firstEdition": false}),
            "the old cheapest copy is every toggle off"
        );
        assert_eq!(
            up["updatedAt"], "2026-10-22T00:00:00.000Z",
            "reading is not an edit"
        );
        assert!(up.get("game").is_none());
        // No scope, or switched off: nothing to turn into a group.
        assert!(legacy_scope(&json!({"name": "All", "game": "", "status": ""})).is_none());
        assert!(
            legacy_scope(&json!({"name": "Off", "game": "pokemon", "enabled": false})).is_none()
        );
        // Duplicate and missing names become unique readable ones.
        let twin = upgrade_stored_strategy(
            &json!({"id": "st_2", "name": "riftbound PAUSED", "source": "x", "action": "y"}),
            std::slice::from_ref(&up),
            now(),
        );
        assert_eq!(
            (
                twin["name"].clone(),
                twin["source"].clone(),
                twin["action"].clone()
            ),
            (
                json!("riftbound PAUSED (2)"),
                json!("cardtrader"),
                json!("match")
            )
        );
        assert_eq!(
            upgrade_stored_strategy(&json!({"id": "st_3"}), &[], now())["name"],
            "Strategy"
        );
    }

    #[test]
    fn a_sold_strategy_saved_before_rules_2_keeps_its_price() {
        let exact =
            json!({"condition": true, "language": true, "finish": true, "firstEdition": true});
        let any =
            json!({"condition": false, "language": false, "finish": false, "firstEdition": false});
        let old = |source: &str| json!({"id": "st_s", "name": "Sold", "source": source, "basis": "sold", "action": "match", "match": exact});
        // CardTrader sold ignored the toggles: now "any copy", whose entry is that median.
        let ct = upgrade_stored_strategy(&old("cardtrader"), &[], now());
        assert_eq!(
            (
                ct["source"].clone(),
                ct["basis"].clone(),
                ct["match"].clone(),
                ct["rules"].clone()
            ),
            (json!("cardtrader"), json!("sold"), any.clone(), json!(2))
        );
        // Pokoin "sold" was CardTrader's sold median.
        let pk = upgrade_stored_strategy(&old("pokoin"), &[], now());
        assert_eq!(
            (
                pk["source"].clone(),
                pk["basis"].clone(),
                pk["match"].clone()
            ),
            (json!("cardtrader"), json!("sold"), any.clone())
        );
        // Saved under rules 2: read as saved.
        let mut new = old("pokoin");
        new["rules"] = json!(2);
        let kept = upgrade_stored_strategy(&new, &[], now());
        assert_eq!(
            (kept["source"].clone(), kept["match"].clone()),
            (json!("pokoin"), exact.clone())
        );
        // Offers strategies are untouched.
        let offers = upgrade_stored_strategy(
            &json!({"id": "st_o", "name": "O", "source": "cardtrader", "action": "match", "match": exact}),
            &[],
            now(),
        );
        assert_eq!(offers["match"], exact);
    }

    #[test]
    fn each_source_has_its_bases_and_switches() {
        let saved = |source: &str, basis: &str| {
            sanitize_strategy(
                &json!({"name": "s", "source": source, "basis": basis, "action": "match"}),
                None,
                &[],
                now(),
            )
            .unwrap()
        };
        assert_eq!(saved("cardmarket", "avg7")["basis"], "avg7");
        assert_eq!(
            saved("cardmarket", "sold")["basis"],
            "trend",
            "not a Cardmarket basis: its default"
        );
        assert_eq!(
            saved("cardmarketoffers", "")["basis"],
            "pro",
            "a professional floor by default"
        );
        assert_eq!(saved("cardmarketoffers", "private")["basis"], "private");
        assert_eq!(
            saved("cardmarketoffers", "trend")["basis"],
            "pro",
            "the guide's columns are not seller types"
        );
        assert_eq!(saved("tcgplayer", "")["basis"], "market");
        assert_eq!(saved("tcgplayer", "low")["basis"], "low");
        assert_eq!(saved("pokoin", "matched")["basis"], "offers");
        assert_eq!(saved("cardtrader", "trend")["basis"], "offers");
        assert_eq!(saved("cardtrader", "sold")["rules"], 2);
        // The toggles stay as saved; only those the source honours count.
        let all = json!({"source": "tcgplayer", "basis": "mid"});
        assert_eq!(
            effective_match(&all),
            Match {
                finish: true,
                first_edition: true,
                ..Match::ANY
            }
        );
        assert_eq!(
            effective_match(&json!({"source": "cardmarket"})),
            Match {
                finish: true,
                ..Match::ANY
            }
        );
        assert_eq!(
            effective_match(&json!({"source": "cardmarketoffers"})),
            Match::EXACT,
            "a scanned facet answers all four"
        );
        assert_eq!(
            effective_match(&json!({"source": "cardmarketoffers", "basis": "private"})),
            Match::EXACT
        );
        assert_eq!(
            effective_match(&json!({"source": "pokoin", "basis": "sold"})),
            Match {
                condition: true,
                language: true,
                ..Match::ANY
            }
        );
        assert_eq!(effective_match(&json!({"source": "pokoin"})), Match::ANY);
        assert_eq!(
            effective_match(&json!({"source": "cardtrader", "basis": "sold"})),
            Match::EXACT
        );
        assert_eq!(
            effective_match(&json!({"source": "x"})),
            Match::EXACT,
            "unknown source: CardTrader"
        );
        assert_eq!(
            effective_match(
                &json!({"source": "tcgplayer", "match": {"condition": true, "language": true, "finish": false, "firstEdition": true}})
            ),
            Match {
                first_edition: true,
                ..Match::ANY
            }
        );
    }

    #[test]
    fn the_comp_comes_from_the_sources_block() {
        let comp = json!({
            "soldMedianPkn": 30, "soldMedianGrossPkn": 33, "pokoinCheapestPkn": 40,
            "sources": {
                "cardtrader": {"sold": {"": {"grossPkn": 33, "pkn": 30}, "CLFE": {"grossPkn": 44, "pkn": 40.04}}},
                "pokoin": {"sold": {"CL": {"grossPkn": 60, "pkn": 60, "sales": 1}}},
                "cardmarket": {"asOf": "2026-11-06", "trend": {"": {"eur": 0.12, "grossPkn": 24, "pkn": 24}, "F": {"eur": 0.15, "grossPkn": 30, "pkn": 30}}},
                "cardmarketoffers": {"asOf": "2026-11-10",
                    "pro": {"": {"eur": 0.2, "grossPkn": 40, "pkn": 40}, "CL": {"eur": 0.25, "grossPkn": 50, "pkn": 50}, "CLFE": {"eur": 0.3, "grossPkn": 60, "pkn": 60}},
                    "private": {"CLFE": {"eur": 0.1, "grossPkn": 20, "pkn": 20}}},
                "tcgplayer": {"usdPerEur": 1.08, "market": {"FE": {"usd": 0.3, "grossPkn": 55.56, "pkn": 55.56}}},
            },
        });
        let s = |v: Value| strategy_comp(&comp, &v);
        assert_eq!(
            s(json!({"basis": "sold"})),
            Some(40.04),
            "CardTrader sold honours the toggles now"
        );
        assert_eq!(
            s(json!({"basis": "sold", "feeExclusive": false})),
            Some(44.0)
        );
        assert_eq!(
            s(
                json!({"basis": "sold", "match": {"condition": false, "language": false, "finish": false, "firstEdition": false}})
            ),
            Some(30.0)
        );
        assert_eq!(
            s(json!({"basis": "sold", "match": {"condition": false}})),
            None,
            "no sale with those details: no price"
        );
        assert_eq!(s(json!({"source": "pokoin", "basis": "sold"})), Some(60.0));
        assert_eq!(s(json!({"source": "pokoin"})), Some(40.0));
        assert_eq!(s(json!({"source": "cardmarket"})), Some(30.0));
        assert_eq!(
            s(json!({"source": "cardmarket", "match": {"finish": false}})),
            Some(24.0)
        );
        assert_eq!(s(json!({"source": "cardmarket", "basis": "avg30"})), None);
        assert_eq!(
            s(json!({"source": "cardmarketoffers"})),
            Some(60.0),
            "professional by default, all four toggles on"
        );
        assert_eq!(
            s(json!({"source": "cardmarketoffers", "basis": "private"})),
            Some(20.0)
        );
        assert_eq!(
            s(json!({"source": "cardmarketoffers", "basis": "all"})),
            Some(20.0),
            "all sellers takes cheapest of pro and private"
        );
        let any_all = json!({
            "source": "cardmarketoffers",
            "basis": "all",
            "match": {
                "condition": false,
                "language": false,
                "finish": false,
                "firstEdition": false
            }
        });
        assert_eq!(
            s(any_all),
            Some(40.0),
            "all sellers falls back to pro when private has no facet"
        );
        assert_eq!(
            s(
                json!({"source": "cardmarketoffers", "match": {"finish": false, "firstEdition": false}})
            ),
            Some(50.0)
        );
        assert_eq!(
            s(
                json!({"source": "cardmarketoffers", "match": {"condition": false, "language": false, "finish": false, "firstEdition": false}})
            ),
            Some(40.0)
        );
        assert_eq!(
            s(
                json!({"source": "cardmarketoffers", "basis": "private", "match": {"condition": false}})
            ),
            None,
            "no private facet answers: no price, never the pro one"
        );
        assert_eq!(
            s(json!({"source": "cardmarketoffers", "basis": "trend"})),
            Some(60.0),
            "an unknown basis reads as the source's default"
        );
        assert_eq!(
            s(json!({"source": "tcgplayer", "feeExclusive": false})),
            Some(55.56)
        );
        assert_eq!(
            s(json!({"source": "tcgplayer", "match": {"firstEdition": false}})),
            None
        );
        // An answer from before the block: CardTrader's sold median, nothing else.
        let old = json!({"soldMedianPkn": 30, "pokoinCheapestPkn": 40});
        assert_eq!(strategy_comp(&old, &json!({"basis": "sold"})), Some(30.0));
        assert_eq!(strategy_comp(&old, &json!({"source": "cardmarket"})), None);
        assert_eq!(
            strategy_comp(&old, &json!({"source": "pokoin", "basis": "sold"})),
            None
        );
    }

    #[test]
    fn a_legacy_scope_matches_what_the_old_pricer_matched() {
        let scope =
            json!({"game": "riftbound", "status": "paused", "condition": "NM", "language": "EN"});
        let row = json!({"marketplace_game": "riftbound", "status": "paused", "condition": "nm", "language": "en"});
        assert!(legacy_scope_matches(&scope, &row));
        assert!(!legacy_scope_matches(
            &scope,
            &json!({"marketplace_game": "pokemon", "status": "paused", "condition": "NM", "language": "EN"})
        ));
        assert!(
            !legacy_scope_matches(&json!({}), &json!({"status": "sold_out"})),
            "sold out or removed: never"
        );
        assert!(
            legacy_scope_matches(
                &json!({"game": "pokemon", "condition": "NM"}),
                &json!({"status": "active"})
            ),
            "no game is Pokémon, no condition NM"
        );
    }

    #[test]
    fn groups_are_named_unique_and_use_one_of_the_sellers_strategies() {
        let strategies = [json!({"id": "st_a", "name": "Match"})];
        let group = sanitize_group(
            &json!({"name": "Riftbound bulk", "strategyId": "st_a", "autoDaily": true}),
            None,
            &strategies,
            &[],
        )
        .unwrap();
        assert!(group["id"].as_str().unwrap().starts_with("pg_"));
        assert_eq!(
            (group["strategyId"].clone(), group["autoDaily"].clone()),
            (json!("st_a"), json!(true))
        );
        let err = |input: Value| {
            sanitize_group(&input, None, &strategies, std::slice::from_ref(&group))
                .unwrap_err()
                .code
        };
        assert_eq!(
            err(json!({"name": "", "strategyId": "st_a"})).as_deref(),
            Some("group_name_required")
        );
        assert_eq!(
            err(json!({"name": "RIFTBOUND BULK", "strategyId": "st_a"})).as_deref(),
            Some("group_name_taken")
        );
        assert_eq!(
            err(json!({"name": "Other", "strategyId": "st_nope"})).as_deref(),
            Some("pricing_strategy_unknown")
        );
        // A rename keeps the strategy and the daily switch.
        let renamed = sanitize_group(
            &json!({"id": group["id"], "name": "Riftbound"}),
            Some(&group),
            &strategies,
            std::slice::from_ref(&group),
        )
        .unwrap();
        assert_eq!(
            (renamed["strategyId"].clone(), renamed["autoDaily"].clone()),
            (json!("st_a"), json!(true))
        );
    }

    #[test]
    fn the_comp_by_source_basis_and_fees() {
        let c = spiderling();
        let s = |v: Value| strategy_comp(&c, &v);
        assert_eq!(s(json!({})), Some(25.56));
        assert_eq!(s(json!({"feeExclusive": false})), Some(28.0));
        assert_eq!(s(json!({"basis": "cheapest"})), Some(25.56));
        assert_eq!(s(json!({"basis": "sold"})), Some(30.0));
        assert_eq!(
            s(json!({"basis": "sold", "feeExclusive": false})),
            Some(33.0)
        );
        assert_eq!(s(json!({"source": "pokoin"})), Some(40.0));
        assert_eq!(
            strategy_comp(&json!({"soldMedianPkn": 30}), &json!({"source": "pokoin"})),
            Some(30.0)
        );
        assert_eq!(
            strategy_comp(
                &json!({"ctMatchedPkn": 25.56}),
                &json!({"feeExclusive": false})
            ),
            Some(25.56),
            "no gross field: the net"
        );
        assert_eq!(strategy_comp(&json!({}), &json!({})), None);
    }

    #[test]
    fn only_a_cardtrader_offers_rule_keeps_the_zero_setting() {
        let kept = sanitize_strategy(
            &json!({"name": "Zero", "source": "cardtrader", "basis": "offers", "action": "match", "zeroOnly": true}),
            None,
            &[],
            now(),
        )
        .unwrap();
        assert_eq!(kept["zeroOnly"], json!(true));
        for (source, basis) in [
            ("cardtrader", "sold"),
            ("pokoin", "offers"),
            ("cardmarket", "low"),
            ("tcgplayer", "market"),
        ] {
            let out = sanitize_strategy(
                &json!({"name": "Zero", "source": source, "basis": basis, "action": "match", "zeroOnly": true}),
                None,
                &[],
                now(),
            )
            .unwrap();
            assert_eq!(
                out["zeroOnly"],
                json!(false),
                "{source} {basis} has no Zero setting"
            );
        }
        // Absent, or not a bool: false.
        for raw in [json!({}), json!("yes"), json!(1)] {
            let input = json!({"name": "Zero", "source": "cardtrader", "basis": "offers", "action": "match", "zeroOnly": raw});
            assert_eq!(
                sanitize_strategy(&input, None, &[], now()).unwrap()["zeroOnly"],
                json!(false)
            );
        }
        // A strategy stored before the field exists reads it as false, and a
        // stored setting survives the read of its own rule.
        let old = upgrade_stored_strategy(
            &json!({"id": "st_z", "name": "Z", "source": "cardtrader", "basis": "offers", "action": "match"}),
            &[],
            now(),
        );
        assert_eq!(old["zeroOnly"], json!(false));
        let back = upgrade_stored_strategy(
            &json!({"id": "st_z2", "name": "Z2", "source": "cardtrader", "basis": "offers", "action": "match", "zeroOnly": true}),
            &[],
            now(),
        );
        assert_eq!(back["zeroOnly"], json!(true));
        assert!(!zero_only(
            &json!({"source": "cardtrader", "basis": "sold", "zeroOnly": true})
        ));
    }

    #[test]
    fn the_toggles_pick_their_offer_from_the_comp() {
        // Asks 28 (exact), 20 (same condition and language), 15 (any copy).
        let comp = json!({
            "ctMatchedPkn": 25.56, "ctMatchedGrossPkn": 28, "ctCheapestPkn": 13.5, "ctCheapestGrossPkn": 15,
            "ctMatch": {
                "CLFE": {"grossPkn": 28, "pkn": 25.56}, "CL": {"grossPkn": 20, "pkn": 18.2}, "": {"grossPkn": 15, "pkn": 13.5},
            },
        });
        let toggles = |c: bool, l: bool, f: bool, e: bool| json!({"match": {"condition": c, "language": l, "finish": f, "firstEdition": e}});
        assert_eq!(
            strategy_comp(&comp, &toggles(true, true, true, true)),
            Some(25.56)
        );
        assert_eq!(
            strategy_comp(&comp, &toggles(true, true, false, false)),
            Some(18.2)
        );
        assert_eq!(
            strategy_comp(
                &comp,
                &json!({"match": {"condition": true, "language": true, "finish": false, "firstEdition": false}, "feeExclusive": false})
            ),
            Some(20.0)
        );
        assert_eq!(
            strategy_comp(&comp, &toggles(false, false, false, false)),
            Some(13.5)
        );
        assert_eq!(
            strategy_comp(&comp, &toggles(false, true, false, false)),
            None,
            "no offer in that language: no price"
        );
        // An answer from before `ctMatch`: only exact and any copy.
        let old = json!({"ctMatchedPkn": 25.56, "ctCheapestPkn": 13.5});
        assert_eq!(
            strategy_comp(&old, &toggles(true, true, true, true)),
            Some(25.56)
        );
        assert_eq!(
            strategy_comp(&old, &toggles(false, false, false, false)),
            Some(13.5)
        );
        assert_eq!(
            strategy_comp(&old, &toggles(true, false, false, false)),
            None
        );
        // Sold median and Pokoin ignore the toggles.
        assert_eq!(
            strategy_comp(
                &json!({"soldMedianPkn": 30, "ctMatch": {}}),
                &json!({"basis": "sold", "match": {"condition": false}})
            ),
            Some(30.0)
        );
        // In words.
        assert_eq!(match_summary(Match::EXACT), "all exact");
        assert_eq!(match_summary(Match::ANY), "any copy");
        assert_eq!(
            match_summary(Match {
                condition: true,
                ..Match::ANY
            }),
            "same condition"
        );
        assert_eq!(
            match_summary(Match {
                condition: true,
                language: true,
                first_edition: true,
                finish: false
            }),
            "same condition, language and 1st edition"
        );
        assert_eq!(
            Match::from_key(
                &Match {
                    language: true,
                    finish: true,
                    ..Match::ANY
                }
                .key()
            ),
            Match {
                language: true,
                finish: true,
                ..Match::ANY
            }
        );
        assert_eq!(Match::all().count(), 16);
    }

    #[test]
    fn a_zero_only_strategy_prices_from_the_zero_offers_only() {
        // The same card: 240 PKN from any pro seller, 360 from a Zero one.
        let comp = json!({
            "ctMatch": { "CLFE": {"grossPkn": 240, "pkn": 220, "offers": 4}, "": {"grossPkn": 180, "pkn": 165, "offers": 6} },
            "ctMatchZero": { "CLFE": {"grossPkn": 360, "pkn": 340, "offers": 2} },
        });
        let strategy = |zero: bool| {
            json!({
                "source": "cardtrader", "basis": "offers", "zeroOnly": zero,
                "action": "undercut", "amountPct": 10, "rounding": "integer", "minPkn": 1,
                "match": {"condition": true, "language": true, "finish": true, "firstEdition": true},
            })
        };
        assert_eq!(strategy_comp(&comp, &strategy(true)), Some(340.0));
        assert_eq!(strategy_comp(&comp, &strategy(false)), Some(220.0));
        // A comp with no Zero map (or no entry for the toggles) has no price:
        // the general offer is never read in its place.
        assert_eq!(
            strategy_comp(
                &json!({"ctMatch": comp["ctMatch"].clone()}),
                &strategy(true)
            ),
            None
        );
        assert_eq!(
            strategy_comp(
                &json!({"ctMatchZero": {"": {"grossPkn": 180, "pkn": 165}}}),
                &strategy(true)
            ),
            None
        );
        // The target comes out of the Zero reference alone.
        assert_eq!(
            evaluate_strategy_target(strategy_comp(&comp, &strategy(true)), &strategy(true)),
            Some(306.0)
        );
        let said = plan_explain(Some(&comp), &strategy(true));
        assert_eq!(
            (
                said["zeroOnly"].clone(),
                said["matchKey"].clone(),
                said["offers"].clone(),
                said["referencePkn"].clone(),
                said["finalPkn"].clone()
            ),
            (
                json!(true),
                json!("CLFE"),
                json!(2),
                json!(340.0),
                json!(306.0)
            ),
        );
        let none = plan_explain(
            Some(&json!({"ctMatch": comp["ctMatch"].clone()})),
            &strategy(true),
        );
        assert_eq!(
            (none["referencePkn"].clone(), none["reason"].clone()),
            (Value::Null, json!("no Zero offer for this card"))
        );
    }

    #[test]
    fn zero_normal_strategy_reads_only_normal_zero_offers() {
        let comp = json!({
            "ctMatch": { "CLFE": {"grossPkn": 436, "pkn": 400, "offers": 3} },
            "ctMatchZero": { "CLFE": {"grossPkn": 436, "pkn": 399, "offers": 2} },
            "ctMatchZeroNormal": { "CLFE": {"grossPkn": 378, "pkn": 346, "offers": 3} },
        });
        let normal = sanitize_strategy(
            &json!({
                "name": "Normal Zero", "source": "cardtrader", "basis": "offers",
                "zeroOnly": true, "zeroSeller": "normal", "action": "match",
                "match": {"condition": true, "language": true, "finish": true, "firstEdition": true},
            }),
            None,
            &[],
            now(),
        )
        .unwrap();
        assert_eq!(normal["zeroOnly"], json!(true));
        assert_eq!(normal["zeroSeller"], json!("normal"));
        assert_eq!(zero_seller(&normal), "normal");
        assert_eq!(strategy_comp(&comp, &normal), Some(346.0));
        let said = plan_explain(Some(&comp), &normal);
        assert_eq!(
            (
                said["zeroOnly"].clone(),
                said["zeroSeller"].clone(),
                said["offers"].clone(),
                said["referencePkn"].clone()
            ),
            (json!(true), json!("normal"), json!(3), json!(346.0))
        );
        let missing = plan_explain(
            Some(&json!({"ctMatchZero": comp["ctMatchZero"].clone()})),
            &normal,
        );
        assert_eq!(
            (missing["referencePkn"].clone(), missing["reason"].clone()),
            (Value::Null, json!("no normal Zero offer for this card"))
        );
        assert!(strategy_summary(&normal).contains("Zero · normal"));
        // Pro Zero default summary names Zero · pro.
        let pro = sanitize_strategy(
            &json!({
                "name": "Pro Zero", "source": "cardtrader", "basis": "offers",
                "zeroOnly": true, "action": "match",
            }),
            None,
            &[],
            now(),
        )
        .unwrap();
        assert_eq!(pro["zeroSeller"], json!("pro"));
        assert!(strategy_summary(&pro).contains("Zero · pro"));

        // Zero · all reads `ctMatchZeroAll` (cheapest across pro + normal Zero).
        let with_all = json!({
            "ctMatch": comp["ctMatch"].clone(),
            "ctMatchZero": comp["ctMatchZero"].clone(),
            "ctMatchZeroNormal": comp["ctMatchZeroNormal"].clone(),
            "ctMatchZeroAll": { "CLFE": {"grossPkn": 378, "pkn": 346, "offers": 5} },
        });
        let all = sanitize_strategy(
            &json!({
                "name": "All Zero", "source": "cardtrader", "basis": "offers",
                "zeroOnly": true, "zeroSeller": "all", "action": "undercut", "amountPkn": 2,
                "match": {"condition": true, "language": true, "finish": true, "firstEdition": true},
            }),
            None,
            &[],
            now(),
        )
        .unwrap();
        assert_eq!(all["zeroOnly"], json!(true));
        assert_eq!(all["zeroSeller"], json!("all"));
        assert_eq!(zero_seller(&all), "all");
        assert_eq!(strategy_comp(&with_all, &all), Some(346.0));
        assert_eq!(
            evaluate_strategy_target(strategy_comp(&with_all, &all), &all),
            Some(344.0)
        );
        let said_all = plan_explain(Some(&with_all), &all);
        assert_eq!(said_all["zeroSeller"], json!("all"));
        assert_eq!(said_all["offers"], json!(5));
        assert!(strategy_summary(&all).contains("Zero · all"));
        assert_eq!(
            strategy_comp(&comp, &all),
            None,
            "Zero · all never silently falls back to pro-only map"
        );
    }

    #[test]
    fn a_cardmarket_rule_says_why_the_card_got_no_price() {
        let row = json!({ "status": "active", "pricePkn": 90 });
        let rule = json!({
            "source": "cardmarket", "basis": "trend", "action": "undercut", "amountPct": 5,
            "rounding": "integer", "minPkn": 1,
            "match": {"condition": true, "language": true, "finish": true, "firstEdition": true},
        });
        // The same card, three answers from the guide, none of them a number:
        // no price, and a reason that says which of the three it was
        // (`price_sources.rs` `attach` states the status; the web mirrors the
        // words in `pricing.js` `noPriceReason`).
        for (status, words) in [
            ("unavailable", "data is not available right now"),
            ("unconfigured", "is not set up"),
            ("empty", "has no price for this card"),
        ] {
            let comp = json!({
                "pokoinCheapestPkn": 70, "soldMedianPkn": 60,
                "sources": { "cardmarket": {} },
                "sourceStatus": { "cardmarket": status },
            });
            assert_eq!(
                plan_row(&row, Some(&comp), &rule),
                PlanOutcome::NoComp,
                "{status}"
            );
            let said = plan_explain(Some(&comp), &rule);
            assert_eq!(said["sourceStatus"], json!(status));
            assert_eq!(said["finalPkn"], Value::Null);
            assert_eq!(
                said["reason"],
                json!(format!("Cardmarket {words}")),
                "{status}"
            );
        }
        // The offers we scan are Cardmarket as well: the seller reads the
        // market, not the setting behind it.
        let scanned = json!({"source": "cardmarketoffers", "basis": "pro", "match": {"condition": true, "language": true, "finish": true, "firstEdition": true}});
        let comp = json!({ "sources": { "cardmarketoffers": {} }, "sourceStatus": { "cardmarketoffers": "unavailable" } });
        assert_eq!(
            plan_explain(Some(&comp), &scanned)["reason"],
            json!("Cardmarket data is not available right now")
        );
        // A number ends the argument: the reason is absent, and the plan prices.
        let priced = json!({
            "sources": { "cardmarket": { "trend": { "F": { "pkn": 100, "eur": 1.9 } } } },
            "sourceStatus": { "cardmarket": "available" },
        });
        let said = plan_explain(Some(&priced), &rule);
        assert_eq!(
            (
                said["referencePkn"].clone(),
                said["finalPkn"].clone(),
                said["reason"].clone()
            ),
            (json!(100.0), json!(95.0), Value::Null)
        );
        assert_eq!(
            plan_row(&row, Some(&priced), &rule),
            PlanOutcome::Change {
                current: 90.0,
                comp_pkn: 100.0,
                target: 95.0,
                activate: false
            }
        );
        // An answer from before the statuses: no number, and no invented reason.
        let old = json!({ "pokoinCheapestPkn": 70, "sources": { "cardmarket": {} } });
        assert_eq!(plan_explain(Some(&old), &rule)["reason"], Value::Null);
        assert_eq!(plan_row(&row, Some(&old), &rule), PlanOutcome::NoComp);
    }

    #[test]
    fn the_shared_examples_hold_as_on_the_web() {
        let vectors: Value =
            serde_json::from_str(include_str!("../../../../market/src/pricer.vectors.json"))
                .unwrap();
        let cases = vectors["cases"].as_array().unwrap();
        assert!(cases.len() >= 10);
        for (index, example) in cases.iter().enumerate() {
            let comp = &vectors["comps"][example["comp"].as_str().unwrap()];
            let comp_pkn = strategy_comp(comp, &example["strategy"]);
            assert_eq!(comp_pkn, example["compPkn"].as_f64(), "case {index}: comp");
            assert_eq!(
                evaluate_strategy_target(comp_pkn, &example["strategy"]),
                example["target"].as_f64(),
                "case {index}: target"
            );
        }
    }

    /// The P0: a `feeExclusive: false` CardTrader rule undercuts the competitor's
    /// *ask*, and the ask used to be written straight into `price_pkn` — which is
    /// what the seller nets and what the push grosses up again, so the card
    /// landed at or above the competitor. Both settings of the toggle, both
    /// CardTrader pushes and four ask magnitudes have to land strictly below.
    #[test]
    fn an_undercut_lists_strictly_below_the_competitor_on_every_channel() {
        let fees = crate::ct_fees::rule();
        for (channel_name, channel) in [("direct", Channel::Direct), ("zero", Channel::Zero)] {
            for ask in [14.0_f64, 28.0, 616.0, 2_000.0] {
                // One comp carrying both spaces, as a price check answers it:
                // what the ask nets the seller, and the ask itself.
                let net = fees.net_pkn(ask, channel).expect("a net for the ask");
                let comp = json!({
                    "ctMatchedPkn": net, "ctMatchedGrossPkn": ask,
                    "ctCheapestPkn": net, "ctCheapestGrossPkn": ask,
                });
                let row = json!({ "status": "active", "pricePkn": 0 });
                for fee_exclusive in [true, false] {
                    let strategy = json!({
                        "source": "cardtrader", "basis": "offers", "action": "undercut",
                        "amountPct": 5, "feeExclusive": fee_exclusive,
                    });
                    assert_eq!(
                        comp_in_ask_space(&comp, &strategy),
                        !fee_exclusive,
                        "{channel_name} ask {ask}: only the non-exclusive rule reads an ask"
                    );
                    let outcome = plan_row_for_channel(&row, Some(&comp), &strategy, Some(channel));
                    let PlanOutcome::Change { target, .. } = &outcome else {
                        panic!(
                            "{channel_name} ask {ask} feeExclusive {fee_exclusive}: {outcome:?}"
                        );
                    };
                    let target = *target;
                    // A fee-exclusive rule already prices in net space: the
                    // channel changes nothing about it.
                    if fee_exclusive {
                        assert_eq!(
                            outcome,
                            plan_row(&row, Some(&comp), &strategy),
                            "{channel_name} ask {ask}: net space is untouched"
                        );
                    } else {
                        assert_ne!(
                            outcome,
                            plan_row(&row, Some(&comp), &strategy),
                            "{channel_name} ask {ask}: the ask had to come back to net space"
                        );
                    }
                    assert!(
                        target > 0.0 && target <= ask,
                        "target {target} over an ask of {ask}"
                    );
                    // What the push lists (`cardtrader::push::ct_ask_eur`): the
                    // ask in cents, times two for the PKN ask.
                    let listed = fees
                        .gross_at(target.round() as i128, channel)
                        .expect("target gross-up")
                        * crate::ct_fees::PKN_PER_CENT;
                    assert!(
                        listed < ask as i128,
                        "{channel_name} ask {ask} feeExclusive {fee_exclusive}: listed at {listed} PKN"
                    );
                }
            }
        }
    }

    /// Without a channel there is no CardTrader push to land under, so the plan
    /// is the one [`plan_row`] states.
    #[test]
    fn a_plan_with_no_channel_keeps_the_ask_space_target() {
        let comp = json!({ "ctMatchedPkn": 11.56, "ctMatchedGrossPkn": 14 });
        let strategy = json!({
            "source": "cardtrader", "basis": "offers", "action": "undercut",
            "amountPct": 5, "feeExclusive": false,
        });
        let row = json!({ "status": "active", "pricePkn": 0 });
        assert_eq!(
            plan_row_for_channel(&row, Some(&comp), &strategy, None),
            plan_row(&row, Some(&comp), &strategy)
        );
        // A market with no commission to come back from is never converted.
        let cardmarket = json!({
            "sources": { "cardmarket": { "trend": { "F": { "pkn": 100, "grossPkn": 100 } } } },
        });
        let cardmarket_rule = json!({
            "source": "cardmarket", "basis": "trend", "action": "undercut",
            "amountPct": 5, "feeExclusive": false,
        });
        assert!(!comp_in_ask_space(&cardmarket, &cardmarket_rule));
        assert_eq!(
            plan_row_for_channel(
                &row,
                Some(&cardmarket),
                &cardmarket_rule,
                Some(Channel::Zero)
            ),
            plan_row(&row, Some(&cardmarket), &cardmarket_rule)
        );
    }

    #[test]
    fn target_math_matches_the_web() {
        let t = |comp: f64, s: Value| evaluate_strategy_target(Some(comp), &s);
        assert_eq!(
            t(
                100.0,
                json!({"action": "undercut", "amountPct": 10, "amountPkn": 1})
            ),
            Some(89.0)
        );
        assert_eq!(
            t(
                10.5,
                json!({"action": "premium", "amountPct": 20, "rounding": "integer"})
            ),
            Some(13.0)
        );
        assert_eq!(
            t(25.56, json!({"rounding": "integer", "minPkn": 1})),
            Some(26.0)
        );
        assert_eq!(t(25.56, json!({"rounding": "down"})), Some(25.0));
        assert_eq!(t(25.56, json!({"rounding": "up"})), Some(26.0));
        assert_eq!(
            t(26.0, json!({"rounding": "up"})),
            Some(26.0),
            "a whole price is not pushed up"
        );
        assert_eq!(
            t(3.4, json!({"rounding": "down", "minPkn": 3.5})),
            Some(4.0),
            "the lowest automatic price wins over rounding and the stored floor"
        );
        assert_eq!(
            t(
                100.0,
                json!({"action": "undercut", "amountPct": 90, "minPkn": 50})
            ),
            Some(50.0)
        );
        assert_eq!(
            t(1.0, json!({"action": "undercut", "amountPkn": 5})),
            Some(4.0),
            "a target at 0 or below lands on the lowest automatic price"
        );
        assert_eq!(t(638.0, json!({"action": "undercut"})), Some(636.0));
        assert_eq!(
            t(
                638.0,
                json!({"action": "undercut", "amountPct": 0.05, "rounding": "integer"})
            ),
            Some(636.0)
        );
        assert_eq!(
            t(
                638.0,
                json!({"action": "undercut", "amountPkn": 0.5, "rounding": "up"})
            ),
            Some(636.0)
        );
        assert_eq!(
            t(2.0, json!({"action": "undercut"})),
            Some(4.0),
            "a 1-cent ask cannot be undercut, so the answer is the lowest automatic price"
        );
        assert_eq!(
            t(25.56789, json!({"rounding": "none"})),
            Some(25.57),
            "exact is cents"
        );
        assert_eq!(t(1e13, json!({})), None, "beyond the proofs' range");
        assert_eq!(evaluate_strategy_target(None, &json!({})), None);
        assert_eq!(evaluate_strategy_target(Some(0.0), &json!({})), None);
    }

    /// The cases of the lowest automatic price, the same table as
    /// `market/src/pricer-floor.test.js`: comps 1, 3, 4, 5, 6 and 22 with match,
    /// undercut and above; the stored minimum 0, 1, 4 and 10; each rounding.
    /// `{comp, strategy, target}` — `target` is what the rule answers.
    fn lowest_price_cases() -> Vec<(f64, Value, Option<f64>)> {
        // The three actions on one comp: match it, 2 PKN under it, 2 PKN above it.
        let under = || json!({"action": "undercut", "amountPkn": 2});
        let above = || json!({"action": "premium", "amountPkn": 2});
        let under_pct = || json!({"action": "undercut", "amountPct": 10});
        vec![
            // Match, undercut and above: a comp always gives a price.
            (1.0, json!({}), Some(4.0)),
            (1.0, under(), Some(4.0)),
            (1.0, above(), Some(4.0)),
            (3.0, json!({}), Some(4.0)),
            (3.0, under(), Some(4.0)),
            (3.0, above(), Some(5.0)),
            (4.0, json!({}), Some(4.0)),
            (4.0, under(), Some(4.0)),
            (4.0, above(), Some(6.0)),
            (5.0, json!({}), Some(5.0)),
            // The case the rule is named for: 5 undercut by 2 is 4, not 3.
            (5.0, under(), Some(4.0)),
            (5.0, above(), Some(7.0)),
            (6.0, json!({}), Some(6.0)),
            (6.0, under(), Some(4.0)),
            (6.0, above(), Some(8.0)),
            (22.0, json!({}), Some(22.0)),
            (22.0, under(), Some(20.0)),
            (22.0, above(), Some(24.0)),
            // The stored minimum: under 4 it behaves as 4, over 4 it holds.
            (3.0, json!({"minPkn": 0}), Some(4.0)),
            (3.0, json!({"minPkn": 1}), Some(4.0)),
            (3.0, json!({"minPkn": 4}), Some(4.0)),
            (3.0, json!({"minPkn": 10}), Some(10.0)),
            (6.0, json!({"minPkn": 10}), Some(10.0)),
            (12.0, json!({"minPkn": 10}), Some(12.0)),
            // Each rounding, with the floor free and with the floor binding.
            (5.6, json!({"rounding": "none"}), Some(5.6)),
            (5.6, json!({"rounding": "integer"}), Some(6.0)),
            (5.6, json!({"rounding": "down"}), Some(5.0)),
            (5.6, json!({"rounding": "up"}), Some(6.0)),
            (3.6, json!({"rounding": "none"}), Some(4.0)),
            (3.6, json!({"rounding": "integer"}), Some(4.0)),
            (3.6, json!({"rounding": "down"}), Some(4.0)),
            (3.6, json!({"rounding": "up"}), Some(4.0)),
            (3.6, json!({"rounding": "down", "minPkn": 10}), Some(10.0)),
            // An undercut still undercuts whenever the floor lets it.
            (22.0, under_pct(), Some(19.8)),
            (
                22.0,
                json!({"action": "undercut", "amountPkn": 2, "minPkn": 20}),
                Some(20.0),
            ),
            (
                6.5,
                json!({"action": "undercut", "amountPct": 0.05, "rounding": "integer"}),
                Some(4.5),
            ),
        ]
    }

    #[test]
    fn the_lowest_automatic_price_holds_on_every_case() {
        for (comp, strategy, want) in lowest_price_cases() {
            assert_eq!(
                evaluate_strategy_target(Some(comp), &strategy),
                want,
                "comp {comp} under {strategy}"
            );
        }
        // A comp that exists always gives a price; one that does not still gives none.
        assert_eq!(evaluate_strategy_target(None, &json!({"minPkn": 1})), None);
        assert_eq!(
            evaluate_strategy_target(Some(0.0), &json!({"minPkn": 1})),
            None
        );
        // The writer's clamp: whole PKN, never below the constant (2 cents).
        assert_eq!(lowest_auto_price(1.0), 4.0);
        assert_eq!(lowest_auto_price(3.4), 4.0);
        assert_eq!(lowest_auto_price(4.5), 5.0);
        assert_eq!(lowest_auto_price(10.4), 10.0);
        assert_eq!(lowest_auto_price_cents(0.4), 2);
        assert_eq!(lowest_auto_price_cents(1.0), 2);
        assert_eq!(lowest_auto_price_cents(2.4), 2);
        assert_eq!(lowest_auto_price_cents(13.5), 14);
    }

    #[test]
    fn a_listing_at_one_pkn_moves_to_the_floor_on_the_next_run() {
        // No migration: the plan of a listing sitting at 1 PKN answers 4 PKN.
        assert_eq!(
            plan_row(
                &json!({"status": "active", "price_pkn": 1.0}),
                Some(&json!({"ctMatchedPkn": 1.0})),
                &json!({"rounding": "integer"})
            ),
            PlanOutcome::Change {
                current: 1.0,
                comp_pkn: 1.0,
                target: 4.0,
                activate: false,
            }
        );
    }

    #[test]
    fn the_plan_prices_paused_rows_and_puts_them_on_sale() {
        let s = json!({"rounding": "integer", "minPkn": 1, "activatePaused": true});
        let c = spiderling();
        assert_eq!(
            plan_row(&json!({"status": "paused", "price_pkn": 0}), Some(&c), &s),
            PlanOutcome::Change {
                current: 0.0,
                comp_pkn: 25.56,
                target: 26.0,
                activate: true
            }
        );
        assert_eq!(
            plan_row(&json!({"status": "active", "pricePkn": 26}), Some(&c), &s),
            PlanOutcome::Unchanged
        );
        assert_eq!(
            plan_row(
                &json!({"status": "active", "pricePkn": 30}),
                Some(&json!({"ctMatchedPkn": 19.56})),
                &s
            ),
            PlanOutcome::Change {
                current: 30.0,
                comp_pkn: 19.56,
                target: 20.0,
                activate: false
            }
        );
        assert_eq!(
            plan_row(&json!({"status": "active"}), None, &s),
            PlanOutcome::NoComp
        );
        assert_eq!(
            plan_row(&json!({"status": "sold_out"}), Some(&c), &s),
            PlanOutcome::Skipped
        );
        let keep_paused = json!({"rounding": "integer"});
        assert_eq!(
            plan_row(
                &json!({"status": "paused", "price_pkn": 26}),
                Some(&c),
                &keep_paused
            ),
            PlanOutcome::Unchanged
        );
        assert_eq!(
            plan_update(26.0, true),
            json!({"pricePkn": 26.0, "status": "active"})
        );
        assert_eq!(plan_update(20.0, false), json!({"pricePkn": 20.0}));
    }

    #[test]
    fn settings_and_summary() {
        assert_eq!(
            sanitize_settings(None),
            json!({"defaultSource": "cardtrader", "autoMarketColumn": false, "currency": "EUR"})
        );
        assert_eq!(
            sanitize_settings(Some(
                &json!({"defaultSource": "POKOIN", "autoMarketColumn": "yes"})
            )),
            json!({"defaultSource": "pokoin", "autoMarketColumn": false, "currency": "EUR"})
        );
        assert_eq!(
            sanitize_settings(Some(&json!({"currency": "dkk"})))["currency"],
            json!("DKK")
        );
        assert_eq!(
            sanitize_settings(Some(&json!({"currency": "XYZ"})))["currency"],
            json!("EUR")
        );
        assert_eq!(
            strategy_summary(
                &json!({"source": "cardtrader", "action": "undercut", "amountPct": 5, "rounding": "integer", "minPkn": 1})
            ),
            "CardTrader · all exact · net of CardTrader fees · undercut 5% · whole PKN · min 1 PKN"
        );
        assert_eq!(
            strategy_summary(
                &json!({"source": "pokoin", "basis": "sold", "action": "premium", "amountPct": 10, "amountPkn": 2.5})
            ),
            "Pokoin · sold median (90 days) · same condition and language · +10% + 2.5 PKN"
        );
        assert_eq!(
            strategy_summary(&json!({"source": "pokoin", "action": "match"})),
            "Pokoin · cheapest Pokoin ask · match"
        );
        assert_eq!(
            strategy_summary(
                &json!({"source": "cardtrader", "basis": "sold", "action": "match", "match": {"condition": false, "language": false, "finish": false, "firstEdition": false}})
            ),
            "CardTrader · sold median (30 days) · any copy · net of CardTrader fees · match"
        );
        assert_eq!(
            strategy_summary(
                &json!({"source": "cardmarket", "basis": "avg7", "action": "undercut", "amountPct": 3})
            ),
            "Cardmarket · 7-day average · same finish · undercut 3%"
        );
        assert_eq!(
            strategy_summary(&json!({"source": "tcgplayer", "action": "match", "rounding": "up"})),
            "TCGplayer · market price (USD → EUR) · same finish and 1st edition · match · rounded up"
        );
        assert_eq!(
            strategy_summary(
                &json!({"source": "cardmarketoffers", "action": "undercut", "amountPct": 2})
            ),
            "Cardmarket sellers · cheapest professional offer · all exact · undercut 2%"
        );
        assert_eq!(
            strategy_summary(
                &json!({"source": "cardmarketoffers", "basis": "private", "action": "match", "match": {"condition": true, "language": true, "finish": false, "firstEdition": false}})
            ),
            "Cardmarket sellers · cheapest private offer · same condition and language · match"
        );
    }
}
