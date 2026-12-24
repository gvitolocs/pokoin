//! `job cardtrader-condition-audit --seller=<uid> [--apply] [--csv=<path>] [--own]
//!   [--location=<text>] [--pair=<ct>:<pokoin>] [--override-link] [--max=<n>] [--game=<slug>]`
//!
//! A Pokoin listing and the CardTrader product made from it must say the same
//! condition. A listing stored as Poor stood on CardTrader as Near Mint until
//! `push::pokemon_properties` mapped it, so a product made before that carries
//! a word Pokoin would never send, and nothing re-sends a condition unless the
//! seller saves the listing again (`listing_sync::push_saved_facets`). This job
//! is the manual pass over that invariant: one `/products/export` read says
//! what a product carries on CardTrader, and the listing side is the one
//! mapping the push uses — the job never carries a mapping of its own.
//!
//! A dry run unless `--apply`, and it writes nothing to the Pokoin database:
//! the listing already holds the right condition. Any connected seller is
//! audited: a link that keeps Pokoin off CardTrader (`writes: false`,
//! `writeRefusal`) runs to the end and is reported, and even `--apply` sends
//! nothing for it unless `--override-link` waives it on the seller's word. Only
//! a product Pokoin made (a `push` link row) is corrected, with the body a
//! condition fix needs and nothing more (`push::condition_body`
//! over `PUT /products/:id`: the condition property alone, `error_mode`
//! strict), so a language or a printing flag the seller set on CardTrader
//! survives it; an `import` or `match` product is the seller's own and is
//! reported only, unless `--own` says otherwise. Two words of one condition are
//! not a mismatch: they are counted `sameMeaning` and never written. A product a
//! live sibling is still selling is never refaceted (`siblings`), a listing is
//! asked of the database again directly before its write (`skipped.changed`),
//! one pass at a time holds the reconcile lock of the seller (`stoppedBy: busy`
//! otherwise), a write
//! is refused when the export had rows it could not read, and the pass is at
//! most 5 writes a second, stopping at the first 429 (a rerun continues); a 404
//! is `gone` and is never retried.
//!
//! Five options widen that pass: `--own` plans a mismatch on the seller's own
//! product as a repair too (a product with no link row is never one),
//! `--location=<text>` compares only the listings whose location starts with
//! that text, letter case aside, the rest counted `skipped.location`,
//! `--pair=<ct>:<pokoin>` repairs only the mismatches of that one pair and
//! leaves the others counted, and `--override-link` writes a one-way link with
//! `--apply`. `--max=<n>` is not off by default: it caps a write pass at 50, so
//! a run that types none of these options is not the run that predates them
//! whenever more than 50 corrections stand. Such a pass sends nothing at all and
//! stops at `stoppedBy: over_max`, and a dry run says `overMax: true` as well, so
//! the size of the job is seen before it is widened. A narrowing option left
//! blank (`--pair=`), missing its `=` (`--max 5`) or given twice stops the job
//! before anything is compared, because a filter nobody finished typing would
//! widen the pass it meant to narrow. A `--pair` that names no pair the summary
//! prints reports `pairNotFound` with the pairs that do exist, and `--apply`
//! stops at `stoppedBy: pair_not_found`; the two words of a pair are compared
//! exactly as they are printed, letter case included.
//!
//! Every game in the seller's box is compared, not Pokémon alone, because the
//! comparison is by meaning: a listing of another game is compared on its
//! stored condition, and `--game=<slug>` narrows the pass to one game. The word
//! sent for such a listing is the one the save path uses for it
//! (`push::condition_word` on the blueprint's `editable_properties`, read once
//! per game), so it is a word that blueprint allows. That word is then graded
//! against the stored condition, and one that means another grade - the push table
//! knows the short codes, not the long spellings - is `skipped.word_differs`, which
//! the write pass refuses for every game, Pokémon included. A game whose database is
//! not reachable, or a blueprint with no row, is `skipped.blueprint_unknown`; a
//! condition the blueprint allows no word for, or a blueprint that names no
//! condition at all, is `skipped.condition_unsupported` - the save path falls
//! back to its default word there, this pass writes nothing. All three are reported
//! with the word they would have sent and never written, and
//! `mismatchesByGame` and `comparedByGame` show what a pass covered.
use super::{clipped, text, Options};
use anyhow::{bail, Context, Result};
use pokoin_commerce::listing_sync::EditOutcome;
use pokoin_external::cardtrader::sync_core::{self, ProductsExport};
use pokoin_external::cardtrader::{integration, link, push};
use pokoin_external::price_check::condition_key;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

/// At most five CardTrader writes a second (`cardtrader-fee-once`).
const CT_MIN_INTERVAL: Duration = Duration::from_millis(200);

/// How long the reconcile lock of this seller is held without renewing it.
const LOCK_SECONDS: u64 = 900;

/// How many mismatches the summary shows.
const SAMPLE_LIMIT: usize = 20;

/// The link origin of a product Pokoin made: the only one Pokoin corrects.
const ORIGIN_PUSH: &str = "push";

/// Reported for a mismatched product with no link row: nothing says who made it.
const ORIGIN_NONE: &str = "none";

/// The link origins of the seller's own products: the two `--own` may repair.
const OWN_ORIGINS: &[&str] = &["import", "match"];

/// How many repairs `--apply` may send unless `--max=<n>` says otherwise.
const DEFAULT_MAX: usize = 50;

/// The one game whose condition word needs no blueprint: the mapping the push
/// of a Pokémon listing carries is enough (`push::condition_word`).
const GAME_POKEMON: &str = "pokemon";

/// The blueprint `editable_properties` a pass read, by `(game, blueprint id)`: what
/// another game's condition word is mapped through, and what it lacks if not here.
type Blueprints = HashMap<(String, i64), Vec<Value>>;

/// The seller's live listings that stand on a CardTrader product.
/// `has_active_sibling` is the save's sibling rule (`SIBLINGS_SQL`): another
/// live listing sells the same product.
const LISTINGS_SQL: &str = r#"
  select listing.id::text as id, listing.card_id, listing.card_name, listing.set_name,
         listing.collector_number, listing.condition, listing.language,
         listing.source_listing_id, listing.location,
         coalesce(nullif(listing.marketplace_game, ''), 'pokemon') as game,
         listing.graded, listing.signed, listing.altered, listing.reverse,
         listing.first_edition, listing.foil_state,
         exists (select 1 from public.marketplace_user_listings as sib
                 where sib.seller_uid = listing.seller_uid
                   and sib.source_listing_id = listing.source_listing_id
                   and sib.id <> listing.id and sib.status = 'active') as has_active_sibling
  from public.marketplace_user_listings as listing
  where listing.seller_uid = $1
    and listing.status = 'active'
    and listing.quantity_available > 0
    and listing.source_listing_id ~ '^ct:[0-9]+$'
  order by listing.card_name, listing.id
"#;

/// One link origin per product of one seller (`push`, `import`, `match`).
const LINK_ORIGINS_SQL: &str =
    "select ct_product_id as product_id, origin from public.marketplace_cardtrader_product_links where seller_uid = $1";

/// Is this listing still the only live one on its product? Asked directly before
/// a write: the plan it comes from was read minutes earlier.
const ALONE_SQL: &str = r#"
  select listing.status = 'active' and listing.quantity_available > 0
           and not exists (select 1 from public.marketplace_user_listings as sib
                           where sib.seller_uid = listing.seller_uid
                             and sib.source_listing_id = listing.source_listing_id
                             and sib.id <> listing.id and sib.status = 'active') as alone
  from public.marketplace_user_listings as listing
  where listing.id = $1::uuid and listing.seller_uid = $2
"#;

/// What the operator's options allow this pass to compare and to correct. Only
/// `--max` is on without being typed, at 50, so a run that types none of them is
/// not the run that predates them once more than 50 corrections stand.
#[derive(Debug)]
pub struct Opts {
    /// `--own`: an `import` or `match` product is repaired too.
    pub own: bool,
    /// `--location=<text>`: only a listing whose location starts with this text.
    pub location: Option<String>,
    /// `--game=<slug>`: only listings of this game are compared.
    pub game: Option<String>,
    /// `--pair=<CardTrader word>:<Pokoin word>`: only this pair is repaired.
    pub pair: Option<(String, String)>,
    /// `--override-link`: with `--apply`, a one-way link is written all the same.
    pub override_link: bool,
    /// `--max=<n>`: the most repairs one `--apply` may send.
    pub max: usize,
}

/// The options that narrow a pass, each naming a value. Absent, they widen
/// nothing; blank, `=`-less or repeated, they are a filter nobody finished
/// typing, and this job stops on one rather than running wide.
const NARROWING: [&str; 4] = ["--location", "--pair", "--max", "--game"];

/// Check the narrowing options as they arrived, before anything is compared:
/// `super::Options` keeps a first value and drops an empty one, so only the raw
/// arguments can tell an absent option from one typed at the job without a value.
fn narrowing_typed(given: &[String]) -> Result<()> {
    for name in NARROWING {
        let equal = format!("{name}=");
        let mut times = 0usize;
        for arg in given {
            if arg == name {
                bail!("{name} needs its value in the same argument: {name}=<text>");
            }
            let Some(value) = arg.strip_prefix(equal.as_str()) else {
                continue;
            };
            times += 1;
            if value.trim().is_empty() {
                bail!("{arg} narrows nothing: pass {name}=<text> or leave it out");
            }
        }
        if times > 1 {
            bail!("{name} was given {times} times: one value per pass, the first is the one kept");
        }
    }
    Ok(())
}

/// Every option off, and the ceiling at its default of 50: what a run that
/// types none of them is.
impl Default for Opts {
    fn default() -> Self {
        Self {
            own: false,
            location: None,
            game: None,
            pair: None,
            override_link: false,
            max: DEFAULT_MAX,
        }
    }
}

impl Opts {
    /// The job's own options out of the parsed arguments. A narrowing option that
    /// is blank, `=`-less or repeated, a `--pair` without two words, or a `--max`
    /// that is not a count, is an error rather than a wider pass.
    fn parse(options: &Options) -> Result<Self> {
        narrowing_typed(&options.given)?;
        let location = options
            .location
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        let game = options
            .game
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string);
        let pair = match options.pair.as_deref() {
            Some(raw) => {
                let (ct, pokoin) = raw.split_once(':').with_context(|| {
                    format!("--pair=<CardTrader word>:<Pokoin word> is the form; got: {raw}")
                })?;
                let (ct, pokoin) = (ct.trim(), pokoin.trim());
                if ct.is_empty() || pokoin.is_empty() {
                    bail!("--pair needs both words around the ':', none of them empty; got: {raw}");
                }
                Some((ct.to_string(), pokoin.to_string()))
            }
            None => None,
        };
        let max = match options.max.as_deref() {
            Some(raw) => raw
                .trim()
                .parse::<usize>()
                .with_context(|| format!("--max={raw} is not a count"))?,
            None => DEFAULT_MAX,
        };
        Ok(Self {
            own: options.own,
            location,
            game,
            pair,
            override_link: options.override_link,
            max,
        })
    }

    /// Is this listing in the place `--location` names? A prefix matches, letter
    /// case does not, and without the option every listing is compared.
    fn keeps_location(&self, location: &str) -> bool {
        match &self.location {
            None => true,
            Some(wanted) => location.to_lowercase().starts_with(&wanted.to_lowercase()),
        }
    }

    /// Is this listing of the game `--game` names, as `push::listing_game` names
    /// it? Without the option every game the seller lists is compared.
    fn keeps_game(&self, game: &str) -> bool {
        match &self.game {
            None => true,
            Some(wanted) => wanted == game,
        }
    }

    /// Is this mismatch the pair `--pair` names, as the summary prints the two
    /// words? Without the option every pair is one.
    fn keeps_pair(&self, entry: &Mismatch) -> bool {
        match &self.pair {
            None => true,
            Some((ct, pokoin)) => *ct == entry.ct_condition && *pokoin == entry.pokoin_condition,
        }
    }

    /// Does `--pair` name one of the pairs this pass prints? The two words are
    /// compared exactly as printed, so another letter case is not the same pair.
    fn names_a_pair(&self, pairs: &[String]) -> bool {
        match &self.pair {
            None => true,
            Some((ct, pokoin)) => {
                let wanted = format!("{ct} -> {pokoin}");
                pairs.contains(&wanted)
            }
        }
    }
}

/// What a mismatch does with `--apply`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Its condition is sent: Pokoin made the product, or `--own` took the
    /// seller's word for their own.
    Repair,
    /// The seller's own product (`import`, `match`, no link row) `--own` did not
    /// name: reported only.
    OwnProduct,
    /// Another live listing sells the same product: never refaceted for one.
    Siblings,
}

/// What a mismatched product does with `--apply`: Pokoin's own `push` product
/// always, the seller's own only under `--own`, a sibling's product never.
fn action_for(origin: &str, sibling: bool, own: bool) -> Action {
    let pokoin_made = origin == ORIGIN_PUSH;
    let seller_made = OWN_ORIGINS.iter().any(|known| known == &origin);
    if sibling {
        Action::Siblings
    } else if pokoin_made || (own && seller_made) {
        Action::Repair
    } else {
        Action::OwnProduct
    }
}

/// Is a write pass over its ceiling? Then nothing at all is sent: the summary
/// already names how many it held back, so the operator widens `--max` on purpose.
pub fn over_max(chosen: usize, max: usize) -> bool {
    chosen > max
}

/// One listing whose product says another condition on CardTrader.
#[derive(Debug, Clone)]
pub struct Mismatch {
    pub listing_id: String,
    pub product_id: String,
    /// This listing's game, as `push::listing_game` names it.
    pub game: String,
    /// The blueprint this listing's card id names, when it names one.
    pub blueprint: Option<i64>,
    pub card_name: String,
    pub set_name: String,
    pub collector_number: String,
    pub language: String,
    /// The condition word Pokoin would send this listing: the one its game's
    /// mapping gives ([`set_words`] adds a blueprint's word for another game).
    pub pokoin_condition: String,
    /// The condition the product carries on CardTrader.
    pub ct_condition: String,
    pub origin: String,
    pub action: Action,
    /// `Some(reason)`: there is no word to send, so this mismatch is reported and
    /// never written (`blueprint_unknown`, `condition_unsupported`).
    pub skip: Option<&'static str>,
}

/// What one seller's listings and its export compare to.
#[derive(Debug, Default)]
pub struct Plan {
    /// Export rows the read could not parse: such an export compares nothing.
    pub unreadable_rows: usize,
    pub compared: usize,
    /// Part of `compared`, counted per game: which games a pass covered.
    pub compared_by_game: BTreeMap<String, usize>,
    pub same: usize,
    /// Part of `same`: one condition, another spelling of it. Never written.
    pub same_meaning: usize,
    pub not_in_export: usize,
    pub mismatches: Vec<Mismatch>,
    /// Listings this pass left out, by reason.
    pub skipped: Vec<&'static str>,
}

/// What the seller's CardTrader link allows. An audit runs for any connected
/// seller, so a link that only forbids writing reports instead of stopping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writes {
    /// No reason: `--apply` may send a correction.
    Send,
    /// A link Pokoin never writes through: report, and `--apply` sends nothing
    /// unless `--override-link` waives it.
    Report(&'static str),
    /// No CardTrader to read: the job stops before the export.
    Stop(&'static str),
}

/// The reasons that leave nothing to compare: the export read itself needs
/// CardTrader to be there.
const STOP_REASONS: &[&str] = &["not_connected", "one_day_ready"];

/// What [`link::edit_skip_reason`] means for this job.
pub fn writes_allowed(reason: Option<&'static str>) -> Writes {
    match reason {
        None => Writes::Send,
        Some(reason) if STOP_REASONS.contains(&reason) => Writes::Stop(reason),
        Some(reason) => Writes::Report(reason),
    }
}

impl Writes {
    /// Why `--apply` must count a repair as skipped instead of sending it;
    /// `None` sends it, and a dry run never asks. `--override-link` waives a
    /// one-way link; a seller who cannot be read is waived by nothing.
    pub fn refusal(self, apply: bool, override_link: bool) -> Option<&'static str> {
        match self {
            Writes::Report(reason) if apply && !override_link => Some(reason),
            Writes::Stop(reason) => Some(reason),
            _ => None,
        }
    }
}

/// The pairs a plan prints, as `mismatchesByPair` spells them: what a `--pair` is
/// typed against, and what `pairNotFound` reports when it names none of them.
pub fn printed_pairs(plan: &Plan) -> Vec<String> {
    let mut pairs: Vec<String> = plan
        .mismatches
        .iter()
        .map(|entry| format!("{} -> {}", entry.ct_condition, entry.pokoin_condition))
        .collect();
    pairs.sort();
    pairs.dedup();
    pairs
}

/// Why a pass sends nothing before it reads a product or takes a lock. A dry run
/// reports the ceiling and the pair the same way, so what it previews is the pass
/// `--apply` runs.
#[derive(Debug, PartialEq, Eq)]
pub enum Held {
    /// Nothing holds it: the chosen corrections are sent.
    Send,
    /// The link's own reason: `--override-link` waived nothing, or there is no
    /// CardTrader to write through at all.
    Link(&'static str),
    /// More repairs than `--max` allows, so none of them is sent.
    OverMax,
    /// None of these pairs is the one `--pair` named; the summary names the pairs
    /// that are (`pairNotFound`).
    PairNotFound,
}

/// The gate a write pass runs under, in the order it is asked: the link, then the
/// ceiling, then the pair.
pub fn holding(writes: Writes, chosen: usize, opts: &Opts, pairs: &[String]) -> Held {
    match writes.refusal(true, opts.override_link) {
        Some(reason) => Held::Link(reason),
        None if over_max(chosen, opts.max) => Held::OverMax,
        None if !opts.names_a_pair(pairs) => Held::PairNotFound,
        None => Held::Send,
    }
}

impl Held {
    /// What `stoppedBy` says for a pass that sends nothing; `None` sends.
    pub fn stopped_by(&self) -> Option<&'static str> {
        match self {
            Held::Send => None,
            Held::Link(reason) => Some(*reason),
            Held::OverMax => Some("over_max"),
            Held::PairNotFound => Some("pair_not_found"),
        }
    }
}

/// The grade a word means: the push's spelling map, then CardTrader's word
/// table, so 'Mint' and 'Near Mint' (or 'Damaged' and 'Poor') are one condition.
fn condition_code(word: &str) -> &'static str {
    sync_core::ct_condition_to_pokoin(&condition_key(word))
}

/// Compare each listing's product condition on CardTrader with the condition Pokoin
/// would send it, of every game: a Pokémon listing's side is the word its push sends,
/// another game's its stored condition. `--game` and `--location` pick which listings
/// are compared, `--own` what a mismatch is planned as, [`set_words`] the word sent.
pub fn plan_entries(
    rows: &[Value],
    export: &ProductsExport,
    origins: &HashMap<String, String>,
    opts: &Opts,
) -> Plan {
    let mut plan = Plan {
        unreadable_rows: export.unparsed_rows,
        ..Plan::default()
    };
    if plan.unreadable_rows > 0 {
        return plan;
    }
    let carried: HashMap<String, String> = export
        .products
        .iter()
        .map(|product| (product.id.clone(), product.ct_condition.clone()))
        .collect();
    let mut once = HashSet::new();
    for row in rows {
        let game = push::listing_game(row);
        if !opts.keeps_game(&game) {
            plan.skipped.push("game");
            continue;
        }
        if !opts.keeps_location(&text(row.get("location"))) {
            plan.skipped.push("location");
            continue;
        }
        let product = sync_core::parse_ct_product_id(&text(row.get("source_listing_id")));
        if product.is_empty() {
            continue;
        }
        if !once.insert(product.clone()) {
            plan.skipped.push("same_product");
            continue;
        }
        let Some(ct_condition) = carried.get(&product) else {
            plan.not_in_export += 1;
            continue;
        };
        if ct_condition.is_empty() {
            plan.skipped.push("no_condition");
            continue;
        }
        // The compared side and the printed word: Pokémon's is the one the push sends,
        // another game's its stored condition, until [`set_words`] knows better.
        let (side, pokoin_condition) = if game == GAME_POKEMON {
            let word = push::condition_word(row, None).unwrap_or_default();
            (word.clone(), word)
        } else {
            let stored = text(row.get("condition"));
            let canonical =
                push::ct_condition(&stored, &[]).unwrap_or_else(|| "Near Mint".to_string());
            (stored, canonical)
        };
        plan.compared += 1;
        *plan.compared_by_game.entry(game.clone()).or_default() += 1;
        // Meanings are compared, not spellings: an equal code is `same`, and one
        // whose words differ only in spelling is `sameMeaning` as well.
        if condition_code(&side) == condition_code(ct_condition) {
            plan.same += 1;
            if side != *ct_condition {
                plan.same_meaning += 1;
            }
            continue;
        }
        let origin = origins
            .get(&product)
            .cloned()
            .unwrap_or_else(|| ORIGIN_NONE.to_string());
        let sibling = row
            .get("has_active_sibling")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let action = action_for(&origin, sibling, opts.own);
        plan.mismatches.push(Mismatch {
            action,
            listing_id: text(row.get("id")),
            product_id: product,
            game,
            blueprint: push::blueprint(&text(row.get("card_id"))),
            skip: None,
            card_name: text(row.get("card_name")),
            set_name: text(row.get("set_name")),
            collector_number: text(row.get("collector_number")),
            language: text(row.get("language")),
            pokoin_condition,
            ct_condition: ct_condition.clone(),
            origin,
        });
    }
    plan
}

/// The blueprints whose `editable_properties` a pass needs in order to know the
/// word it would send: the repairable mismatches of another game, by game.
pub fn needing_words(plan: &Plan) -> BTreeMap<String, Vec<i64>> {
    let mut needed: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for entry in &plan.mismatches {
        if entry.action != Action::Repair || entry.skip.is_some() || entry.game == GAME_POKEMON {
            continue;
        }
        if let Some(blueprint) = entry.blueprint {
            let ids = needed.entry(entry.game.clone()).or_default();
            if !ids.contains(&blueprint) {
                ids.push(blueprint);
            }
        }
    }
    needed
}

/// Does this blueprint name a condition among its editable properties? The save path
/// falls back to its default word when it does not, and sends that word.
fn names_condition(editable: &[Value]) -> bool {
    editable
        .iter()
        .any(|property| property["name"].as_str() == Some("condition"))
}

/// What a mismatch's condition is mapped through.
enum Words<'a> {
    /// These blueprint properties, the ones the save path maps the same condition
    /// through; `None` is a Pokémon listing, whose word the push mapping gives alone.
    Through(Option<&'a [Value]>),
    /// No word to send: `blueprint_unknown` when no properties were read for it,
    /// `condition_unsupported` when the blueprint names no condition to choose from.
    Skip(&'static str),
}

/// The properties of this listing's blueprint, or why this pass writes nothing for it:
/// a blueprint of another game that was not read, or one read without a condition - the
/// save path keeps its default word there, and a report is not a write.
fn words_of<'a>(row: &Value, read: &'a Blueprints) -> Words<'a> {
    let game = push::listing_game(row);
    if game == GAME_POKEMON {
        return Words::Through(None);
    }
    let id = push::blueprint(&text(row.get("card_id")));
    let found = id.and_then(|id| read.get(&(game.clone(), id)));
    match found.map(Vec::as_slice) {
        None => Words::Skip("blueprint_unknown"),
        Some(editable) if names_condition(editable) => Words::Through(Some(editable)),
        Some(_) => Words::Skip("condition_unsupported"),
    }
}

/// Why a mismatch cannot be sent, from the error [`push::condition_word`]
/// refused with: a condition its blueprint allows no word for, or no blueprint.
fn skip_for(error: &pokoin_external::ApiError) -> &'static str {
    match error.code.as_deref() {
        Some("cardtrader_facet_unsupported") => "condition_unsupported",
        _ => "blueprint_unknown",
    }
}

/// Does the word this mismatch would send still mean the condition the listing is
/// stored as? A blueprint that offers a word of another grade is not a correction.
fn word_means_the_row(word: &str, row: &Value) -> bool {
    condition_code(word) == condition_code(&text(row.get("condition")))
}

/// Give every repairable mismatch of another game the word its blueprint sends, and
/// mark the ones that have no word, or only one of another grade, as unwritable.
pub fn set_words(plan: &mut Plan, rows: &HashMap<String, &Value>, read: &Blueprints) {
    let mut reasons: Vec<&'static str> = Vec::new();
    for entry in &mut plan.mismatches {
        if entry.action != Action::Repair || entry.skip.is_some() || entry.game == GAME_POKEMON {
            continue;
        }
        let Some(row) = rows.get(&entry.listing_id).copied() else {
            entry.skip = Some("blueprint_unknown");
            reasons.push("blueprint_unknown");
            continue;
        };
        let reason = match words_of(row, read) {
            Words::Through(editable) => match push::condition_word(row, editable) {
                Ok(word) if word_means_the_row(&word, row) => {
                    entry.pokoin_condition = word;
                    continue;
                }
                Ok(_) => "word_differs",
                Err(error) => skip_for(&error),
            },
            Words::Skip(reason) => reason,
        };
        entry.skip = Some(reason);
        reasons.push(reason);
    }
    plan.skipped.extend(reasons);
}

/// Which mismatches a pass chooses: those planned as a repair and given a word,
/// and under `--pair` only the named one. `send` is the write gate, which [`holding`]
/// gives a pass: a held one chooses nothing, and a dry run counts this same list.
pub fn repairs<'a>(plan: &'a Plan, opts: &Opts, send: bool) -> Vec<&'a Mismatch> {
    if !send {
        return Vec::new();
    }
    plan.mismatches
        .iter()
        .filter(|entry| {
            entry.action == Action::Repair && entry.skip.is_none() && opts.keeps_pair(entry)
        })
        .collect()
}

fn bump(summary: &mut Value, key: &str) {
    summary[key] = json!(summary[key].as_i64().unwrap_or(0) + 1);
}

/// Count `n` inside a summary map (`mismatchesByOrigin`, `skipped`).
fn add_in(summary: &mut Value, map: &str, key: &str, n: i64) {
    let entry = &mut summary[map][key];
    *entry = json!(entry.as_i64().unwrap_or(0) + n);
}

fn bump_in(summary: &mut Value, map: &str, key: &str) {
    add_in(summary, map, key, 1);
}

fn push_error(summary: &mut Value, entry: &Mismatch, reason: &str) {
    if let Some(errors) = summary["errors"].as_array_mut() {
        if errors.len() < SAMPLE_LIMIT {
            errors.push(json!({"listingId": entry.listing_id, "productId": entry.product_id, "reason": clipped(reason, 500)}));
        }
    }
}

fn csv_cell(value: &str) -> String {
    if value.contains([',', '"', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// The link origins of one seller's products, by CardTrader product id.
async fn link_origins(
    state: &pokoin_external::DomainState,
    seller: &str,
) -> Result<HashMap<String, String>> {
    let rows = state
        .db
        .query("pokemon", LINK_ORIGINS_SQL, &[json!(seller)])
        .await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let product = text(row.get("product_id"));
            (!product.is_empty()).then(|| (product, text(row.get("origin"))))
        })
        .collect())
}

/// The blueprint `editable_properties` of the games a pass needs, one query per game
/// against that game's own database; a game it cannot reach is left unread.
async fn read_blueprints(
    state: &pokoin_external::DomainState,
    needed: &BTreeMap<String, Vec<i64>>,
) -> Blueprints {
    let mut read = Blueprints::default();
    for (game, ids) in needed {
        let Some(sql) = link::blueprint_properties_sql(game) else {
            continue;
        };
        match state.db.query(game, &sql, &[json!(ids)]).await {
            Ok(found) => {
                for row in found {
                    let properties = row.get("editable_properties").and_then(Value::as_array);
                    let id = text(row.get("id")).parse::<i64>().ok();
                    if let (Some(id), Some(properties)) = (id, properties) {
                        read.insert((game.clone(), id), properties.to_vec());
                    }
                }
            }
            Err(error) => {
                tracing::warn!(game = %game, error = %error.message, "no blueprint properties");
                continue;
            }
        }
    }
    read
}

/// The lock the CardTrader reconcile takes around a seller's product writes: one
/// writer of those products at a time.
struct Lock {
    redis: redis::aio::ConnectionManager,
    key: String,
    owner: String,
}

impl Lock {
    /// `Ok(None)`: another pass holds it, so this one writes nothing.
    async fn acquire(seller: &str) -> Result<Option<Self>> {
        let mut redis = super::redis_connection()
            .await
            .context("the reconcile lock needs Valkey/Redis")?;
        let key = pokoin_external::redis::lock_key("ct-reconcile", seller);
        // A pid is what two hosts can share, so this owner is 16 random bytes, as the
        // reconcile's is: only a pass that set the key may release it.
        let random = pokoin_external::scan_connect::random_secret(16);
        let owner = format!("condition-audit-{random}");
        let set: Option<String> = redis::cmd("SET")
            .arg(&key)
            .arg(&owner)
            .arg("NX")
            .arg("EX")
            .arg(LOCK_SECONDS)
            .query_async(&mut redis)
            .await?;
        Ok(set.map(|_| Self { redis, key, owner }))
    }

    async fn renew(&mut self) -> Result<()> {
        let script = redis::Script::new(
            r#"if redis.call("get", KEYS[1]) == ARGV[1] then return redis.call("expire", KEYS[1], ARGV[2]) else return 0 end"#,
        );
        let kept: i64 = script
            .key(&self.key)
            .arg(&self.owner)
            .arg(LOCK_SECONDS)
            .invoke_async(&mut self.redis)
            .await?;
        if kept != 1 {
            bail!("lost the reconcile lock; stopping");
        }
        Ok(())
    }

    async fn release(mut self) {
        let script = redis::Script::new(
            r#"if redis.call("get", KEYS[1]) == ARGV[1] then return redis.call("del", KEYS[1]) else return 0 end"#,
        );
        let _: Result<i64, _> = script
            .key(&self.key)
            .arg(&self.owner)
            .invoke_async(&mut self.redis)
            .await;
    }
}

/// Send each correction, at most 5 a second, and stop at the first 429. Every
/// write is asked of the database again first, and renews the lock it runs under.
#[allow(clippy::too_many_arguments)] // one argument per input the write pass reads
async fn send_repairs(
    state: &pokoin_external::DomainState,
    seller: &str,
    token: &str,
    sending: &[&Mismatch],
    rows: &HashMap<String, &Value>,
    blueprints: &Blueprints,
    summary: &mut Value,
    lock: &mut Lock,
) -> Result<()> {
    for entry in sending {
        lock.renew().await?;
        let Some(row) = rows.get(&entry.listing_id).copied() else {
            continue;
        };
        let alone = state
            .db
            .query(
                "pokemon",
                ALONE_SQL,
                &[json!(entry.listing_id), json!(seller)],
            )
            .await?;
        if !alone
            .first()
            .and_then(|live| live["alone"].as_bool())
            .unwrap_or(false)
        {
            bump_in(summary, "skipped", "changed");
            continue;
        }
        let started = Instant::now();
        // The condition of this listing and nothing else: the seller's language
        // and printing flags on CardTrader are not this job's to name. A blueprint
        // that was not read, or names no condition, sends no word and no write.
        let editable = match words_of(row, blueprints) {
            Words::Through(editable) => editable,
            Words::Skip(reason) => {
                bump_in(summary, "skipped", reason);
                continue;
            }
        };
        // One rule for every game, Pokémon included: a word that no longer means the
        // condition this listing is stored as is not a correction to send.
        if !word_means_the_row(&entry.pokoin_condition, row) {
            bump_in(summary, "skipped", "word_differs");
            continue;
        }
        let body = match push::condition_body(row, editable) {
            Ok(body) => body,
            Err(error) => {
                bump_in(summary, "skipped", skip_for(&error));
                continue;
            }
        };
        let outcome = EditOutcome::of(
            state
                .cardtrader
                .update_product(token, &entry.product_id, body)
                .await,
        );
        match outcome {
            EditOutcome::Applied => bump(summary, "repaired"),
            EditOutcome::Gone => bump(summary, "gone"),
            EditOutcome::Refused(error) if error.code.as_deref() == Some("cardtrader_http_429") => {
                summary["stoppedBy"] = json!("rate_limited");
                break;
            }
            EditOutcome::Refused(error) => {
                bump(summary, "failed");
                push_error(summary, entry, &error.message);
            }
            EditOutcome::InDoubt(error) => {
                bump(summary, "inDoubt");
                push_error(summary, entry, &error.message);
            }
        }
        let spent = started.elapsed();
        if spent < CT_MIN_INTERVAL {
            tokio::time::sleep(CT_MIN_INTERVAL - spent).await;
        }
    }
    Ok(())
}

pub(super) async fn run(options: &Options) -> Result<()> {
    let opts = Opts::parse(options)?;
    let seller = options
        .seller
        .clone()
        .context("--seller=<uid> is required")?;
    let state = pokoin_external::DomainState::from_env(2).await?;
    let doc = integration::read_integration_doc(state.firestore.as_ref(), &seller).await?;
    // An audit runs for any connected seller: only a CardTrader that is not
    // there to read stops it, a link Pokoin never writes through is reported.
    let writes = writes_allowed(link::edit_skip_reason(&doc));
    match writes {
        Writes::Send | Writes::Report(_) => {}
        Writes::Stop("one_day_ready") => {
            bail!("1-Day Ready accounts are stocked by CardTrader; nothing to do.")
        }
        Writes::Stop(reason) => {
            bail!("Pokoin cannot read this seller's CardTrader ({reason}); nothing to do.")
        }
    }
    let token = integration::token_from_doc(&doc)?;
    let export = state.cardtrader.fetch_products_export(&token).await?;
    let origins = link_origins(&state, &seller).await?;
    let rows = state
        .db
        .query("pokemon", LISTINGS_SQL, &[json!(seller)])
        .await?;
    let mut plan = plan_entries(&rows, &export, &origins, &opts);
    if plan.unreadable_rows > 0 {
        bail!(
            "the CardTrader export had {} rows it could not read; nothing compared or written",
            plan.unreadable_rows
        );
    }

    // The word a blueprint sends for a mismatch of another game, read once per
    // game: what a dry run prints is what the write pass sends.
    let rows_by_id: HashMap<String, &Value> =
        rows.iter().map(|row| (text(row.get("id")), row)).collect();
    let needed = needing_words(&plan);
    let blueprints = if needed.is_empty() {
        Blueprints::default()
    } else {
        read_blueprints(&state, &needed).await
    };
    set_words(&mut plan, &rows_by_id, &blueprints);

    // The entries these options choose, taken once: the dry-run count below and
    // the write pass are the same list, less what holds the pass back.
    let chosen = repairs(&plan, &opts, true);
    let pairs = printed_pairs(&plan);
    let held = holding(writes, chosen.len(), &opts, &pairs);
    let mut summary = json!({
        "seller": seller, "apply": options.apply, "linked": rows.len(),
        "writes": matches!(writes, Writes::Send),
        "exported": export.products.len(), "notInExport": plan.not_in_export,
        "compared": plan.compared, "same": plan.same, "sameMeaning": plan.same_meaning,
        "comparedByGame": {}, "mismatches": plan.mismatches.len(),
        "mismatchesByOrigin": {}, "mismatchesByPair": {}, "mismatchesByGame": {},
        "wouldRepair": chosen.len(), "ownProduct": 0, "siblings": 0,
        "max": opts.max, "overMax": over_max(chosen.len(), opts.max),
        "repaired": 0, "gone": 0, "inDoubt": 0, "failed": 0,
        "skipped": {}, "stoppedBy": "done", "errors": [], "sample": [],
    });
    if let Some(location) = &opts.location {
        summary["location"] = json!(location);
    }
    if let Some(game) = &opts.game {
        summary["game"] = json!(game);
    }
    for (game, count) in &plan.compared_by_game {
        add_in(&mut summary, "comparedByGame", game, *count as i64);
    }
    if let Some((ct, pokoin)) = &opts.pair {
        summary["pair"] = json!(format!("{ct} -> {pokoin}"));
        // A pair no mismatch prints is a filter that was read wrong, not a pass that
        // found nothing: the pairs that do exist are the spelling to choose from.
        if !opts.names_a_pair(&pairs) {
            summary["pairNotFound"] = json!({
                "wanted": format!("{ct} -> {pokoin}"), "existing": pairs,
            });
        }
    }
    if let Writes::Report(reason) = writes {
        summary["writeRefusal"] = json!(reason);
        if opts.override_link {
            summary["linkOverride"] = json!(true);
        }
    }
    for reason in &plan.skipped {
        bump_in(&mut summary, "skipped", reason);
    }
    for entry in &plan.mismatches {
        bump_in(&mut summary, "mismatchesByOrigin", &entry.origin);
        bump_in(&mut summary, "mismatchesByGame", &entry.game);
        bump_in(
            &mut summary,
            "mismatchesByPair",
            &format!("{} -> {}", entry.ct_condition, entry.pokoin_condition),
        );
        match entry.action {
            Action::OwnProduct => bump(&mut summary, "ownProduct"),
            Action::Siblings => bump(&mut summary, "siblings"),
            // `wouldRepair` above counted the chosen ones; a mismatch that
            // `--pair` leaves out is still reported in these maps.
            Action::Repair => {}
        }
    }
    summary["sample"] = json!(plan
        .mismatches
        .iter()
        .take(SAMPLE_LIMIT)
        .map(|e| json!({
            "cardName": e.card_name, "set": e.set_name, "number": e.collector_number,
            "language": e.language, "pokoinCondition": e.pokoin_condition,
            "ctCondition": e.ct_condition, "origin": e.origin, "productId": e.product_id,
        }))
        .collect::<Vec<_>>());

    if let Some(path) = &options.csv {
        let mut out = String::from(
            "card_name,set_name,collector_number,language,pokoin_condition,ct_condition,origin,product_id\n",
        );
        for entry in &plan.mismatches {
            out.push_str(
                &[
                    csv_cell(&entry.card_name),
                    csv_cell(&entry.set_name),
                    csv_cell(&entry.collector_number),
                    csv_cell(&entry.language),
                    csv_cell(&entry.pokoin_condition),
                    csv_cell(&entry.ct_condition),
                    csv_cell(&entry.origin),
                    csv_cell(&entry.product_id),
                ]
                .join(","),
            );
            out.push('\n');
        }
        std::fs::write(path, out).with_context(|| format!("writing {path}"))?;
        summary["csv"] = json!(path);
    }

    if options.apply {
        // A pass the link, the ceiling or a mistyped `--pair` holds back sends nothing
        // at all: no lock, no write. A refused link counts its entries under its reason.
        if let Some(reason) = held.stopped_by() {
            if matches!(held, Held::Link(_)) {
                add_in(&mut summary, "skipped", reason, chosen.len() as i64);
            }
            summary["stoppedBy"] = json!(reason);
        } else if !chosen.is_empty() {
            // One writer at a time of this seller's CardTrader products: the
            // lock is the reconcile's, and a pass that cannot take it is busy.
            match Lock::acquire(&seller).await? {
                None => summary["stoppedBy"] = json!("busy"),
                Some(mut lock) => {
                    let pass = send_repairs(
                        &state,
                        &seller,
                        &token,
                        &chosen,
                        &rows_by_id,
                        &blueprints,
                        &mut summary,
                        &mut lock,
                    )
                    .await;
                    lock.release().await;
                    if let Err(error) = pass {
                        summary["stoppedBy"] = json!("error");
                        summary["error"] = json!(clipped(&error.to_string(), 300));
                        println!("cardtrader condition audit {summary}");
                        return Err(error);
                    }
                }
            }
        }
    }
    println!("cardtrader condition audit {summary}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        holding, needing_words, over_max, plan_entries, printed_pairs, repairs, set_words, text,
        word_means_the_row, words_of, writes_allowed, Action, Blueprints, Held, Options, Opts,
        ProductsExport, Words, Writes, DEFAULT_MAX,
    };
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::slice::from_ref;

    const PRODUCT: &str = "900001";
    const FIRST_ID: &str = "11111111-1111-1111-1111-111111111111";
    /// Where `listing` stands, so `--location` has something to compare.
    const HERE: &str = "Rack A 3";

    fn listing(condition: &str) -> Value {
        listing_at(condition, HERE)
    }

    /// A listing of product 900001 stored as `condition` at `location`.
    fn listing_at(condition: &str, location: &str) -> Value {
        json!({
            "id": FIRST_ID,
            "card_name": "Pikachu", "set_name": "Base Set", "collector_number": "58/102",
            "condition": condition, "language": "EN", "source_listing_id": "ct:900001",
            "location": location,
            "quantity_available": 1, "game": "pokemon", "graded": false, "signed": false,
            "altered": false, "reverse": false, "first_edition": false,
            "foil_state": "standard", "has_active_sibling": false,
        })
    }

    /// One export row: product `900000 + slot` carrying `condition`.
    fn export_row(slot: usize, condition: &str) -> Value {
        json!({
            "id": 900000 + slot as i64, "blueprint_id": 110481, "game_id": 5, "quantity": 1,
            "name_en": "Pikachu", "price_cents": 250,
            "properties": { "condition": condition, "pokemon_language": "en" },
        })
    }

    /// An export of one product carrying `condition` on CardTrader.
    fn export(condition: &str) -> ProductsExport {
        ProductsExport::from_rows(&[export_row(1, condition)])
    }

    /// `n` listings of the products 900001..900000+n, each stored as `MP`.
    fn listings(n: usize) -> Vec<Value> {
        (1..=n)
            .map(|slot| {
                let mut row = listing("MP");
                row["id"] = json!(format!("{slot:08}-0000-0000-0000-000000000000"));
                row["source_listing_id"] = json!(format!("ct:{}", 900000 + slot));
                row
            })
            .collect()
    }

    /// An export of one product per word, 900001 onwards, plus the link origin
    /// every one of those products carries.
    fn carrying(words: &[&str], origin: &str) -> (ProductsExport, HashMap<String, String>) {
        let rows: Vec<Value> = words
            .iter()
            .enumerate()
            .map(|(slot, word)| export_row(slot + 1, word))
            .collect();
        let origins = words
            .iter()
            .enumerate()
            .map(|(slot, _)| (format!("{}", 900001 + slot as i64), origin.to_string()))
            .collect();
        (ProductsExport::from_rows(&rows), origins)
    }

    fn origins(origin: &str) -> HashMap<String, String> {
        [(PRODUCT.to_string(), origin.to_string())]
            .into_iter()
            .collect()
    }

    /// A Riftbound listing of card 10 (blueprint 5) of product 900001, stored as
    /// `condition`: another game's card id, so its word comes from a blueprint.
    fn riftbound(condition: &str) -> Value {
        let mut row = listing(condition);
        row["game"] = json!("riftbound");
        row["card_id"] = json!("10");
        row
    }

    /// Blueprint `editable_properties` whose condition allows exactly `words`.
    fn allowing(words: &[&str]) -> Vec<Value> {
        vec![json!({"name": "condition", "possible_values": words})]
    }

    /// What a pass read: the properties of these `(game, blueprint)` pairs.
    fn read_of(by_blueprint: &[(&str, i64, Vec<Value>)]) -> Blueprints {
        by_blueprint
            .iter()
            .map(|(game, id, properties)| ((game.to_string(), *id), properties.clone()))
            .collect()
    }

    /// The rows as [`set_words`] and the write pass see them, by listing id.
    fn by_id(rows: &[Value]) -> HashMap<String, &Value> {
        rows.iter().map(|row| (text(row.get("id")), row)).collect()
    }

    /// The arguments as the shell hands them to the job, so an option can be typed
    /// wrong in a test the same way it is typed wrong at a keyboard.
    fn given(args: &[&str]) -> Options {
        Options::parse(args.iter().copied().map(str::to_string))
    }

    #[test]
    fn a_link_that_lets_pokoin_write_sends() {
        let writes = writes_allowed(None);
        assert_eq!(writes, Writes::Send);
        assert_eq!(writes.refusal(true, false), None);
    }

    #[test]
    fn a_link_that_forbids_writing_reports_and_still_compares() {
        let writes = writes_allowed(Some("ct_to_pokoin"));
        assert_eq!(writes, Writes::Report("ct_to_pokoin"));
        assert_eq!(writes.refusal(false, false), None);
    }

    #[test]
    fn a_link_that_forbids_writing_blocks_apply_with_its_reason() {
        let writes = writes_allowed(Some("ct_to_pokoin"));
        assert_eq!(writes.refusal(true, false), Some("ct_to_pokoin"));
    }

    #[test]
    fn an_account_that_cannot_be_read_stops_the_job() {
        assert_eq!(
            writes_allowed(Some("not_connected")),
            Writes::Stop("not_connected")
        );
        assert_eq!(
            writes_allowed(Some("one_day_ready")),
            Writes::Stop("one_day_ready")
        );
    }

    #[test]
    fn the_same_condition_is_counted_as_same() {
        let plan = plan_entries(
            &[listing("MP")],
            &export("Moderately Played"),
            &origins("push"),
            &Opts::default(),
        );
        assert_eq!((plan.compared, plan.same, plan.mismatches.len()), (1, 1, 0));
        assert_eq!(plan.same_meaning, 0);
    }

    /// Each pair of one condition under two spellings: `same`, counted in
    /// `sameMeaning`, and never a mismatch a write would send.
    #[test]
    fn two_spellings_of_one_condition_compare_as_same_and_send_nothing() {
        // The stored code and the CardTrader word that mean the same condition.
        let opts = Opts::default();
        for (ct_word, stored) in [
            ("Mint", "NM"),
            ("near mint", "NM"),
            ("Lightly Played", "SP"),
            ("Played", "PL"),
            ("Damaged", "PO"),
        ] {
            let plan = plan_entries(
                &[listing(stored)],
                &export(ct_word),
                &origins("push"),
                &opts,
            );
            assert_eq!(
                (plan.compared, plan.same, plan.same_meaning),
                (1, 1, 1),
                "{ct_word} vs {stored}"
            );
            assert!(plan.mismatches.is_empty(), "{ct_word} vs {stored}");
            assert!(
                repairs(&plan, &opts, true).is_empty(),
                "{ct_word} vs {stored}"
            );
        }
    }

    #[test]
    fn a_pushed_product_is_repaired_to_the_listing() {
        let opts = Opts::default();
        let plan = plan_entries(
            &[listing("MP")],
            &export("Near Mint"),
            &origins("push"),
            &opts,
        );
        assert_eq!(plan.mismatches.len(), 1);
        assert_eq!(plan.mismatches[0].action, Action::Repair);
        assert_eq!(plan.mismatches[0].pokoin_condition, "Moderately Played");
        assert_eq!(plan.mismatches[0].ct_condition, "Near Mint");
        assert_eq!(plan.mismatches[0].product_id, PRODUCT);
        assert_eq!(repairs(&plan, &opts, true).len(), 1);
    }

    /// Without `--own` nothing changes: the seller's own product is still only
    /// reported, whatever its link origin.
    #[test]
    fn the_seller_own_product_is_reported_and_left_alone() {
        let opts = Opts::default();
        let plan = plan_entries(
            &[listing("MP")],
            &export("Near Mint"),
            &origins("import"),
            &opts,
        );
        assert_eq!(plan.mismatches.len(), 1);
        assert_eq!(plan.mismatches[0].action, Action::OwnProduct);
        assert_eq!(plan.mismatches[0].origin, "import");
        assert!(repairs(&plan, &opts, true).is_empty());
    }

    #[test]
    fn own_repairs_a_product_the_seller_made() {
        let opts = Opts {
            own: true,
            ..Default::default()
        };
        for origin in ["import", "match"] {
            let plan = plan_entries(
                &[listing("MP")],
                &export("Near Mint"),
                &origins(origin),
                &opts,
            );
            assert_eq!(plan.mismatches[0].action, Action::Repair, "{origin}");
            assert_eq!(repairs(&plan, &opts, true).len(), 1, "{origin}");
        }
    }

    /// `--own` widens which product is corrected and nothing else: a live sibling
    /// still holds, and a product with no link row is never repaired.
    #[test]
    fn own_leaves_a_sibling_and_an_unlinked_product_alone() {
        let opts = Opts {
            own: true,
            ..Default::default()
        };
        let mut row = listing("MP");
        row["has_active_sibling"] = json!(true);
        let plan = plan_entries(&[row], &export("Near Mint"), &origins("match"), &opts);
        assert_eq!(plan.mismatches[0].action, Action::Siblings);
        assert!(repairs(&plan, &opts, true).is_empty());
        let plan = plan_entries(
            &[listing("MP")],
            &export("Near Mint"),
            &HashMap::new(),
            &opts,
        );
        assert_eq!(plan.mismatches[0].origin, "none");
        assert_eq!(plan.mismatches[0].action, Action::OwnProduct);
        assert!(repairs(&plan, &opts, true).is_empty());
    }

    /// `--location`: a listing elsewhere is not compared at all. The text is a prefix,
    /// letter case aside: a word in the middle of the location is no match, one box
    /// carries its numbered neighbours with it, and an empty location is out.
    #[test]
    fn location_compares_only_the_named_place() {
        let opts = Opts {
            location: Some("rack".to_string()),
            ..Default::default()
        };
        // A prefix, not a substring: this location has the word in the middle.
        let elsewhere = listing_at("MP", "Attic rack 1");
        let plan = plan_entries(&[elsewhere], &export("Near Mint"), &origins("push"), &opts);
        assert_eq!((plan.compared, plan.mismatches.len()), (0, 0));
        assert_eq!(plan.skipped, ["location"]);
        let plan = plan_entries(
            &[listing("MP")],
            &export("Near Mint"),
            &origins("push"),
            &opts,
        );
        assert_eq!((plan.compared, plan.mismatches.len()), (1, 1));
        let named_exactly = Opts {
            location: Some("RACK A".to_string()),
            ..Default::default()
        };
        let plan = plan_entries(
            &[listing("MP")],
            &export("Near Mint"),
            &origins("push"),
            &named_exactly,
        );
        assert_eq!(plan.compared, 1);
        // A listing with no location at all matches nothing when the flag is on.
        let unplaced = listing_at("MP", "");
        let plan = plan_entries(
            &[unplaced],
            &export("Near Mint"),
            &origins("push"),
            &named_exactly,
        );
        assert_eq!(plan.compared, 0);
        assert_eq!(plan.skipped, ["location"]);
        // No word boundary: `Box 1` is the prefix of `Box 10` as well as of itself.
        let (boxed_export, boxed_links) = carrying(&["Near Mint", "Near Mint"], "push");
        let boxed = Opts {
            location: Some("Box 1".to_string()),
            ..Default::default()
        };
        let mut neighbour = listing_at("MP", "Box 10");
        neighbour["id"] = json!("22222222-2222-2222-2222-222222222222");
        neighbour["source_listing_id"] = json!("ct:900002");
        let rows = [
            listing_at("MP", "Box 1"),
            neighbour,
            listing_at("MP", "Box 2"),
        ];
        let plan = plan_entries(&rows, &boxed_export, &boxed_links, &boxed);
        assert_eq!((plan.compared, plan.mismatches.len()), (2, 2));
        assert_eq!(plan.skipped, ["location"]);
    }

    /// `--pair`: only the named pair is chosen, and the Pokoin word is part of the
    /// name - these two mismatches share their CardTrader word. The words are the
    /// printed ones, so another letter case, or the stored code, chooses nothing.
    #[test]
    fn pair_repairs_only_the_named_pair() {
        let (export, links) = carrying(&["Near Mint", "Near Mint"], "push");
        let mut poor = listing_at("PO", HERE);
        poor["id"] = json!("22222222-2222-2222-2222-222222222222");
        poor["source_listing_id"] = json!("ct:900002");
        let opts = Opts {
            pair: Some(("Near Mint".to_string(), "Moderately Played".to_string())),
            ..Default::default()
        };
        let plan = plan_entries(&[listing("MP"), poor], &export, &links, &opts);
        assert_eq!(plan.mismatches.len(), 2);
        assert_eq!(
            printed_pairs(&plan),
            ["Near Mint -> Moderately Played", "Near Mint -> Poor"]
        );
        let chosen = repairs(&plan, &opts, true);
        assert_eq!(chosen.len(), 1);
        assert_eq!(chosen[0].pokoin_condition, "Moderately Played");
        // The other half of the pair is what chose the other listing.
        let other = Opts {
            pair: Some(("Near Mint".to_string(), "Poor".to_string())),
            ..Default::default()
        };
        let chosen = repairs(&plan, &other, true);
        assert_eq!(chosen.len(), 1);
        assert_eq!(chosen[0].pokoin_condition, "Poor");
        // Case is compared exactly as printed, and without the option both are chosen.
        let folded = Opts {
            pair: Some(("near mint".to_string(), "moderately played".to_string())),
            ..Default::default()
        };
        assert!(repairs(&plan, &folded, true).is_empty());
        assert_eq!(repairs(&plan, &Opts::default(), true).len(), 2);
    }

    /// A `--pair` that names no pair the summary prints is a filter read wrong, not a
    /// pass that found nothing: it holds `--apply` under `pair_not_found` and reports the
    /// pairs that do exist, and a pair typed as printed is not held by the filter at all.
    #[test]
    fn a_pair_that_names_no_printed_pair_says_so() {
        let opts = Opts::default();
        let plan = plan_entries(
            &[listing("MP")],
            &export("Near Mint"),
            &origins("push"),
            &opts,
        );
        let pairs = printed_pairs(&plan);
        assert_eq!(pairs, ["Near Mint -> Moderately Played"]);
        assert_eq!(repairs(&plan, &opts, true).len(), 1);
        for typed in [
            ("near mint", "Moderately Played"),
            ("Near Mint", "moderately played"),
            ("Near Mint", "MP"),
            ("Near Mint", "Poor"),
        ] {
            let mistyped = Opts {
                pair: Some((typed.0.to_string(), typed.1.to_string())),
                ..Default::default()
            };
            let held = holding(Writes::Send, 1, &mistyped, &pairs);
            assert_eq!(held, Held::PairNotFound, "{typed:?}");
            assert_eq!(held.stopped_by(), Some("pair_not_found"), "{typed:?}");
        }
        let printed = Opts {
            pair: Some(("Near Mint".to_string(), "Moderately Played".to_string())),
            ..Default::default()
        };
        assert_eq!(holding(Writes::Send, 1, &printed, &pairs), Held::Send);
    }

    /// A narrowing option must be typed whole, once: left blank, stripped of its `=`,
    /// or repeated, it stops the job before anything is compared, because the value it
    /// did not carry would otherwise run the pass wider than the operator asked.
    #[test]
    fn a_narrowing_option_must_be_typed_once_with_a_value() {
        for args in [
            &["--seller=u1", "--max", "5"][..],
            &["--seller=u1", "--location", "Box"][..],
            &["--seller=u1", "--pair="][..],
            &["--seller=u1", "--game=   "][..],
            &["--seller=u1", "--max=5", "--max=50"][..],
            &["--seller=u1", "--pair=A:B", "--pair=C:D"][..],
            &["--seller=u1", "--location=Attic", "--location=Box 1"][..],
        ] {
            let parsed = Opts::parse(&given(args));
            assert!(parsed.is_err(), "{args:?} would widen the pass");
        }
        // Typed once and with a value, the same options are what a pass runs on.
        let typed = given(&["--seller=u1", "--location=Box 1", "--max=5"]);
        let opts = Opts::parse(&typed).expect("typed once");
        assert_eq!(opts.location.as_deref(), Some("Box 1"));
        assert_eq!(opts.max, 5);
        // An option another job narrows with is none of this job's business.
        let others = given(&["--seller=u1", "--statuses=", "--apply"]);
        let opts = Opts::parse(&others).expect("another job's option");
        assert_eq!(opts.max, DEFAULT_MAX);
    }

    #[test]
    fn a_product_absent_from_the_export_is_not_compared() {
        let plan = plan_entries(
            &[listing("MP")],
            &ProductsExport::default(),
            &origins("push"),
            &Opts::default(),
        );
        assert_eq!((plan.compared, plan.not_in_export, plan.same), (0, 1, 0));
    }

    #[test]
    fn an_export_with_unreadable_rows_compares_nothing() {
        let export = ProductsExport::from_rows(&[json!({"id": "not-a-product"})]);
        assert_eq!(export.unparsed_rows, 1);
        let plan = plan_entries(
            &[listing("MP")],
            &export,
            &origins("push"),
            &Opts::default(),
        );
        assert_eq!(plan.unreadable_rows, 1);
        assert_eq!((plan.compared, plan.same, plan.mismatches.len()), (0, 0, 0));
    }

    /// A listing of another game is compared on its stored condition, and the word
    /// printed for it is that condition's canonical spelling.
    #[test]
    fn another_game_is_compared_on_its_stored_condition() {
        let opts = Opts::default();
        let (export, links) = carrying(&["Poor"], "push");
        for (stored, printed) in [
            ("SP", "Slightly Played"),
            ("MP", "Moderately Played"),
            ("PL", "Played"),
        ] {
            let plan = plan_entries(&[riftbound(stored)], &export, &links, &opts);
            assert_eq!((plan.compared, plan.mismatches.len()), (1, 1), "{stored}");
            assert_eq!(plan.mismatches[0].pokoin_condition, printed, "{stored}");
            assert_eq!(plan.mismatches[0].game, "riftbound", "{stored}");
            assert_eq!(plan.mismatches[0].blueprint, Some(5), "{stored}");
        }
        // The comparison is by meaning here too, and the game is counted.
        let plan = plan_entries(&[riftbound("PO")], &export, &links, &opts);
        assert_eq!((plan.compared, plan.same, plan.same_meaning), (1, 1, 1));
        assert!(plan.mismatches.is_empty());
        assert_eq!(plan.compared_by_game.get("riftbound").copied(), Some(1));
    }

    /// The word a mismatch of another game is repaired to is the one its blueprint
    /// allows, which only [`set_words`] knows, so it runs before any choice.
    #[test]
    fn another_games_repair_sends_its_blueprint_word() {
        let opts = Opts {
            own: true,
            ..Default::default()
        };
        let (export, links) = carrying(&["Near Mint"], "match");
        let row = riftbound("SP");
        let mut plan = plan_entries(from_ref(&row), &export, &links, &opts);
        assert_eq!(plan.mismatches[0].action, Action::Repair);
        assert_eq!(plan.mismatches[0].pokoin_condition, "Slightly Played");
        let allowed = allowing(&["Near Mint", "Slightly Played", "Played"]);
        let read = read_of(&[("riftbound", 5, allowed)]);
        set_words(&mut plan, &by_id(&[row]), &read);
        assert_eq!(plan.mismatches[0].pokoin_condition, "Slightly Played");
        assert_eq!(plan.mismatches[0].skip, None);
        assert_eq!(repairs(&plan, &opts, true).len(), 1);
    }

    /// One stored condition, two blueprints: each allows a different spelling and
    /// the job sends the word that blueprint allows.
    #[test]
    fn a_blueprint_choice_decides_which_spelling_is_sent() {
        let opts = Opts {
            own: true,
            ..Default::default()
        };
        let (export, links) = carrying(&["Near Mint"], "match");
        for (allowed, sent) in [
            (&["Played"][..], "Played"),
            (&["Heavily Played"][..], "Heavily Played"),
        ] {
            let row = riftbound("PL");
            let mut plan = plan_entries(from_ref(&row), &export, &links, &opts);
            let read = read_of(&[("riftbound", 5, allowing(allowed))]);
            set_words(&mut plan, &by_id(&[row]), &read);
            assert_eq!(plan.mismatches[0].pokoin_condition, sent, "{allowed:?}");
            assert_eq!(repairs(&plan, &opts, true).len(), 1, "{allowed:?}");
        }
    }

    /// A condition the blueprint allows no word for is reported with its canonical
    /// word, counted `condition_unsupported`, and never chosen for a write.
    #[test]
    fn a_condition_the_blueprint_allows_no_word_for_is_not_sent() {
        let opts = Opts {
            own: true,
            ..Default::default()
        };
        let (export, links) = carrying(&["Near Mint"], "match");
        let row = riftbound("SP");
        let mut plan = plan_entries(from_ref(&row), &export, &links, &opts);
        let read = read_of(&[("riftbound", 5, allowing(&["Near Mint", "Played"]))]);
        set_words(&mut plan, &by_id(&[row]), &read);
        assert_eq!(plan.mismatches[0].skip, Some("condition_unsupported"));
        assert_eq!(plan.mismatches[0].pokoin_condition, "Slightly Played");
        assert_eq!(plan.skipped, ["condition_unsupported"]);
        assert!(repairs(&plan, &opts, true).is_empty());
    }

    /// The grading knows the long spellings and the push word table does not, so a
    /// blueprint can offer a word of another grade for one listing: that mismatch keeps
    /// its report, is counted `word_differs`, and is never chosen - while a word of the
    /// same grade under another spelling still is.
    #[test]
    fn a_word_that_means_another_grade_is_never_chosen() {
        let opts = Opts::default();
        let (export, links) = carrying(&["Poor"], "push");
        let row = riftbound("Heavily Played");
        let mut plan = plan_entries(from_ref(&row), &export, &links, &opts);
        assert_eq!((plan.compared, plan.mismatches.len()), (1, 1));
        assert_eq!(plan.mismatches[0].pokoin_condition, "Near Mint");
        let read = read_of(&[("riftbound", 5, allowing(&["Near Mint", "Poor"]))]);
        set_words(&mut plan, &by_id(&[row]), &read);
        assert_eq!(plan.mismatches[0].skip, Some("word_differs"));
        assert_eq!(plan.skipped, ["word_differs"]);
        assert!(repairs(&plan, &opts, true).is_empty());
        // A short code whose blueprint allows only the long spelling of that same
        // grade is a correction this pass does choose.
        let kept = riftbound("PL");
        let mut plan = plan_entries(from_ref(&kept), &export, &links, &opts);
        let wide = read_of(&[("riftbound", 5, allowing(&["Heavily Played"]))]);
        set_words(&mut plan, &by_id(&[kept]), &wide);
        assert_eq!(plan.mismatches[0].skip, None);
        assert_eq!(plan.mismatches[0].pokoin_condition, "Heavily Played");
        assert_eq!(repairs(&plan, &opts, true).len(), 1);
    }

    /// A blueprint that was read but names no condition gives this pass no word of its
    /// own: the mismatch stays reported and is counted `condition_unsupported`, never
    /// chosen for a write - the default word the save path falls back to here is not
    /// this job's to send.
    #[test]
    fn a_blueprint_without_a_condition_sends_no_default_word() {
        let opts = Opts {
            own: true,
            ..Default::default()
        };
        let (export, links) = carrying(&["Near Mint"], "match");
        let row = riftbound("SP");
        let mut plan = plan_entries(from_ref(&row), &export, &links, &opts);
        let language_only = vec![json!({"name": "language", "type": "string"})];
        let read = read_of(&[("riftbound", 5, language_only)]);
        set_words(&mut plan, &by_id(&[row]), &read);
        assert_eq!(plan.mismatches.len(), 1);
        assert_eq!(plan.mismatches[0].skip, Some("condition_unsupported"));
        assert_eq!(plan.mismatches[0].pokoin_condition, "Slightly Played");
        assert_eq!(plan.skipped, ["condition_unsupported"]);
        assert!(repairs(&plan, &opts, true).is_empty());
        // A Pokémon listing is mapped by the push alone: no blueprint is asked for it,
        // so a pass that read none of its own still has its word to send.
        let pokemon = words_of(&listing("MP"), &read);
        assert!(matches!(pokemon, Words::Through(None)));
        // And the blueprint read without a condition is held before any word is mapped.
        let held = words_of(&riftbound("SP"), &read);
        assert!(matches!(held, Words::Skip("condition_unsupported")));
    }

    /// A blueprint that cannot be read — no row, no card id that names one — keeps
    /// its mismatch reported, counted `blueprint_unknown`, and unwritten.
    #[test]
    fn an_unread_blueprint_is_reported_and_never_written() {
        let opts = Opts {
            own: true,
            ..Default::default()
        };
        let (export, links) = carrying(&["Near Mint"], "match");
        let row = riftbound("SP");
        let mut plan = plan_entries(from_ref(&row), &export, &links, &opts);
        set_words(&mut plan, &by_id(&[row]), &Blueprints::default());
        assert_eq!(plan.mismatches[0].skip, Some("blueprint_unknown"));
        assert!(repairs(&plan, &opts, true).is_empty());
        // A listing whose card id names no blueprint is the same case, unread.
        let mut blank = riftbound("SP");
        blank["card_id"] = json!(null);
        let mut plan = plan_entries(from_ref(&blank), &export, &links, &opts);
        assert!(needing_words(&plan).is_empty());
        set_words(&mut plan, &by_id(&[blank]), &Blueprints::default());
        assert_eq!(plan.mismatches[0].skip, Some("blueprint_unknown"));
        assert!(repairs(&plan, &opts, true).is_empty());
    }

    /// Only a mismatch that could be repaired asks for a blueprint: an own product
    /// left alone, or one a live sibling still sells, is read for nothing.
    #[test]
    fn only_a_repair_needs_a_blueprint() {
        let (export, links) = carrying(&["Near Mint"], "import");
        let row = riftbound("SP");
        let plan = plan_entries(from_ref(&row), &export, &links, &Opts::default());
        assert_eq!(plan.mismatches[0].action, Action::OwnProduct);
        assert!(needing_words(&plan).is_empty());
        let own = Opts {
            own: true,
            ..Default::default()
        };
        let plan = plan_entries(from_ref(&row), &export, &links, &own);
        let needed = needing_words(&plan);
        assert_eq!(
            needed.get("riftbound").map(Vec::as_slice),
            Some([5].as_slice())
        );
        let mut shared = row;
        shared["has_active_sibling"] = json!(true);
        let plan = plan_entries(&[shared], &export, &links, &own);
        assert_eq!(plan.mismatches[0].action, Action::Siblings);
        assert!(needing_words(&plan).is_empty());
    }

    /// `--game`: only that game's listings are compared, the others counted `game`.
    #[test]
    fn game_compares_only_the_named_game() {
        let (export, links) = carrying(&["Near Mint", "Near Mint"], "push");
        let mut bound = riftbound("MP");
        bound["id"] = json!("22222222-2222-2222-2222-222222222222");
        bound["source_listing_id"] = json!("ct:900002");
        let rows = [listing("MP"), bound];
        let opts = Opts {
            game: Some("riftbound".to_string()),
            ..Default::default()
        };
        let plan = plan_entries(&rows, &export, &links, &opts);
        assert_eq!((plan.compared, plan.mismatches.len()), (1, 1));
        assert_eq!(plan.mismatches[0].game, "riftbound");
        assert_eq!(plan.skipped, ["game"]);
        // Without the option every game the seller lists is compared.
        let plan = plan_entries(&rows, &export, &links, &Opts::default());
        assert_eq!((plan.compared, plan.mismatches.len()), (2, 2));
        assert!(plan.skipped.is_empty());
        assert_eq!(plan.compared_by_game.get("pokemon").copied(), Some(1));
        assert_eq!(plan.compared_by_game.get("riftbound").copied(), Some(1));
    }

    /// `--pair` is written from what a dry run printed, and for another game that
    /// is the blueprint's word: the filter compares the same two words.
    #[test]
    fn pair_names_the_word_a_blueprint_sends() {
        let opts = Opts {
            own: true,
            ..Default::default()
        };
        let (export, links) = carrying(&["Near Mint"], "match");
        let row = riftbound("PL");
        let mut plan = plan_entries(from_ref(&row), &export, &links, &opts);
        let read = read_of(&[("riftbound", 5, allowing(&["Heavily Played"]))]);
        set_words(&mut plan, &by_id(&[row]), &read);
        assert_eq!(plan.mismatches[0].pokoin_condition, "Heavily Played");
        let named = Opts {
            own: true,
            pair: Some(("Near Mint".to_string(), "Heavily Played".to_string())),
            ..Default::default()
        };
        assert_eq!(repairs(&plan, &named, true).len(), 1);
        // The canonical word of the same condition chooses nothing: it is not what
        // this blueprint sends, so it is not what the dry run printed.
        let canonical = Opts {
            own: true,
            pair: Some(("Near Mint".to_string(), "Played".to_string())),
            ..Default::default()
        };
        assert!(repairs(&plan, &canonical, true).is_empty());
    }

    /// Pokémon is mapped by the push alone: its mismatch asks for no blueprint, and
    /// a pass of it counts, words and chooses exactly as it did before this.
    #[test]
    fn a_pokemon_listing_needs_no_blueprint() {
        let opts = Opts::default();
        let mut row = listing("MP");
        row["card_id"] = json!("10");
        let mut plan = plan_entries(
            from_ref(&row),
            &export("Near Mint"),
            &origins("push"),
            &opts,
        );
        assert!(needing_words(&plan).is_empty());
        set_words(&mut plan, &by_id(&[row]), &Blueprints::default());
        assert_eq!(plan.mismatches[0].pokoin_condition, "Moderately Played");
        assert_eq!(plan.mismatches[0].skip, None);
        assert_eq!(plan.compared_by_game.get("pokemon").copied(), Some(1));
        assert_eq!(repairs(&plan, &opts, true).len(), 1);
    }

    /// The write gate is one rule for every game, and for Pokémon the graded word is
    /// the stored condition's own: a listing kept as "Excellent" is sent as "Slightly
    /// Played", because those two words mean one grade, not held back as another.
    #[test]
    fn an_excellent_pokemon_is_sent_as_slightly_played() {
        let opts = Opts::default();
        let row = listing("Excellent");
        let mut plan = plan_entries(
            from_ref(&row),
            &export("Near Mint"),
            &origins("push"),
            &opts,
        );
        set_words(&mut plan, &by_id(from_ref(&row)), &Blueprints::default());
        assert_eq!(plan.mismatches[0].pokoin_condition, "Slightly Played");
        assert_eq!(plan.mismatches[0].skip, None);
        assert_eq!(repairs(&plan, &opts, true).len(), 1);
        assert!(word_means_the_row("Slightly Played", &row));
        assert!(!word_means_the_row("Near Mint", &row));
    }

    #[test]
    fn every_spelling_of_poor_compares_as_poor() {
        let opts = Opts::default();
        for condition in ["PO", "Poor", "DMG"] {
            let plan = plan_entries(
                &[listing(condition)],
                &export("Near Mint"),
                &origins("push"),
                &opts,
            );
            assert_eq!(plan.mismatches.len(), 1, "{condition}");
            assert_eq!(plan.mismatches[0].pokoin_condition, "Poor", "{condition}");
        }
    }

    #[test]
    fn a_product_with_a_live_sibling_is_never_written() {
        let mut row = listing("MP");
        row["has_active_sibling"] = json!(true);
        let opts = Opts::default();
        let plan = plan_entries(&[row], &export("Near Mint"), &origins("push"), &opts);
        assert_eq!(plan.mismatches.len(), 1);
        assert_eq!(plan.mismatches[0].action, Action::Siblings);
        // Not among what `--apply` sends, even though it is a `push` product.
        assert!(repairs(&plan, &opts, true).is_empty());
    }

    /// A refused link takes the whole write pass away, not one entry of it.
    #[test]
    fn a_link_that_refuses_writes_sends_nothing() {
        let opts = Opts::default();
        let plan = plan_entries(
            &[listing("MP")],
            &export("Near Mint"),
            &origins("push"),
            &opts,
        );
        assert_eq!(repairs(&plan, &opts, true).len(), 1);
        assert!(repairs(&plan, &opts, false).is_empty());
    }

    /// The link gate the write pass runs under: a one-way link holds the whole pass
    /// back under its reason, and `--override-link` alone lets the chosen corrections.
    #[test]
    fn override_link_writes_through_a_one_way_link() {
        let opts = Opts::default();
        let plan = plan_entries(
            &[listing("MP")],
            &export("Near Mint"),
            &origins("push"),
            &opts,
        );
        let chosen = repairs(&plan, &opts, true);
        assert_eq!(chosen.len(), 1);
        let one_way = writes_allowed(Some("ct_to_pokoin"));
        let held = holding(one_way, chosen.len(), &opts, &[]);
        assert_eq!(held, Held::Link("ct_to_pokoin"));
        assert_eq!(held.stopped_by(), Some("ct_to_pokoin"));
        let waiver = Opts {
            override_link: true,
            ..Default::default()
        };
        let waived = holding(one_way, chosen.len(), &waiver, &[]);
        assert_eq!(waived, Held::Send);
        assert!(waived.stopped_by().is_none());
    }

    /// Nothing waives a CardTrader that cannot be read: `Writes::Stop` is the gate's own
    /// reason, whatever `--override-link` says.
    #[test]
    fn override_link_never_writes_an_account_that_cannot_be_read() {
        let waived = Opts {
            override_link: true,
            ..Default::default()
        };
        for reason in ["not_connected", "one_day_ready"] {
            let writes = writes_allowed(Some(reason));
            assert_eq!(writes, Writes::Stop(reason));
            assert_eq!(writes.refusal(true, true), Some(reason));
            assert_eq!(holding(writes, 1, &waived, &[]), Held::Link(reason));
            assert_eq!(holding(writes, 1, &waived, &[]).stopped_by(), Some(reason));
        }
    }

    /// The ceiling holds a pass before it sends anything, and a dry run sees it too:
    /// 51 repairs at the default 50 hold the whole pass, exactly 50 send them all, and
    /// a wider `--max` sends the same 51.
    #[test]
    fn a_pass_over_max_sends_nothing_at_all() {
        let words = ["Near Mint"; 51];
        let (export, links) = carrying(&words, "push");
        let opts = Opts::default();
        let plan = plan_entries(&listings(51), &export, &links, &opts);
        let many = repairs(&plan, &opts, true).len();
        assert_eq!(many, 51);
        let held = holding(Writes::Send, many, &opts, &[]);
        assert_eq!(held, Held::OverMax);
        assert_eq!(held.stopped_by(), Some("over_max"));
        // The boundary: a pass of exactly `--max` repairs is one that sends them.
        assert_eq!(holding(Writes::Send, opts.max, &opts, &[]), Held::Send);
        let too_many = opts.max + 1;
        assert_eq!(holding(Writes::Send, too_many, &opts, &[]), Held::OverMax);
        assert!(over_max(many, DEFAULT_MAX) && !over_max(many, 100));
        let wider = Opts {
            max: 100,
            ..Default::default()
        };
        assert_eq!(holding(Writes::Send, many, &wider, &[]), Held::Send);
    }

    #[test]
    fn an_export_without_a_condition_compares_nothing() {
        let export =
            ProductsExport::from_rows(&[json!({"id": 900001, "game_id": 5, "quantity": 1})]);
        let plan = plan_entries(
            &[listing("MP")],
            &export,
            &origins("push"),
            &Opts::default(),
        );
        assert_eq!((plan.compared, plan.mismatches.len()), (0, 0));
        assert_eq!(plan.skipped, ["no_condition"]);
    }

    #[test]
    fn identical_copies_of_one_product_are_compared_once() {
        let mut copy = listing("MP");
        copy["id"] = json!("22222222-2222-2222-2222-222222222222");
        let opts = Opts::default();
        let plan = plan_entries(
            &[listing("MP"), copy],
            &export("Near Mint"),
            &origins("push"),
            &opts,
        );
        assert_eq!(plan.mismatches.len(), 1);
        assert_eq!(plan.skipped, ["same_product"]);
        // Two listings of one product, one entry and one write for it.
        let sending = repairs(&plan, &opts, true);
        assert_eq!(sending.len(), 1);
        assert_eq!(sending[0].listing_id, FIRST_ID);
    }

    /// The options are off unless given, and a `--pair`, `--game` or `--max` that
    /// is not what it looks like stops the job instead of passing quietly.
    #[test]
    fn the_new_options_default_off_and_parse() {
        let bare = Opts::parse(&Options::parse(["--seller=u1".to_string()])).unwrap();
        assert!(!bare.own && !bare.override_link);
        assert!(bare.location.is_none() && bare.pair.is_none());
        assert!(bare.game.is_none() && bare.keeps_game("magic") && bare.keeps_game("pokemon"));
        assert_eq!(bare.max, DEFAULT_MAX);
        let opts = Opts::parse(&Options::parse([
            "--own".to_string(),
            "--override-link".to_string(),
            "--location=   Rack  ".to_string(),
            "--game= riftbound ".to_string(),
            "--pair= Near Mint : Slightly Played ".to_string(),
            "--max=7".to_string(),
        ]))
        .unwrap();
        assert!(opts.own && opts.override_link);
        assert_eq!(opts.location.as_deref(), Some("Rack"));
        assert_eq!(opts.game.as_deref(), Some("riftbound"));
        assert!(opts.keeps_game("riftbound") && !opts.keeps_game("pokemon"));
        assert_eq!(
            opts.pair,
            Some(("Near Mint".to_string(), "Slightly Played".to_string()))
        );
        assert_eq!(opts.max, 7);
        for broken in ["--pair=Near Mint", "--max=many"] {
            assert!(
                Opts::parse(&Options::parse([broken.to_string()])).is_err(),
                "{broken}"
            );
        }
        // A blank `--game=` is a filter nobody finished typing, so the pass stops.
        assert!(Opts::parse(&given(&["--seller=u1", "--game="])).is_err());
    }
}
