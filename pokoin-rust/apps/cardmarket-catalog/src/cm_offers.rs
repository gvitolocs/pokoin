//! Cardmarket offer minima as the CTCMDeals worker captured them
//! (`worker/data/cm_offers/minimums.jsonl` or the `latest.json` index).
//!
//! One record is one facet of one product: the cheapest offer seen behind
//! Cardmarket's `minCondition`, language, `isReverseHolo`, `isFirstEd` and
//! seller-type filters, at a moment in time. The record's `condition` is the
//! *worst* grade the filter accepts, so an `NM` facet holds NM-or-better
//! offers only, and a `*` facet holds a mix of whatever the filter was not
//! set to. `min_cents` is EUR cents.
//!
//! Nothing here is derived: a record without a usable product id, a known
//! facet code, a real price or a parseable observation time is skipped and
//! counted, never guessed at. Facets that found no offers hold a null
//! `minCents` and are skipped with them — that answer belongs to the engine's
//! own store, not to a price table.

use serde_json::Value;

/// One settled facet minimum, as observed.
#[derive(Clone, Debug, PartialEq)]
pub struct Minimum {
    pub id_product: i64,
    /// Pokoin's language key of Cardmarket's facet, or `*`.
    pub language: String,
    /// `NM`, `SP`, `MP`, `PL`, `Poor` or `*`.
    pub condition: String,
    /// `Y`, `N` or `*`: Pokémon reverse holo, other games' foil.
    pub finish: String,
    pub first_edition: String,
    /// `pro` or `private`.
    pub seller_type: String,
    pub min_cents: i64,
    pub offers: Option<i64>,
    pub counts_complete: Option<bool>,
    /// RFC 3339, as the engine wrote it; Postgres reads it as `timestamptz`.
    pub observed_at: String,
}

/// Cardmarket's facet conditions, in the engine's spelling. `Poor` is its own
/// bucket; the others are one letter. `cm_daily` loads the same six, because a
/// daily series whose condition strings differ from the latest-value table's
/// stops joining it.
pub(crate) const CONDITIONS: [&str; 6] = ["NM", "SP", "MP", "PL", "Poor", "*"];

/// Cardmarket's language facet codes mapped to the key the pricer matches
/// listings with. The engine writes Cardmarket's own `ZH-TW`; Pokoin's
/// `language_key` calls Traditional Chinese `ZHT`, and a floor that never
/// joins is a floor that never happens.
pub(crate) const LANGUAGES: [(&str, &str); 14] = [
    ("EN", "EN"),
    ("FR", "FR"),
    ("DE", "DE"),
    ("ES", "ES"),
    ("IT", "IT"),
    ("ZH", "ZH"),
    ("JP", "JP"),
    ("PT", "PT"),
    ("RU", "RU"),
    ("KO", "KO"),
    ("ZH-TW", "ZHT"),
    ("NL", "NL"),
    ("PL", "PL"),
    ("*", "*"),
];

pub(crate) const FLAGS: [&str; 3] = ["Y", "N", "*"];
pub(crate) const SELLER_TYPES: [&str; 2] = ["pro", "private"];

fn text(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(|s| s.trim().to_string())
}

pub(crate) fn product_id(value: &Value) -> Option<i64> {
    let raw = match value.get("idProduct") {
        Some(Value::Number(_)) => value.get("idProduct")?.as_i64(),
        Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    };
    raw.filter(|id| *id > 0)
}

pub(crate) fn condition_key(raw: &str) -> Option<String> {
    CONDITIONS
        .iter()
        .find(|c| c.eq_ignore_ascii_case(raw))
        .map(|c| (*c).to_string())
}

pub(crate) fn language_key(raw: &str) -> Option<String> {
    LANGUAGES
        .iter()
        .find(|(code, _)| code.eq_ignore_ascii_case(raw))
        .map(|(_, key)| (*key).to_string())
}

fn cents(value: Option<&Value>) -> Option<i64> {
    match value? {
        // A fraction is not a price Cardmarket showed; it is a bug or a
        // different currency's rounding, so it does not become one here.
        Value::Number(number) => {
            let cents = number.as_i64()?;
            (cents >= 0).then_some(cents)
        }
        _ => None,
    }
}

fn count(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64().filter(|n| *n >= 0),
        _ => None,
    }
}

fn observed_at(value: &Value) -> Option<String> {
    let text = value.get("observedAt").and_then(Value::as_str)?;
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|_| text.to_string())
}

/// One record of the log, or `None` when it is not a usable price for a known
/// facet.
fn record(value: &Value) -> Option<Minimum> {
    let id_product = product_id(value)?;
    let language = value.get("language").and_then(Value::as_str).map(language_key)??;
    let condition = value.get("condition").and_then(Value::as_str).map(condition_key)??;
    let upper = |key: &str| {
        text(value, key)
            .map(|v| v.to_ascii_uppercase())
            .filter(|v| FLAGS.contains(&v.as_str()))
    };
    let finish = upper("finish")?;
    let first_edition = upper("firstEdition")?;
    let seller_type = text(value, "seller_type")
        .or_else(|| text(value, "sellerType"))?
        .to_ascii_lowercase();
    if !SELLER_TYPES.contains(&seller_type.as_str()) {
        return None;
    }
    let min_cents = cents(value.get("minCents"))?;
    let observed_at = observed_at(value)?;
    Some(Minimum {
        id_product,
        language,
        condition,
        finish,
        first_edition,
        seller_type,
        min_cents,
        offers: count(value.get("count")),
        counts_complete: value.get("countsComplete").and_then(Value::as_bool),
        observed_at,
    })
}

/// The facet key the table is unique on.
pub fn facet_key(minimum: &Minimum) -> String {
    [
        minimum.id_product.to_string(),
        minimum.language.clone(),
        minimum.condition.clone(),
        minimum.finish.clone(),
        minimum.first_edition.clone(),
        minimum.seller_type.clone(),
    ]
    .join("|")
}

/// Read the engine's output: the append-only `minimums.jsonl` (one record per
/// line), the `latest.json` facet map, a bare array of records, or one record.
/// A facet observed twice keeps the newer observation, since the table holds
/// one row per facet. Returns the records and how many were skipped.
pub fn parse_minimums(text: &str) -> Result<(Vec<Minimum>, usize), String> {
    let values: Vec<Value> = match serde_json::from_str::<Value>(text) {
        Ok(Value::Array(items)) => items.clone(),
        Ok(Value::Object(map)) => {
            if map.contains_key("idProduct") {
                vec![Value::Object(map)]
            } else {
                map.values().filter(|v| v.is_object()).cloned().collect()
            }
        }
        Ok(_) => return Err("input is not a record, an array or a facet map".into()),
        Err(whole) => {
            let mut items = Vec::new();
            for (number, line) in text.lines().enumerate() {
                if line.trim().is_empty() {
                    continue;
                }
                let value = serde_json::from_str::<Value>(line)
                    .map_err(|e| format!("line {}: {e} (as a whole file: {whole})", number + 1))?;
                items.push(value);
            }
            items
        }
    };
    let mut newest: Vec<(String, Minimum)> = Vec::new();
    let mut skipped = 0usize;
    for value in values {
        match record(&value) {
            Some(minimum) => {
                let key = facet_key(&minimum);
                match newest.iter().position(|(k, _)| *k == key) {
                    Some(at) => {
                        if newest[at].1.observed_at < minimum.observed_at {
                            newest[at].1 = minimum;
                        }
                    }
                    None => newest.push((key, minimum)),
                }
            }
            None => skipped += 1,
        }
    }
    newest.sort_by(|a, b| a.0.cmp(&b.0));
    Ok((newest.into_iter().map(|(_, m)| m).collect(), skipped))
}
