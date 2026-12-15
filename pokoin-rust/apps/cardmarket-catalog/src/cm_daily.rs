//! The price collector's daily per-condition file, and what the loader makes of
//! it: `<state-dir>/daily/daily-minimums-YYYY-MM-DD.jsonl`, JSON Lines, one
//! object per `(day, idProduct, language, condition, finish, firstEdition,
//! sellerType)` facet the collector's pages showed on that day, loaded into
//! `public.cardmarket_offer_daily` (migration 145).
//!
//! The file is another repository's output and this module treats it that way:
//! every unusable line is a counted skip, never a fatal error, because one line
//! the collector got wrong must not cost the day the forty thousand it got
//! right. The two things the loader refuses outright are the ones it cannot
//! recover from and cannot guess its way past: a file name that carries no day,
//! and a file with nothing loadable in it.
//!
//! Three contract rules shape the row:
//!
//!   * `condition` is a *floor* — an `NM` line is the cheapest offer at NM or
//!     better — so it is stored as the collector spelled it and never read as an
//!     exact grade (same six values as [`crate::cm_offers`], so the daily series
//!     and the latest-value table join);
//!   * `*` is a facet, not a wildcard: a `*` line and a specific line of the same
//!     product are two different questions Cardmarket answered, and adding them
//!     double-counts;
//!   * absence is not "no offers": a facet with no line that day was not walked,
//!     so the loader never writes a placeholder and never carries a value over.
//!
//! `minCents: null` is the collector's own "held with no price", which is an
//! answer to re-ask and not a price, so it is skipped like `cardmarket_offer_minimums`
//! skips it. `asked` is stored as given: it is the only thing that says whether
//! the day's walk aimed at this facet or merely passed it by.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde_json::Value;

use crate::cm_offers;

/// How long one load may run before Postgres stops it. A day's file is narrow
/// rows written in one transaction; a minute that does not finish is a wrong
/// file, not a slow database.
pub const STATEMENT_TIMEOUT_SECS: u64 = 60;

/// The contract's ok value, and the only `status` that means a price.
pub const OK_STATUS: &str = "ok";

/// The length of the `YYYY-MM-DD` a file name and every line carry.
const DAY_LEN: usize = "2026-11-12".len();

/// One line of the day's file, usable as a row.
#[derive(Clone, Debug, PartialEq)]
pub struct DailyOffer {
    pub id_product: i64,
    /// `YYYY-MM-DD`: the day of the file, which the line was required to agree to.
    pub day: String,
    /// Pokoin's key of Cardmarket's language facet, or `*`.
    pub language: String,
    /// `NM`, `SP`, `MP`, `PL`, `Poor` or `*`: a floor, see the module header.
    pub condition: String,
    /// `pro` or `private`.
    pub seller_type: String,
    /// `Y`, `N` or `*`: Pokémon reverse holo.
    pub finish: String,
    pub first_edition: String,
    /// EUR cents, always above zero.
    pub min_cents: i64,
    /// Offers behind the minimum; `None` when the collector could not count them.
    pub offer_count: Option<i64>,
    /// `Some(false)` when an offer page was truncated, so the minimum is the
    /// cheapest seen and the count is a lower bound.
    pub counts_complete: Option<bool>,
    /// True when the collector fetched this facet's own page and it came back ok.
    pub asked: bool,
    /// RFC 3339 UTC, as the collector wrote it.
    pub observed_at: String,
}

/// The facet one line describes: the seven columns the table is primary-keyed
/// on, in that order.
pub fn facet_key(offer: &DailyOffer) -> String {
    [
        offer.id_product.to_string(),
        offer.day.clone(),
        offer.language.clone(),
        offer.condition.clone(),
        offer.seller_type.clone(),
        offer.finish.clone(),
        offer.first_edition.clone(),
    ]
    .join("|")
}

/// Why a line did not become a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Skip {
    NotJson,
    NotOk,
    MissingField,
    BadDay,
    DayMismatch,
    BadProduct,
    BadLanguage,
    BadCondition,
    BadSellerType,
    BadFinish,
    BadFirstEdition,
    BadPrice,
    BadObservedAt,
    BadAsked,
    Duplicate,
}

impl Skip {
    /// The reason as the dry run prints it: what the collector has to fix, in
    /// the words a person reading a mail at 03:00 needs.
    pub fn label(self) -> &'static str {
        match self {
            Skip::NotJson => "line is not a JSON object",
            Skip::NotOk => "status is not ok",
            Skip::MissingField => "a field the contract puts on the line is absent",
            Skip::BadDay => "day is not a YYYY-MM-DD date",
            Skip::DayMismatch => "day is another day than the file's",
            Skip::BadProduct => "idProduct is not a Cardmarket product id",
            Skip::BadLanguage => "language is not one of Cardmarket's facet codes",
            Skip::BadCondition => "condition is not NM, SP, MP, PL, Poor or *",
            Skip::BadSellerType => "sellerType is neither pro nor private",
            Skip::BadFinish => "finish is neither Y, N nor *",
            Skip::BadFirstEdition => "firstEdition is neither Y, N nor *",
            Skip::BadPrice => "minCents is not a positive whole number of cents",
            Skip::BadObservedAt => "observedAt is not an RFC 3339 time",
            Skip::BadAsked => "asked is not true or false",
            Skip::Duplicate => "the facet was on the file twice; the newer line won",
        }
    }
}

/// One day's file as read: the counts a dry run prints and the rows a load
/// writes.
#[derive(Debug)]
pub struct DailyFile {
    pub day: String,
    /// Non-empty lines seen, whatever became of them.
    pub lines: usize,
    /// One row per facet: a facet seen twice keeps its newest observation.
    pub offers: Vec<DailyOffer>,
    pub skipped: BTreeMap<Skip, usize>,
}

impl DailyFile {
    /// Lines that reached the table's shape: what `--apply` writes.
    pub fn valid(&self) -> usize {
        self.offers.len()
    }

    pub fn skipped_total(&self) -> usize {
        self.skipped.values().sum()
    }

    /// Products the day touched — the figure the collector's own `--status`
    /// reports, so the two sides of the feed count the same thing.
    pub fn products(&self) -> usize {
        let mut ids: Vec<i64> = self.offers.iter().map(|offer| offer.id_product).collect();
        ids.sort_unstable();
        ids.dedup();
        ids.len()
    }

    fn skip(&mut self, reason: Skip) {
        *self.skipped.entry(reason).or_insert(0) += 1;
    }

    /// Take one validated line, newest wins. Every facet must reach Postgres
    /// exactly once: the staging table is keyed the same way, so a second row of
    /// one facet would abort the load of the whole day instead.
    fn keep(&mut self, index: &mut HashMap<String, usize>, offer: DailyOffer) {
        let key = facet_key(&offer);
        match index.get(&key).copied() {
            None => {
                index.insert(key, self.offers.len());
                self.offers.push(offer);
            }
            Some(at) => {
                if self.offers[at].observed_at < offer.observed_at {
                    self.offers[at] = offer;
                }
                self.skip(Skip::Duplicate);
            }
        }
    }

    /// The counts of one read. This is the whole output of a dry run, and the
    /// head of a real load: lines, rows, every reason a line was not a row,
    /// products and the day.
    pub fn summary(&self) -> String {
        let width = self
            .skipped
            .keys()
            .map(|reason| reason.label().len())
            .max()
            .unwrap_or(0);
        let mut out = format!(
            "day {}: {} lines, {} rows, {} lines skipped, {} products\n",
            self.day,
            self.lines,
            self.valid(),
            self.skipped_total(),
            self.products(),
        );
        for (reason, count) in &self.skipped {
            out.push_str(&format!(
                "{:<width$}  {:>6}\n",
                reason.label(),
                count,
                width = width
            ));
        }
        out
    }
}

/// `YYYY-MM-DD`, and only that: a real calendar day, whole, no time on it. The
/// shape is checked before `chrono` is asked, because `parse_from_str` reads
/// `-2026-11-1` as a date (a negative year) — and that is exactly the ten
/// characters a file name like `daily-minimums-2026-11-12.jsonl` shows before
/// its real day.
fn is_day(text: &str) -> bool {
    if text.len() != DAY_LEN {
        return false;
    }
    let bytes = text.as_bytes();
    for at in [0, 1, 2, 3, 5, 6, 8, 9] {
        if !bytes[at].is_ascii_digit() {
            return false;
        }
    }
    bytes[4] == b'-'
        && bytes[7] == b'-'
        && chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").is_ok()
}

/// The day a daily file's name carries — the first `YYYY-MM-DD` in it, which is
/// the collector's `daily-minimums-2026-11-12.jsonl`. `None` when the name says
/// no day: a loader that has to be *told* which day it is loading is a loader
/// that will one day load it into the wrong one, and a day written under another
/// day cannot be told apart from a real observation afterwards.
pub fn file_day(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    name.as_bytes().windows(DAY_LEN).find_map(|window| {
        let text = std::str::from_utf8(window).ok()?;
        is_day(text).then(|| text.to_string())
    })
}

fn present(value: &Value, key: &str) -> bool {
    !matches!(value.get(key), None | Some(Value::Null))
}

fn code(
    value: &Value,
    key: &str,
    wrong: Skip,
    map: impl Fn(&str) -> Option<String>,
) -> Result<String, Skip> {
    match value.get(key) {
        None | Some(Value::Null) => Err(Skip::MissingField),
        Some(Value::String(raw)) => map(raw.trim()).ok_or(wrong),
        Some(_) => Err(wrong),
    }
}

fn flag(value: &Value, key: &str, wrong: Skip) -> Result<String, Skip> {
    code(value, key, wrong, |raw| {
        let upper = raw.to_ascii_uppercase();
        cm_offers::FLAGS
            .iter()
            .find(|flag| **flag == upper.as_str())
            .map(|flag| (*flag).to_string())
    })
}

/// One line of the day's file, or the one reason it is not a row. `day` is the
/// day of the *file*: a line about another day is a skip whatever it claims.
fn offer(value: &Value, day: &str) -> Result<DailyOffer, Skip> {
    // The status first: a line that is not an ok observation is not a price, and
    // saying so is worth more than reporting its empty fields one by one.
    match value.get("status") {
        None | Some(Value::Null) => return Err(Skip::MissingField),
        Some(Value::String(status)) if status.trim().eq_ignore_ascii_case(OK_STATUS) => {}
        Some(_) => return Err(Skip::NotOk),
    }
    match value.get("day") {
        None | Some(Value::Null) => return Err(Skip::MissingField),
        Some(Value::String(line_day)) if is_day(line_day.trim()) => {
            if line_day.trim() != day {
                return Err(Skip::DayMismatch);
            }
        }
        Some(_) => return Err(Skip::BadDay),
    }
    let id_product = if present(value, "idProduct") {
        cm_offers::product_id(value).ok_or(Skip::BadProduct)?
    } else {
        return Err(Skip::MissingField);
    };
    let language = code(
        value,
        "language",
        Skip::BadLanguage,
        cm_offers::language_key,
    )?;
    let condition = code(
        value,
        "condition",
        Skip::BadCondition,
        cm_offers::condition_key,
    )?;
    let seller_type = code(value, "sellerType", Skip::BadSellerType, |raw| {
        let lower = raw.to_ascii_lowercase();
        cm_offers::SELLER_TYPES
            .iter()
            .find(|seller| **seller == lower.as_str())
            .map(|seller| (*seller).to_string())
    })?;
    let finish = flag(value, "finish", Skip::BadFinish)?;
    let first_edition = flag(value, "firstEdition", Skip::BadFirstEdition)?;
    // A price is a whole positive number of cents, and its absence is the same
    // answer as its null: no price, nothing for the series to hold.
    let min_cents = match value.get("minCents") {
        Some(Value::Number(number)) => number
            .as_i64()
            .filter(|cents| *cents > 0)
            .ok_or(Skip::BadPrice)?,
        _ => return Err(Skip::BadPrice),
    };
    let observed_at = match value.get("observedAt") {
        None | Some(Value::Null) => return Err(Skip::MissingField),
        Some(Value::String(raw)) => {
            let raw = raw.trim();
            if chrono::DateTime::parse_from_rfc3339(raw).is_ok() {
                raw.to_string()
            } else {
                return Err(Skip::BadObservedAt);
            }
        }
        Some(_) => return Err(Skip::BadObservedAt),
    };
    let asked = match value.get("asked") {
        None | Some(Value::Null) => return Err(Skip::MissingField),
        Some(Value::Bool(asked)) => *asked,
        Some(_) => return Err(Skip::BadAsked),
    };
    Ok(DailyOffer {
        id_product,
        day: day.to_string(),
        language,
        condition,
        seller_type,
        finish,
        first_edition,
        min_cents,
        // The two attributes of the facet, both nullable in the table: a count
        // the collector did not settle stays null rather than becoming a zero.
        offer_count: value
            .get("count")
            .and_then(Value::as_i64)
            .filter(|count| *count >= 0),
        counts_complete: value.get("countsComplete").and_then(Value::as_bool),
        asked,
        observed_at,
    })
}

/// Read one day's file. The day comes from the file name, so a line written on
/// 13 November that arrived in the 12 November file is skipped and counted rather
/// than loaded into a day it does not belong to.
pub fn parse(text: &str, day: &str) -> DailyFile {
    let mut file = DailyFile {
        day: day.to_string(),
        lines: 0,
        offers: Vec::new(),
        skipped: BTreeMap::new(),
    };
    let mut index: HashMap<String, usize> = HashMap::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        file.lines += 1;
        let value = match serde_json::from_str::<Value>(line) {
            Ok(value @ Value::Object(_)) => value,
            _ => {
                file.skip(Skip::NotJson);
                continue;
            }
        };
        match offer(&value, day) {
            Err(reason) => file.skip(reason),
            Ok(offer) => file.keep(&mut index, offer),
        }
    }
    file
}
