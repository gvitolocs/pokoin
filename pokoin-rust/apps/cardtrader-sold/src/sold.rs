//! `refresh_cardtrader_sold_daily`: observations → one row per blueprint, day
//! and slice (condition × language × reverse/foil × 1st edition × graded). An
//! inferred sale is priced at the cheapest other listing of its facet in the book of
//! the night it disappeared — see [`price_against_reference`].

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::Value;

use crate::fx::{FxMap, FxSet};

use crate::engine::{Day, Engine, Episode, Reason, Status, MIN_AGE_DAYS};
use crate::listing::{round_pkn, Listing, Strings, EMPTY, REVERSE_FACET};

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SoldKey {
    pub blueprint: i64,
    pub day: Day,
    pub condition: String,
    pub language: String,
    /// Pokémon: a reverse holo only. Every other game: any foil facet — [`row_reverse`].
    pub reverse: bool,
    pub first_edition: bool,
    pub graded: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SoldRow {
    pub key: SoldKey,
    pub median_pkn: f64,
    pub min_pkn: f64,
    pub max_pkn: f64,
    pub sold_qty: i64,
    pub listings: i64,
    pub sample_count: i64,
    pub graded_comments: Vec<String>,
}

/// What one facet's row accumulates: the prices it stores and the units, graded
/// comments and own-asking prices those prices came with.
type Group = (Vec<f64>, i64, BTreeSet<String>);

/// (night, facet, cheapest other ask) — what one book said about one facet on the night
/// it was taken. The engine records these while it walks the nights; [`Reference`] gathers
/// them per facet.
pub(crate) type NightFloor = (Day, FacetKey, f64);

impl SoldRow {
    /// A stored row, for the dry run that reports what a rewrite would change. `day` comes
    /// back as the text the table holds.
    pub fn from_json(row: &Value) -> Self {
        let number = |name: &str| row.get(name).and_then(Value::as_f64).unwrap_or(0.0);
        let text = |name: &str| {
            row.get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        Self {
            key: SoldKey {
                blueprint: row
                    .get("blueprint")
                    .and_then(Value::as_i64)
                    .unwrap_or_default(),
                day: row
                    .get("day")
                    .and_then(Value::as_str)
                    .and_then(|day| crate::nights::parse_date(day).ok())
                    .map_or(0, crate::nights::day_of),
                condition: text("condition"),
                language: text("language"),
                reverse: row.get("reverse").and_then(Value::as_bool).unwrap_or(false),
                first_edition: row
                    .get("firstEdition")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                graded: row.get("graded").and_then(Value::as_bool).unwrap_or(false),
            },
            median_pkn: number("median"),
            min_pkn: number("min"),
            max_pkn: number("max"),
            sold_qty: row.get("qty").and_then(Value::as_i64).unwrap_or(0),
            listings: row.get("listings").and_then(Value::as_i64).unwrap_or(0),
            sample_count: row.get("samples").and_then(Value::as_i64).unwrap_or(0),
            graded_comments: row
                .get("gradedComments")
                .and_then(Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
        }
    }

    /// The row's key as one line, for `--compare`'s diff report: a mismatch should be
    /// readable off the output, not re-derived from the table.
    pub fn key_text(&self) -> String {
        format!(
            "{} {} {}|{} rev={} 1st={} graded={}",
            self.key.blueprint,
            crate::nights::date_of(self.key.day),
            self.key.condition,
            self.key.language,
            self.key.reverse,
            self.key.first_edition,
            self.key.graded,
        )
    }

    /// Which facet fields differ from another row of the same blueprint and day. The
    /// blueprint and the day are already equal, so anything left here is a field the two
    /// writers spell or decide differently.
    fn facet_diff(&self, other: &Self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.key.condition != other.key.condition {
            out.push("condition");
        }
        if self.key.language != other.key.language {
            out.push("language");
        }
        if self.key.reverse != other.key.reverse {
            out.push("reverse");
        }
        if self.key.first_edition != other.key.first_edition {
            out.push("first_edition");
        }
        if self.key.graded != other.key.graded {
            out.push("graded");
        }
        out
    }
}

/// One reason's share of a key-set difference, with the examples an operator can look up.
#[derive(Clone, Debug, Default)]
pub struct DiffBucket {
    pub count: usize,
    pub examples: Vec<String>,
}

impl DiffBucket {
    fn push(&mut self, example: String, limit: usize) {
        self.count += 1;
        if self.examples.len() < limit {
            self.examples.push(example);
        }
    }
}

/// The two key sets compared, as the rows the stored table has and the engine does not
/// and the rows the engine wrote and the table does not, each bucketed by the reason that
/// follows from the keys alone. This reports a difference and never fixes one: the reason
/// says which side to read, [`sold_rows_guarded`]'s drops say which engine rule skipped a
/// listing, and `refresh_cardtrader_sold_daily`'s `where` says which SQL predicate.
///
/// `rewritten` is the set of nights a roll would replace and `partial` the ones whose
/// book covered part of the catalog. A difference on a partial night is that book's
/// doing, so its buckets carry the suffix and the unsuffixed counts say what the rules
/// differ on over the nights both sides really saw.
pub fn key_diff(
    stored: &[SoldRow],
    ours: &[SoldRow],
    rewritten: &BTreeSet<Day>,
    partial: &BTreeSet<Day>,
    examples: usize,
) -> (BTreeMap<String, DiffBucket>, BTreeMap<String, DiffBucket>) {
    use std::collections::{HashMap, HashSet};

    let mut ours_by_bp_day: HashMap<(i64, Day), Vec<&SoldRow>> = HashMap::new();
    let mut stored_by_bp_day: HashMap<(i64, Day), Vec<&SoldRow>> = HashMap::new();
    for row in ours {
        ours_by_bp_day
            .entry((row.key.blueprint, row.key.day))
            .or_default()
            .push(row);
    }
    for row in stored {
        stored_by_bp_day
            .entry((row.key.blueprint, row.key.day))
            .or_default()
            .push(row);
    }
    let ours_keys: HashSet<&SoldKey> = ours.iter().map(|row| &row.key).collect();
    let stored_keys: HashSet<&SoldKey> = stored.iter().map(|row| &row.key).collect();

    // One pass per side: a row is missing from the other side because that side has no
    // row for the blueprint-day at all, or because a row is there under a facet this one
    // does not match. The second case names the field, which is the whole point.
    let diff = |left: &[SoldRow],
                right_keys: &HashSet<&SoldKey>,
                right_by_bp_day: &HashMap<(i64, Day), Vec<&SoldRow>>,
                right_name: &str|
     -> BTreeMap<String, DiffBucket> {
        let mut out: BTreeMap<String, DiffBucket> = BTreeMap::new();
        let mut slot = |reason: String, example: String| {
            out.entry(reason).or_default().push(example, examples)
        };
        for row in left {
            if right_keys.contains(&row.key) {
                continue;
            }
            // A night the replay has no book for is never rewritten, so a difference
            // there is not something this roll would change. A night whose book covered
            // part of the catalog is not either, and is counted under its own name: the
            // expansions the dump never reached are missing from it, not sold.
            let tail = if partial.contains(&row.key.day) {
                "_partial_night"
            } else if rewritten.contains(&row.key.day) {
                ""
            } else {
                slot("day_not_rewritten".to_string(), row.key_text());
                continue;
            };
            match right_by_bp_day.get(&(row.key.blueprint, row.key.day)) {
                None => slot(
                    format!("no_{name}_row_for_blueprint_day{tail}", name = right_name),
                    format!("{} (no {} row for it at all)", row.key_text(), right_name),
                ),
                Some(candidates) => {
                    // Prefer a candidate that agrees where the row can be matched, so the
                    // field that actually disagrees is the one reported.
                    let found = candidates
                        .iter()
                        .map(|other| (row.facet_diff(other), other))
                        .min_by_key(|(fields, _)| fields.len());
                    match found {
                        Some((fields, other)) if !fields.is_empty() => slot(
                            format!("{fields}{tail}", fields = fields.join("+")),
                            format!("{} ({} {})", row.key_text(), right_name, other.key_text()),
                        ),
                        // Same blueprint, same day, every facet field equal, and still no
                        // matching key: only a duplicate row on one side can do that.
                        _ => slot(
                            format!("duplicate_{name}_key{tail}", name = right_name),
                            row.key_text(),
                        ),
                    }
                }
            }
        }
        out
    };

    let only_stored = diff(stored, &ours_keys, &ours_by_bp_day, "engine");
    let only_ours = diff(ours, &stored_keys, &stored_by_bp_day, "stored");
    (only_stored, only_ours)
}

/// How many rows differ from a stored row in `reverse` and nothing else: same blueprint,
/// same night, same condition, language, edition and grading, the flag the other way.
/// `--compare` prints it per database, because that one field is the whole of the Pokémon
/// facet rule [`row_reverse`] changed and the lead has to see its size on production
/// before any write. A pair is counted once, and only when both sides actually have the
/// row, so a night the engine never priced contributes nothing.
pub fn reverse_only_pairs(
    stored: &[SoldRow],
    ours: &[SoldRow],
    examples: usize,
) -> (usize, Vec<String>) {
    use std::collections::HashMap;

    // The key without the flag: what two rows must share to be the same row arguing about
    // one column.
    type Slot<'a> = (i64, Day, &'a str, &'a str, bool, bool);
    fn slot(row: &SoldRow) -> Slot<'_> {
        (
            row.key.blueprint,
            row.key.day,
            row.key.condition.as_str(),
            row.key.language.as_str(),
            row.key.first_edition,
            row.key.graded,
        )
    }
    let mut open: HashMap<Slot<'_>, Vec<&SoldRow>> = HashMap::new();
    for row in ours {
        open.entry(slot(row)).or_default().push(row);
    }
    let mut pairs = 0;
    let mut out: Vec<String> = Vec::new();
    for row in stored {
        let Some(candidates) = open.get_mut(&slot(row)) else {
            continue;
        };
        let Some(found) = candidates
            .iter()
            .position(|other| other.key.reverse != row.key.reverse)
        else {
            continue;
        };
        let other = candidates.remove(found);
        pairs += 1;
        if out.len() < examples {
            out.push(format!("{} -> {}", row.key_text(), other.key_text()));
        }
    }
    (pairs, out)
}

/// A removed-listing "sale" priced more than this many times its facet's
/// reference is an overpriced ask a seller pulled, not a copy that changed hands.
/// The row stays in `cardtrader_market_listing_removed_history` untouched; only
/// its contribution to the sold series is skipped. A sale the guard rejects is not
/// thrown away at once: it waits as a pending observation, and a level the facet
/// keeps returning to counts — see [`level_recovers`].
pub const OUTLIER_FACTOR: f64 = 10.0;
/// `pro_floor_all_sql` reads an offer no dump saw for this many days as gone.
const OUTLIER_ASK_DAYS: Day = 3;
/// The trailing days of counted sales a facet's own series is measured over.
const OUTLIER_MEDIAN_DAYS: Day = 30;
/// One value is a price, not a median: neither a lone ask nor a lone counted sale
/// is a reference.
const OUTLIER_MEDIAN_SAMPLES: usize = 2;
/// How far a pending observation may sit from a rejected sale and still be the same
/// level. Recovery asks for a price the facet keeps returning to, not for anything
/// within [`OUTLIER_FACTOR`], so a pending observation outside this band neither
/// confirms nor blocks the candidate — see [`level_recovers`].
const LEVEL_BAND: f64 = 2.0;

/// Which listings of a facet form its reference set — the cheapest copy of the night's
/// book a sold row is priced from and the facet's ask median. `true` is only the clean
/// CardTrader Zero (hub-eligible) listings, so non-Zero direct-shipping asks never
/// distort the green sold line up or down.
pub const REFERENCE_ZERO_ONLY: bool = true;

/// Nearby-day radius (in days) when an exact night has no recorded Zero floor
/// (for example a missed dump night or a 1-day Zero stockout).
const NEARBY_FLOOR_DAYS: Day = 7;

/// Maximum upward adjustment allowed when raising a non-Zero sale to a remaining Zero
/// floor: normal Zero vs direct-shipping spreads on bulk cards stay within +100 PKN
/// (€0.50) or 3×; anything far above both is a lone placeholder Zero listing (e.g.
/// €100.64 / €1,000.64 / €10,001.64) and must be skipped rather than inflating the row.
const MAX_NON_ZERO_RAISE_RATIO: f64 = 3.0;
const MAX_NON_ZERO_RAISE_DELTA_PKN: f64 = 100.0;

/// Normalized facet key matching `SoldKey`'s condition, language, finish, first edition
/// and grading dimensions so every sale on a green-line slice looks up the exact same
/// CardTrader Zero ask bucket. Signed and altered copies never split into empty buckets
/// and never act as clean Zero reference asks (`is_reference` excludes them).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct FacetKey {
    blueprint: i64,
    condition: u32,
    language: u32,
    /// Pokémon: reverse holo flag (0 or 1), matching `row_reverse(true, ...)`.
    /// Other games: interned foil facet (`""`, `"foil"`, `"rainbow foil"`, `"cold foil"`, …)
    /// so distinct foil sub-types keep separate Zero floors.
    finish: u32,
    first_edition: bool,
    graded: bool,
}

impl FacetKey {
    pub(crate) fn of(listing: &Listing, pokemon: bool) -> Self {
        Self {
            blueprint: listing.blueprint,
            condition: listing.sold_condition,
            language: listing.sold_language,
            finish: if pokemon {
                u32::from(listing.is_reverse)
            } else {
                listing.foil
            },
            first_edition: listing.first_edition,
            graded: listing.graded,
        }
    }
}

/// Whether one provisional sale price enters its day's median. The reference is the
/// larger of `ask_median` — the median of the facet's live asks — and `sold_median`,
/// the median of the sales this facet counted over the trailing month. Taking the
/// larger is what stops one cheap listing from pulling a whole facet's series out:
/// a sale is skipped only when it is over `OUTLIER_FACTOR` times both of them. A
/// facet with neither reference counts as it did before the guard, and exactly
/// `OUTLIER_FACTOR` times still counts.
pub fn counts_as_sale(price: f64, ask_median: Option<f64>, sold_median: Option<f64>) -> bool {
    let reference = [ask_median, sold_median]
        .into_iter()
        .flatten()
        .filter(|value| *value > 0.0)
        .fold(0.0, f64::max);
    reference == 0.0 || price <= reference * OUTLIER_FACTOR
}

/// The middle of a count, or the mean of the two middles — `percentile_cont(0.5)`.
fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    percentile_cont(&values, 0.5)
}

/// A facet's median current live ask: a lone ask is a price, not a reference, so a
/// facet with one ask has none at all and no single cheap seller can pull a whole
/// facet's series down.
pub fn ask_median(asks: &[f64]) -> Option<f64> {
    (asks.len() >= OUTLIER_MEDIAN_SAMPLES).then(|| median(asks.to_vec()))
}

/// Whether a listing of a facet belongs to the reference set that prices a sale:
/// never signed or altered, and only Zero (hub-eligible) copies when `zero_only` is true.
pub fn is_reference(listing: &Listing, zero_only: bool) -> bool {
    !listing.signed && !listing.altered && (!zero_only || listing.zero)
}

/// One copy of the facet still on the book when the replay ended: the last price it
/// carried and the last night a dump saw it, which is all [`Reference::ask_median`]
/// needs. The cap does not read these — see [`Reference::floors`].
struct LiveCopy {
    last_seen: Day,
    price: f64,
}

/// A facet's reference for the whole replay, in the two shapes its two rules need.
///
/// [`Reference::floors`] is the owner's rule's reference: what the facet's book looked
/// like on each night a sale of it vanished. [`Reference::ask_median`] is the merged
/// guard's ask reference, over the copies that survived to the end of the replay, and
/// it is only consulted for a sale with no floor on its night.
#[derive(Default)]
pub struct Reference {
    copies: Vec<LiveCopy>,
    floors: BTreeMap<Day, f64>,
}

impl Reference {
    /// The facet's cheapest clean Zero listing in the book of night `day`, as the replay
    /// recorded it while it walked that night.
    pub fn cheapest_on(&self, day: Day) -> Option<f64> {
        self.floors.get(&day).copied()
    }

    /// The facet's cheapest clean Zero listing on `day`, or the closest recorded night
    /// within `±max_gap` days (for missed dump nights or single-day stockouts).
    pub fn cheapest_near(&self, day: Day, max_gap: Day) -> Option<f64> {
        if let Some(exact) = self.cheapest_on(day) {
            return Some(exact);
        }
        let mut best: Option<(Day, f64)> = None;
        for (&d, &price) in &self.floors {
            let gap = (d - day).abs();
            if gap > max_gap {
                continue;
            }
            best = match best {
                None => Some((gap, price)),
                Some((best_gap, best_price)) => {
                    if gap < best_gap || (gap == best_gap && price < best_price) {
                        Some((gap, price))
                    } else {
                        Some((best_gap, best_price))
                    }
                }
            };
        }
        best.map(|(_, price)| price)
    }

    /// The cheapest surviving clean Zero listing on the facet at the end of the replay.
    pub fn live_zero_floor(&self) -> Option<f64> {
        self.copies.iter().map(|copy| copy.price).reduce(f64::min)
    }

    /// The same facet's median ask as of `as_of`, one ask being a price and not a
    /// median, exactly as the merged guard measured it.
    pub fn ask_median(&self, as_of: Day) -> Option<f64> {
        let prices: Vec<f64> = self
            .copies
            .iter()
            .filter(|copy| copy.last_seen >= as_of - OUTLIER_ASK_DAYS)
            .map(|copy| copy.price)
            .collect();
        ask_median(&prices)
    }
}

/// Each facet's reference set. The floors come from the replay itself, and the live
/// copies are read the way `pro_floor_all_sql` reads the book: copies left, not a
/// seller on vacation, priced above zero, and (since it is a book of live listings)
/// seen by a dump. The in-memory listing carries no seller type, so that last SQL
/// filter is not applied here.
pub(crate) fn reference_sets(engine: &Engine) -> FxMap<FacetKey, Reference> {
    let mut sets: FxMap<FacetKey, Reference> = FxMap::default();
    for book in engine.books.values() {
        for snap in book.values() {
            let listing = &snap.listing;
            if listing.quantity <= 0
                || listing.on_vacation
                || engine.seller_on_vacation(listing.seller)
                || !is_reference(listing, REFERENCE_ZERO_ONLY)
            {
                continue;
            }
            let Some(price) = listing.price_pkn.filter(|price| *price > 0.0) else {
                continue;
            };
            let reference = sets
                .entry(FacetKey::of(listing, engine.pokemon))
                .or_default();
            reference.copies.push(LiveCopy {
                last_seen: snap.last_seen,
                price,
            });
        }
    }
    for &(day, facet, price) in engine.floors() {
        sets.entry(facet)
            .or_default()
            .floors
            .entry(day)
            .and_modify(|existing| *existing = existing.min(price))
            .or_insert(price);
    }
    sets
}

/// Prices every sale (both `InferredSale` and `QuantityDecreased`) at that day's cheapest
/// clean CardTrader Zero listing for the matching normalized facet (`condition × language ×
/// finish × first_edition × graded`).
///
/// - When `cheapest` (that day's cheapest clean Zero ask, or a nearby/live Zero floor) is
///   present:
///   - A clean Zero listing that itself vanished below `cheapest` (within
///     [`MIN_ZERO_UNDERFLOOR_RATIO`]) WAS the cheapest Zero listing that day and keeps its
///     own price.
///   - Every other sale (overpriced asks, quantity drops on expensive stacks, non-Zero
///     direct-shipping asks below the Zero floor, signed/altered copies) is priced at
///     `cheapest`.
/// - When no Zero floor exists anywhere in the replay for this facet:
///   - Signed/altered copies and raw non-Zero copies are skipped so unreferenced asks never
///     inject spikes onto the green sold line.
///   - Clean Zero copies (the sole Zero listing sold out) and graded slabs fall back to
///     the existing `counts_as_sale` / `level_recovers` outlier guard.
#[allow(clippy::too_many_arguments)] // one argument per input the rule reads
pub(crate) fn price_against_reference(
    zero: bool,
    clean: bool,
    graded: bool,
    price: f64,
    cheapest: Option<f64>,
    ask_median: Option<f64>,
    sold_median: Option<f64>,
    day: Day,
    pending: &[Pending],
    seller: u32,
) -> SalePrice {
    if let Some(cheapest) = cheapest {
        if zero && clean && price < cheapest {
            return SalePrice::Own(price);
        }
        if !zero
            && cheapest > price * MAX_NON_ZERO_RAISE_RATIO
            && cheapest > price + MAX_NON_ZERO_RAISE_DELTA_PKN
        {
            return SalePrice::Skipped;
        }
        return SalePrice::Capped(cheapest);
    }
    if !clean || (!zero && !graded) {
        return SalePrice::Skipped;
    }
    if counts_as_sale(price, ask_median, sold_median) || level_recovers(day, price, seller, pending)
    {
        return SalePrice::Own(price);
    }
    SalePrice::Skipped
}

/// What [`price_against_reference`] decided about one provisional sale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SalePrice {
    /// The sale at its own price: it was the cheapest copy, or nothing else was live.
    Own(f64),
    /// The sale at the facet's cheapest live copy, which is below its own price.
    Capped(f64),
    /// The guard rejected it and no repeated level recovered it.
    Skipped,
}

/// A sale the guard rejected, kept for the rest of the run as its facet's own
/// pending observation. Nothing is stored: the next night's replay starts from the
/// book again, and a level that is real shows up in the book every time.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pending {
    day: Day,
    price: f64,
    seller: u32,
}

/// Whether a rejected sale is a level the facet keeps returning to rather than one
/// ask that left. It counts when pending observations within [`LEVEL_BAND`] of its
/// price — the only ones that speak to this candidate, the rest being different
/// events — sit on at least [`OUTLIER_MEDIAN_SAMPLES`] distinct days before it: one
/// is a price, not a repetition, and two rejections of the same day are one event.
/// Sellers count too: a single seller pulling and relisting the same stack is the
/// same listing leaving twice, so where a seller is known the confirming set needs
/// [`OUTLIER_MEDIAN_SAMPLES`] of them.
fn level_recovers(day: Day, price: f64, seller: u32, pending: &[Pending]) -> bool {
    let earlier: Vec<&Pending> = pending
        .iter()
        .filter(|seen| seen.day < day)
        .filter(|seen| seen.price * LEVEL_BAND >= price && seen.price <= price * LEVEL_BAND)
        .collect();
    let days: BTreeSet<Day> = earlier.iter().map(|seen| seen.day).collect();
    if days.len() < OUTLIER_MEDIAN_SAMPLES {
        return false;
    }
    let sellers: FxSet<u32> = earlier
        .iter()
        .map(|seen| seen.seller)
        .chain([seller])
        .filter(|known| *known != EMPTY)
        .collect();
    // A confirming set with no seller known at all measures nothing, so the day
    // count alone decides it.
    sellers.is_empty() || sellers.len() >= OUTLIER_MEDIAN_SAMPLES
}

/// One sale the roll may count, with everything the row needs.
struct Sale {
    facet: FacetKey,
    key: SoldKey,
    price: f64,
    quantity: i64,
    seller: u32,
    /// Seller is Zero (hub-eligible) for this listing.
    zero: bool,
    /// Listing is neither signed nor altered.
    clean: bool,
    comment: Option<Box<str>>,
}

/// Why one removal episode is not a sold row. The `--compare` pass counts these per
/// reason so the difference against the stored table can be attributed rather than
/// argued about; nothing here changes what the roll writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Drop {
    /// No reason that sells: id rotation, vacation, a whole-shop withdraw, a cutover.
    NotSale,
    /// No dump in this replay ever saw the listing, so its price is not ours to know.
    NotObserved,
    /// The event was taken back: a suspicious night, or a copy that came back.
    NotProvisional,
    /// Listed for less than [`MIN_AGE_DAYS`], which the rules do not treat as a listing.
    TooYoung,
    /// No positive PKN price on the row.
    NoPrice,
    /// That listing id vanished on more than one day, so no single day can be blamed.
    SoldTwice,
    /// A copy of that listing id is still on the book.
    StillListed,
    /// Its condition or language has no sold code, so there is no facet to key it on.
    NoKey,
}

impl Drop {
    pub fn name(self) -> &'static str {
        match self {
            Drop::NotSale => "not_a_sale_reason",
            Drop::NotObserved => "never_seen_by_a_dump",
            Drop::NotProvisional => "event_retracted",
            Drop::TooYoung => "listed_under_three_days",
            Drop::NoPrice => "no_positive_price",
            Drop::SoldTwice => "same_listing_sold_twice",
            Drop::StillListed => "copy_still_on_the_book",
            Drop::NoKey => "no_condition_or_language",
        }
    }
}

/// The episode as the roll sees it: a sale, or the first rule of [`sale_of`] that
/// refused it.
fn sale_of(
    strings: &Strings,
    episode: &Episode,
    sale_days: &FxMap<u64, BTreeSet<Day>>,
    live: &FxSet<u64>,
    pokemon: bool,
) -> Result<Sale, Drop> {
    if !episode.reason.is_sale() {
        // The engine already names a young removal its own reason, so the two rules that
        // refuse a removal get two buckets here.
        return Err(if episode.reason == Reason::YoungListingRemoved {
            Drop::TooYoung
        } else {
            Drop::NotSale
        });
    }
    if !episode.observed {
        return Err(Drop::NotObserved);
    }
    if episode.status != Status::Provisional {
        return Err(Drop::NotProvisional);
    }
    if episode.first_seen > episode.removed_day - MIN_AGE_DAYS {
        return Err(Drop::TooYoung);
    }
    let Some(price) = episode.listing.price_pkn.filter(|price| *price > 0.0) else {
        return Err(Drop::NoPrice);
    };
    if episode.reason == Reason::InferredSale {
        let once = sale_days
            .get(&episode.listing.id)
            .is_some_and(|days| days.len() == 1);
        if !once {
            return Err(Drop::SoldTwice);
        }
        if live.contains(&episode.listing.id) {
            return Err(Drop::StillListed);
        }
    }
    let facet = FacetKey::of(&episode.listing, pokemon);
    let Some(key) = sold_key(strings, &episode.listing, episode.removed_day, pokemon) else {
        return Err(Drop::NoKey);
    };
    Ok(Sale {
        facet,
        key,
        price,
        quantity: i64::from(episode.listing.quantity),
        seller: episode.listing.seller,
        zero: episode.listing.zero,
        clean: !episode.listing.signed && !episode.listing.altered,
        comment: episode.listing.comment.clone(),
    })
}

/// The row's `reverse` column from the listing's foil facet.
///
/// Pokémon: [`crate::listing::listing_is_reverse`], so a cold foil, a rainbow foil or a
/// "Gold Cold Foil" is an ordinary copy of the printing and only a reverse holo is
/// `reverse` — exactly what
/// `refresh_cardtrader_sold_daily` writes (`scripts/sql/cardtrader-listing-qty-diff.sql:72`-`86`,
/// called at `scripts/sql/sanitize-same-stack-still-listed-inferred-sales.sql:142`-`146`) and
/// what the sold graph's reader expects (`crates/external/src/price_sources.rs:98`-`101`:
/// "Pokémon's only finish is reverse"). Before this rule the engine wrote any facet as
/// `reverse`, which folded a Pokémon cold-foil sale into its reverse-holo row.
///
/// Every other game: any foil facet, unchanged, because the 15 game databases were filled
/// that way and their readers still read it that way.
pub fn row_reverse(pokemon: bool, facet: &str) -> bool {
    if pokemon {
        facet == REVERSE_FACET
    } else {
        !facet.is_empty()
    }
}

/// The row's sold facet: the collapsed condition and the sold language, exactly
/// as the graph's slices read them.
fn sold_key(strings: &Strings, listing: &Listing, day: Day, pokemon: bool) -> Option<SoldKey> {
    if listing.sold_condition == EMPTY || listing.sold_language == EMPTY {
        return None;
    }
    Some(SoldKey {
        blueprint: listing.blueprint,
        day,
        condition: strings.get(listing.sold_condition).to_string(),
        language: strings.get(listing.sold_language).to_string(),
        reverse: if pokemon {
            listing.is_reverse
        } else {
            listing.is_foil
        },
        first_edition: listing.first_edition,
        graded: listing.graded,
    })
}

/// The facet's median of the sales the guard kept before `day` — never the day
/// under judgment, so an outlier cannot vouch for itself — when that series has
/// the samples a median needs.
fn median_before(counted: &VecDeque<(Day, f64)>, day: Day) -> Option<f64> {
    let prices: Vec<f64> = counted
        .iter()
        .filter(|(seen, _)| *seen < day)
        .map(|(_, price)| *price)
        .collect();
    if prices.len() < OUTLIER_MEDIAN_SAMPLES {
        return None;
    }
    Some(median(prices))
}

/// Rows for removed days in `[from, to]`, from the engine's final state (the
/// last night's full rebuild). Every night is priced from the replay's own book.
pub fn sold_rows(engine: &Engine, strings: &Strings, from: Day, to: Day) -> Vec<SoldRow> {
    sold_rows_guarded(engine, strings, from, to).0
}

/// The roll with what it decided: the rows, per removed day how many sale rows the
/// outlier guard skipped, and per reason how many removals in the window never became a
/// sale row at all. A skipped sale is pending, not lost: a level its facet keeps
/// returning to counts, and the days that waited for it stay out of the series.
pub fn sold_rows_guarded(
    engine: &Engine,
    strings: &Strings,
    from: Day,
    to: Day,
) -> (Vec<SoldRow>, BTreeMap<Day, usize>, BTreeMap<Drop, usize>) {
    // once_sold: a vanished listing counts on exactly one day.
    let mut sale_days: FxMap<u64, BTreeSet<Day>> = FxMap::default();
    for episode in engine
        .episodes
        .iter()
        .filter(|e| e.observed && e.reason != Reason::QuantityDecreased)
    {
        sale_days
            .entry(episode.listing.id)
            .or_default()
            .insert(episode.removed_day);
    }
    let live = engine.live_listing_ids();
    let references = reference_sets(engine);
    // Every sale of the replay, by facet and then by day, so each day is measured
    // against the sales the nights before it already counted. The refusals are counted
    // for the days this pass writes, which is what `--compare` attributes a row-count
    // difference with.
    let mut sales: Vec<Sale> = Vec::new();
    let mut drops: BTreeMap<Drop, usize> = BTreeMap::new();
    for episode in engine.episodes.iter() {
        match sale_of(strings, episode, &sale_days, &live, engine.pokemon) {
            Ok(sale) => sales.push(sale),
            Err(drop) => {
                if episode.removed_day >= from && episode.removed_day <= to {
                    *drops.entry(drop).or_default() += 1;
                }
            }
        }
    }
    sales.sort_unstable_by_key(|sale| (sale.facet, sale.key.day));

    // Precompute the day-level cheapest clean Zero price per (facet, day): the minimum of
    // that night's remaining Zero asks (or nearby/live Zero floor) and any clean Zero copy
    // that itself vanished on that day. A clean Zero listing that sold out below a lone
    // placeholder remaining Zero ask (e.g. €1,000.64) WAS the true cheapest Zero listing
    // that day.
    let mut day_zero_floor: FxMap<(FacetKey, Day), f64> = FxMap::default();
    for sale in &sales {
        let key = (sale.facet, sale.key.day);
        let entry = day_zero_floor.entry(key);
        let base = references.get(&sale.facet).and_then(|book| {
            book.cheapest_near(sale.key.day, NEARBY_FLOOR_DAYS)
                .or_else(|| book.live_zero_floor())
        });
        let candidate = if sale.zero && sale.clean {
            base.map(|floor| sale.price.min(floor))
        } else {
            base
        };
        if let Some(price) = candidate {
            entry
                .and_modify(|existing| *existing = existing.min(price))
                .or_insert(price);
        }
    }

    let mut groups: BTreeMap<SoldKey, Group> = BTreeMap::new();
    let mut skipped: BTreeMap<Day, usize> = BTreeMap::new();
    let mut counted: VecDeque<(Day, f64)> = VecDeque::new();
    let mut pending: Vec<Pending> = Vec::new();
    let mut facet: Option<FacetKey> = None;
    for sale in sales.iter() {
        // The replay reaches further back than the roll writes: an older day only
        // feeds the median the written days are measured against.
        let in_window = sale.key.day >= from && sale.key.day <= to;
        if facet != Some(sale.facet) {
            facet = Some(sale.facet);
            counted.clear();
            pending.clear();
        }
        while counted
            .front()
            .is_some_and(|(seen, _)| *seen < sale.key.day - OUTLIER_MEDIAN_DAYS)
        {
            counted.pop_front();
        }
        pending.retain(|seen| seen.day >= sale.key.day - OUTLIER_MEDIAN_DAYS);
        let book = references.get(&sale.facet);
        let cheapest = day_zero_floor.get(&(sale.facet, sale.key.day)).copied();
        let decided = price_against_reference(
            sale.zero,
            sale.clean,
            sale.key.graded,
            sale.price,
            cheapest,
            book.and_then(|set| set.ask_median(sale.key.day)),
            median_before(&counted, sale.key.day),
            sale.key.day,
            &pending,
            sale.seller,
        );
        let price = match decided {
            SalePrice::Skipped => {
                pending.push(Pending {
                    day: sale.key.day,
                    price: sale.price,
                    seller: sale.seller,
                });
                if in_window {
                    *skipped.entry(sale.key.day).or_default() += 1;
                }
                continue;
            }
            SalePrice::Own(price) => price,
            SalePrice::Capped(price) => price,
        };
        // Feed the accepted Zero-grounded price into the trailing median so unreferenced
        // outlier asks cannot distort subsequent days.
        counted.push_back((sale.key.day, price));
        if !in_window {
            continue;
        }
        let entry = groups
            .entry(sale.key.clone())
            .or_insert_with(|| (Vec::new(), 0, BTreeSet::new()));
        entry.0.push(price);
        entry.1 += sale.quantity;
        if sale.key.graded {
            if let Some(comment) = &sale.comment {
                entry.2.insert(comment.to_string());
            }
        }
    }
    let rows = groups
        .into_iter()
        .map(|(key, (mut prices, quantity, comments))| {
            prices.sort_by(f64::total_cmp);
            let count = prices.len() as i64;
            SoldRow {
                graded_comments: if key.graded {
                    comments.into_iter().collect()
                } else {
                    Vec::new()
                },
                key,
                // The prices are whole PKN by the time they get here (`listing::price_pkn`
                // rounds the conversion); the interpolated median of an even count is the
                // one value this roll can still halve, and `cardtrader_sold_daily` has no
                // scale to hold it. Rounding all three keeps every report surface whole.
                median_pkn: round_pkn(percentile_cont(&prices, 0.5)),
                min_pkn: round_pkn(prices[0]),
                max_pkn: round_pkn(prices[prices.len() - 1]),
                sold_qty: quantity,
                listings: count,
                sample_count: count,
            }
        })
        .collect();
    (rows, skipped, drops)
}

/// Postgres `percentile_cont` over sorted values.
pub fn percentile_cont(sorted: &[f64], fraction: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let position = fraction * (sorted.len() - 1) as f64;
    let low = position.floor() as usize;
    let high = position.ceil() as usize;
    sorted[low] + (sorted[high] - sorted[low]) * (position - low as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Night;
    use crate::listing::Shaper;
    use serde_json::json;
    use std::collections::HashMap;

    #[allow(clippy::too_many_arguments)]
    fn make_listing(
        shaper: &mut Shaper,
        id: u64,
        seller: u64,
        qty: i32,
        price_eur: f64,
        condition: &str,
        zero: bool,
        signed: bool,
    ) -> Listing {
        shaper
            .listing(
                &json!({
                    "id": id,
                    "blueprint_id": 418526,
                    "quantity": qty,
                    "price": { "cents": (price_eur * 100.0).round() as i64, "currency": "EUR" },
                    "user": {
                        "id": seller,
                        "username": format!("seller_{seller}"),
                        "can_sell_via_hub": zero,
                    },
                    "properties_hash": {
                        "condition": condition,
                        "pokemon_language": "en",
                        "pokemon_reverse": false,
                        "signed": signed,
                    }
                }),
                None,
            )
            .expect("listing")
    }

    #[test]
    fn prices_inferred_and_quantity_drop_at_cheapest_zero_listing() {
        let mut shaper = Shaper::new(0.005, HashMap::new());
        let mut engine = Engine::default();
        engine.pokemon = true;

        // Days 100..=103: warmup with:
        // - listing 1: cheap non-Zero direct-shipping ask (0.04 EUR = 8 PKN)
        // - listing 2: cheapest clean Zero ask (0.11 EUR = 22 PKN)
        // - listing 3: overpriced Zero stack (0.33 EUR = 66 PKN, qty 3)
        // - listing 4: signed Zero ask (0.05 EUR = 10 PKN) — must NOT set clean floor
        for day in 100..=103 {
            let rows = vec![
                make_listing(&mut shaper, 1, 10, 1, 0.04, "Near Mint", false, false),
                make_listing(&mut shaper, 2, 20, 1, 0.11, "NM", true, false),
                make_listing(&mut shaper, 3, 30, 3, 0.33, "Near Mint", true, false),
                make_listing(&mut shaper, 4, 40, 1, 0.05, "Near Mint", true, true),
            ];
            let night = Night::new(day);
            engine.expansion(night, 1, rows);
            engine.finalize(night);
        }

        // Day 104: cheap non-Zero listing 1 (8 PKN) vanishes (InferredSale, confirmed over
        // days 104..=106). Day 107: overpriced Zero stack 3 (66 PKN) drops qty 3 -> 2
        // (QuantityDecreased). Both days must price at the cheapest clean Zero ask (22 PKN),
        // ignoring both the cheaper non-Zero ask (8 PKN) and the signed Zero ask (10 PKN).
        for day in 104..=107 {
            let qty3 = if day == 107 { 2 } else { 3 };
            let rows = vec![
                make_listing(&mut shaper, 2, 20, 1, 0.11, "NM", true, false),
                make_listing(&mut shaper, 3, 30, qty3, 0.33, "Near Mint", true, false),
                make_listing(&mut shaper, 4, 40, 1, 0.05, "Near Mint", true, true),
            ];
            let night = Night::new(day);
            engine.expansion(night, 1, rows);
            engine.finalize(night);
        }

        let rows = sold_rows(&engine, &shaper.strings, 104, 107);
        assert_eq!(rows.len(), 2);
        // Day 104: InferredSale of non-Zero listing 1 priced at Zero floor 22 PKN
        assert_eq!(rows[0].key.day, 104);
        assert_eq!(rows[0].key.condition, "NM");
        assert_eq!(rows[0].key.language, "EN");
        assert_eq!(rows[0].median_pkn, 22.0);
        assert_eq!(rows[0].min_pkn, 22.0);
        assert_eq!(rows[0].max_pkn, 22.0);
        assert_eq!(rows[0].sold_qty, 1);
        // Day 107: QuantityDecreased on overpriced 66 PKN stack priced at Zero floor 22 PKN
        assert_eq!(rows[1].key.day, 107);
        assert_eq!(rows[1].median_pkn, 22.0);
        assert_eq!(rows[1].min_pkn, 22.0);
        assert_eq!(rows[1].max_pkn, 22.0);
        assert_eq!(rows[1].sold_qty, 1);
    }

    #[test]
    fn vanished_cheapest_zero_keeps_its_own_price_over_higher_remaining_zero() {
        let mut shaper = Shaper::new(0.005, HashMap::new());
        let mut engine = Engine::default();
        engine.pokemon = true;

        for day in 100..=103 {
            let rows = vec![
                make_listing(&mut shaper, 1, 10, 1, 0.10, "Near Mint", true, false), // 20 PKN
                make_listing(&mut shaper, 2, 20, 1, 0.14, "Near Mint", true, false), // 28 PKN
            ];
            let night = Night::new(day);
            engine.expansion(night, 1, rows);
            engine.finalize(night);
        }
        // Day 104: cheapest Zero (20 PKN) sells out; remaining Zero is 28 PKN.
        for day in 104..=107 {
            let rows = vec![make_listing(
                &mut shaper,
                2,
                20,
                1,
                0.14,
                "Near Mint",
                true,
                false,
            )];
            let night = Night::new(day);
            engine.expansion(night, 1, rows);
            engine.finalize(night);
        }

        let rows = sold_rows(&engine, &shaper.strings, 104, 104);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].median_pkn, 20.0);
    }

    #[test]
    fn skips_unreferenced_raw_non_zero_listing() {
        assert_eq!(
            price_against_reference(false, true, false, 500.0, None, None, None, 104, &[], 1),
            SalePrice::Skipped
        );
        // Graded non-Zero without a Zero floor still passes through the outlier guard.
        assert_eq!(
            price_against_reference(false, true, true, 500.0, None, None, None, 104, &[], 1),
            SalePrice::Own(500.0)
        );
        // Non-Zero below Zero floor is raised to the Zero floor within normal spread.
        assert_eq!(
            price_against_reference(false, true, false, 8.0, Some(22.0), None, None, 104, &[], 1),
            SalePrice::Capped(22.0)
        );
        // Clean Zero sold out below a €10,000 placeholder remaining Zero ask keeps its own price.
        assert_eq!(
            price_against_reference(
                true,
                true,
                false,
                660.0,
                Some(2_000_328.0),
                None,
                None,
                104,
                &[],
                1,
            ),
            SalePrice::Own(660.0)
        );
        // Non-Zero sale is skipped rather than inflated up to a lone €1,000 placeholder Zero ask.
        assert_eq!(
            price_against_reference(
                false,
                true,
                false,
                38.0,
                Some(200_128.0),
                None,
                None,
                104,
                &[],
                1,
            ),
            SalePrice::Skipped
        );
    }

    #[test]
    fn quantity_decreased_survives_subsequent_nights_and_later_vanish() {
        let mut shaper = Shaper::new(0.005, HashMap::new());
        let mut engine = Engine::default();
        engine.pokemon = true;

        // Days 100..=103: warmup so listing 3 (qty 3) is >= MIN_AGE_DAYS old.
        for day in 100..=103 {
            let rows = vec![
                make_listing(&mut shaper, 2, 20, 1, 0.11, "NM", true, false),
                make_listing(&mut shaper, 3, 30, 3, 0.33, "Near Mint", true, false),
            ];
            let night = Night::new(day);
            engine.expansion(night, 1, rows);
            engine.finalize(night);
        }

        // Day 104: listing 3 drips 3 -> 2 (QuantityDecreased).
        // Day 105: listing 3 stays live at qty 2 (must NOT retract day 104).
        // Day 106: listing 3 drips 2 -> 1 (second QuantityDecreased; must NOT retract day 104).
        // Day 107: listing 3 sells its last copy 1 -> 0 (vanished InferredSale; must NOT be
        //          suppressed by earlier QuantityDecreased episodes on the same listing id).
        // Days 108..=109: listing 3 stays absent so day 107 confirms across 3 absences.
        for day in 104..=109 {
            let mut rows = vec![make_listing(&mut shaper, 2, 20, 1, 0.11, "NM", true, false)];
            match day {
                104 | 105 => {
                    rows.push(make_listing(
                        &mut shaper,
                        3,
                        30,
                        2,
                        0.33,
                        "Near Mint",
                        true,
                        false,
                    ));
                }
                106 => {
                    rows.push(make_listing(
                        &mut shaper,
                        3,
                        30,
                        1,
                        0.33,
                        "Near Mint",
                        true,
                        false,
                    ));
                }
                _ => {}
            }
            let night = Night::new(day);
            engine.expansion(night, 1, rows);
            engine.finalize(night);
        }

        let rows = sold_rows(&engine, &shaper.strings, 104, 109);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].key.day, 104);
        assert_eq!(rows[0].sold_qty, 1);
        assert_eq!(rows[0].median_pkn, 22.0);
        assert_eq!(rows[1].key.day, 106);
        assert_eq!(rows[1].sold_qty, 1);
        assert_eq!(rows[1].median_pkn, 22.0);
        assert_eq!(rows[2].key.day, 107);
        assert_eq!(rows[2].sold_qty, 1);
        assert_eq!(rows[2].median_pkn, 22.0);
    }

    #[test]
    fn inferred_sale_still_retracts_when_listing_returns() {
        let mut shaper = Shaper::new(0.005, HashMap::new());
        let mut engine = Engine::default();
        engine.pokemon = true;

        for day in 100..=103 {
            let rows = vec![
                make_listing(&mut shaper, 1, 10, 1, 0.11, "Near Mint", true, false),
                make_listing(&mut shaper, 2, 20, 1, 0.14, "Near Mint", true, false),
            ];
            let night = Night::new(day);
            engine.expansion(night, 1, rows);
            engine.finalize(night);
        }
        // Day 104: listing 1 disappears; Day 105: listing 1 returns -> must retract.
        for day in 104..=107 {
            let mut rows = vec![make_listing(
                &mut shaper,
                2,
                20,
                1,
                0.14,
                "Near Mint",
                true,
                false,
            )];
            if day >= 105 {
                rows.push(make_listing(
                    &mut shaper,
                    1,
                    10,
                    1,
                    0.11,
                    "Near Mint",
                    true,
                    false,
                ));
            }
            let night = Night::new(day);
            engine.expansion(night, 1, rows);
            engine.finalize(night);
        }

        let rows = sold_rows(&engine, &shaper.strings, 104, 107);
        assert!(rows.is_empty());
    }
}
