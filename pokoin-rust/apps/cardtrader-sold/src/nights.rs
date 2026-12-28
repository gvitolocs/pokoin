//! Nightly run folders (`~/data/pokoin-catalog-refresh/daily/<UTC date>/`)
//! and the game targets and books inside them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use chrono::{Datelike, NaiveDate};
use serde_json::{json, Value};

use crate::engine::Day;

pub fn day_of(date: NaiveDate) -> Day {
    date.num_days_from_ce()
}

pub fn date_of(day: Day) -> NaiveDate {
    NaiveDate::from_num_days_from_ce_opt(day).unwrap_or(NaiveDate::MIN)
}

pub fn parse_date(text: &str) -> Result<NaiveDate, String> {
    NaiveDate::parse_from_str(text.trim(), "%Y-%m-%d")
        .map_err(|_| format!("{text:?} is not a YYYY-MM-DD date"))
}

/// One night's folder, and what the dump that wrote it said about itself.
#[derive(Clone, Debug)]
pub struct RunDir {
    pub day: Day,
    pub path: PathBuf,
    pub dump: DumpStatus,
    /// Expansions per game in this night's `_expansions-all.json`, the list the dump
    /// worked from. Empty when the folder has no such file.
    pub game_expansions: BTreeMap<i64, usize>,
}

/// `listing-dump-status.json`, written by both dumpers as they go. A dump killed
/// part-way — the nightly one runs out of memory — leaves the file without
/// `finishedAt`, which is the only trace it has of itself.
///
/// Every field but `errors` describes the whole run, all games together, so on a night
/// whose folder says how many expansions this game has (`RunDir::game_expansions`) the
/// file decides nothing: the game's own book is the better evidence. It is read where
/// that count is missing, and nowhere else.
#[derive(Clone, Debug, Default)]
pub struct DumpStatus {
    /// The file was there and named at least one of the fields below. An absent file, an
    /// empty one and an object with none of them say nothing about the night, which is
    /// then judged on its book count alone.
    pub known: bool,
    /// The file was there but did not parse: a dump rewrites it inside its own loop, so a
    /// truncated file is a crash of the writer, not a verdict on the night. One warning
    /// line per night says so, and the counts decide.
    pub unreadable: bool,
    /// `finishedAt`.
    pub finished: bool,
    /// `stoppedAtDeadline`, `abandonedExpansionId` or `blocked`.
    pub stopped: bool,
    /// `completed`: expansion books stored, every game.
    pub completed: u64,
    /// `totalExpansions`: the ones it meant to store.
    pub total: u64,
    /// `errors[]` grouped: the expansions each game's dump admits it failed.
    pub errors: BTreeMap<i64, BTreeSet<i64>>,
}

impl DumpStatus {
    /// The expansions this game's dump failed, which are the books to leave out. A
    /// failure the file does not attribute to a game counts here too: CardTrader game
    /// ids start at one, so bucket `0` could be this game's.
    pub fn failed(&self, game_id: i64) -> BTreeSet<i64> {
        let unattributed = self.errors.get(&0);
        match (self.errors.get(&game_id), unattributed) {
            (None, None) => BTreeSet::new(),
            (None, Some(odd)) => odd.clone(),
            (Some(own), None) => own.clone(),
            (Some(own), Some(odd)) => own.union(odd).copied().collect(),
        }
    }

    /// The dump did not finish the book it started. Only a status file that names one of
    /// the run-wide fields can say so: an old night dumped before the file was written, a
    /// file that did not parse, and an object that names none of them are all silent, and
    /// the night is judged on its book counts.
    pub fn interrupted(&self) -> bool {
        self.known && (!self.finished || self.stopped || self.completed < self.total)
    }
}

impl RunDir {
    pub fn books_dir(&self) -> PathBuf {
        self.path.join("listing-books")
    }

    /// Every book file in the folder as `(game id, expansion id, path)`, the books the dump
    /// admitted failing included. `<game>-<expansion>.ctb`, or `.json.gz` for a night whose
    /// book was never converted; a name whose expansion token is not a number is not a book.
    fn book_files(&self) -> Result<Vec<(i64, i64, PathBuf)>, String> {
        let dir = self.books_dir();
        let mut files = Vec::new();
        for entry in
            std::fs::read_dir(&dir).map_err(|error| format!("{}: {error}", dir.display()))?
        {
            let path = entry
                .map_err(|error| format!("{}: {error}", dir.display()))?
                .path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let Some((game, rest)) = name.split_once('-') else {
                continue;
            };
            let Ok(game_id) = game.parse::<i64>() else {
                continue;
            };
            let stem = rest
                .strip_suffix(".ctb")
                .or_else(|| rest.strip_suffix(".json.gz"));
            let Some(expansion) = stem.and_then(|stem| stem.parse::<i64>().ok()) else {
                continue;
            };
            files.push((game_id, expansion, path));
        }
        files.sort();
        Ok(files)
    }

    /// `(expansion id, path)` of this game's books, expansion order.
    pub fn game_books(&self, game_id: i64) -> Result<Vec<(i64, PathBuf)>, String> {
        let skip = self.dump.failed(game_id);
        let mut books: Vec<(i64, PathBuf)> = self
            .book_files()?
            .into_iter()
            .filter(|(game, expansion, _)| *game == game_id && !skip.contains(expansion))
            .map(|(_, expansion, path)| (expansion, path))
            .collect();
        books.dedup_by_key(|(expansion, _)| *expansion);
        Ok(books)
    }

    /// The expansions this folder holds a book for, the ones whose dump failed and whose book
    /// will not decode included. `run_game` hands it to `NightBooks::book_expansions`, which is
    /// what a partial night's rewrite is scoped to and what the fallback denominator counts.
    pub fn game_book_expansions(&self, game_id: i64) -> BTreeSet<i64> {
        let Ok(files) = self.book_files() else {
            return BTreeSet::new();
        };
        files
            .into_iter()
            .filter(|(game, _, _)| *game == game_id)
            .map(|(_, expansion, _)| expansion)
            .collect()
    }

    /// `(books, expansion ids)` per game over the whole folder, from the listing alone: no book is
    /// opened. [`RunDir::game_book_expansions`] answers it for one game, which is what the replay
    /// needs; the check of a night walks every game it has, and reading the folder once per game
    /// would read it as many times as there are games.
    pub fn night_books_by_game(&self) -> Result<BTreeMap<i64, (usize, BTreeSet<i64>)>, String> {
        let mut games: BTreeMap<i64, (usize, BTreeSet<i64>)> = BTreeMap::new();
        for (game, expansion, _) in self.book_files()? {
            let books = games.entry(game).or_default();
            books.0 += 1;
            books.1.insert(expansion);
        }
        Ok(games)
    }
}

/// How much of a game's expansions a night has to have to be judged complete. A dump
/// that stopped early loses whole expansions, so a fifth of the book is unmistakable;
/// the margin is there for the nights a new expansion landed on.
pub const COMPLETE_SHARE: f64 = 0.9;

/// The count half of the rule, in one place: does `books` fall short of the denominator?
/// [`NightBooks::partial`] judges a night with it, and the replay asks it after every decoded
/// book to know whether that night still needs a blueprint list remembered for it.
pub fn book_is_short(books: usize, denominator: f64) -> bool {
    book_short(books, denominator, COMPLETE_SHARE)
}

/// The same comparison with its bar named, so the two bars below cannot grow apart.
pub fn book_short(books: usize, denominator: f64, share: f64) -> bool {
    denominator > 0.0 && (books as f64) < share * denominator
}

/// How much of a game's book the nightly dump has to bring in for the night to be a full import:
/// 95%. Stricter than [`COMPLETE_SHARE`] because it answers a different question: that one asks
/// whether a night may rewrite a whole day, this one whether the dump brought the catalog it set
/// out to bring. A night between the two is priced by the replay and still named in the summary.
pub const DUMP_COMPLETE_SHARE: f64 = 0.95;

/// One night's evidence for one game, as the replay of it left it.
#[derive(Clone, Debug)]
pub struct NightBooks {
    pub day: Day,
    pub game: i64,
    /// This game's expansion books that decoded, so the expansions the night observed.
    pub books: usize,
    /// This game's books that were there and did not decode.
    pub failed: usize,
    /// The game's expansion count in this night's `_expansions-all.json`, when the
    /// folder has one: the denominator the dump itself worked to.
    pub expansions: Option<usize>,
    /// The expansions this night's folder holds a book for, decoded or not — the ids of
    /// `RunDir::game_book_expansions`. A partial night rewrites every blueprint of each of
    /// them (`run::write_plan`), and they are what the fallback denominator counts. Empty in
    /// a fixture that names none, where the count stands in for the list.
    pub book_expansions: BTreeSet<i64>,
    pub dump: DumpStatus,
}

/// The ids of the expansions a night has books for, so a window can be measured by the
/// expansions it saw rather than by a count. A night that names none is measured by its own
/// `books`, which is the same set when nights differ only in size.
fn night_ids(night: &NightBooks) -> BTreeSet<i64> {
    if !night.book_expansions.is_empty() {
        return night.book_expansions.clone();
    }
    (1..=night.books as i64).collect()
}

impl NightBooks {
    /// Why this night cannot be judged whole, `None` when it can. `reference` is the
    /// window's own estimate of a complete night's book count, used only when the folder
    /// does not name this game's expansion count.
    fn partial(&self, reference: Option<f64>) -> Option<String> {
        self.short_of(reference, COMPLETE_SHARE, self.expansions)
    }

    /// The judgement of [`NightBooks::partial`] with its bar and its denominator given, so the
    /// replay that scopes a write and [`night_verdict`] that reports a night read one rule.
    /// `expansions` is the folder's own count, which [`night_verdict`] replaces with the book of
    /// the earlier nights when the folder names none.
    fn short_of(
        &self,
        reference: Option<f64>,
        share: f64,
        expansions: Option<usize>,
    ) -> Option<String> {
        if self.books == 0 {
            return Some("no book for this game".to_string());
        }
        // The game's own evidence wins. Completeness is per game: a book that covers this
        // game's expansions is a complete night for it whatever the rest of the run's dump
        // managed, and `completed`/`totalExpansions` count every game in the run. One
        // Bridge timeout on a Magic expansion, or a deadline stop after Pokémon finished,
        // cannot condemn a whole Pokémon book.
        if let Some(total) = expansions {
            return short_by(self.books, total as f64, share);
        }
        // Without that count the hole in a book is invisible to the arithmetic — the night
        // looks exactly as large as a night that simply has fewer expansions — so the
        // dump's own admission and the window's estimate are all there is to judge by.
        if self.failed > 0 {
            return Some(format!("{} books did not decode", self.failed));
        }
        if !self.dump.failed(self.game).is_empty() {
            return Some(format!(
                "the dump failed {} of this game's expansions",
                self.dump.failed(self.game).len()
            ));
        }
        if self.dump.interrupted() {
            return Some(if self.dump.stopped {
                "the dump stopped at its deadline".to_string()
            } else if !self.dump.finished {
                "the dump never reported finishing".to_string()
            } else {
                format!(
                    "the dump ended after {} of {} expansions",
                    self.dump.completed, self.dump.total
                )
            });
        }
        short_by(self.books, reference?, share)
    }
}

/// The reason a book of `books` is short of a denominator, `None` when it is not.
fn short_by(books: usize, denominator: f64, share: f64) -> Option<String> {
    book_short(books, denominator, share).then(|| {
        format!(
            "{books} of {denominator:.0} expansions, below {:.0}% of it",
            share * 100.0
        )
    })
}

/// The nights whose book covers the game's expansions: `books >= COMPLETE_SHARE *
/// expansions`, `expansions` being this game's count in the night's own folder, or the
/// window's [`book_reference`] where the folder does not name it. An expansion missing
/// from the book — one the dump failed, or one whose file did not decode — is simply not
/// observed there, so its listings carry over to the next night that has it rather than
/// condemning this one.
///
/// A night left out of the result is not left unwritten: the replay replaces the rows of
/// the expansions it did hold and touches nothing else, which is what keeps a fifth of a
/// catalog from being read as a sell-out. See `run::write_plan`.
pub fn complete_nights(nights: &[NightBooks]) -> BTreeSet<Day> {
    let reference = book_reference(nights);
    nights
        .iter()
        .filter(|night| night.partial(reference).is_none())
        .map(|night| night.day)
        .collect()
}

/// The nights that are not complete, with what each held and why, so the report before a
/// write can list them per database. `observed` is the expansions whose book the night
/// fed the engine, `missing` the ones its own denominator counts that it did not.
pub fn partial_nights(nights: &[NightBooks]) -> Vec<Value> {
    let reference = book_reference(nights);
    nights
        .iter()
        .filter_map(|night| {
            night.partial(reference).map(|why| {
                json!({
                    "day": date_of(night.day).to_string(),
                    "books": night.books,
                    "expansions": night.expansions,
                    "observed": night.books,
                    "missing": night
                        .expansions
                        .map(|total| total.saturating_sub(night.books)),
                    "why": why,
                })
            })
        })
        .collect()
}

/// The window's estimate of a complete night's book count: see [`complete_nights`]. Only
/// used when no night in it names this game's expansion count, so nothing outside the window
/// itself says how big the catalog is.
///
/// It is the number of *distinct* expansions the window holds a book for on any night. A
/// measure taken from the counts instead — the fullest night, the median, the counts that agree
/// — cannot tell a dump that died from a catalog that is simply smaller, and every candidate
/// that fixes one of those breaks the other: the fullest night condemns a window whose catalog
/// grew mid-window, the median condemns a window that has been dying longer than it is long.
/// Ids can: an expansion no night of the window ever had a book for is not a hole in any of
/// them, and one that some nights have is measured where it is missing.
///
/// One night that holds books the rest never had therefore raises the bar for all of them, and
/// fifteen nights of 863 beside one night of 963 are fifteen partial nights. That is intended.
/// Calling a night partial costs it the reach of its write, not the write: it is still rewritten
/// for every expansion it observed (`run::write_plan`), while calling a short night complete
/// deletes a whole day and prices it from a part of the catalog.
pub fn book_reference(nights: &[NightBooks]) -> Option<f64> {
    let ids: BTreeSet<i64> = nights
        .iter()
        .filter(|night| night.books > 0)
        .flat_map(night_ids)
        .collect();
    (!ids.is_empty()).then_some(ids.len() as f64)
}

/// One game's night, judged as a full import or not, with the numbers a report is made of: the
/// books the folder held, the book it was measured against, which of the two that number came
/// from, and the reason a night that fell short gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameVerdict {
    pub day: Day,
    pub game: i64,
    /// `complete`, `partial` or `missing`.
    pub verdict: &'static str,
    pub books: usize,
    /// The book the night was measured against: 0 when nothing names one.
    pub expected: usize,
    /// Which number `expected` is: `"this night's list"`, `"earlier nights"` or `"nothing"`.
    pub expectation: &'static str,
    pub observed: usize,
    pub missing: usize,
    pub why: Option<String>,
}

impl GameVerdict {
    pub fn value(&self) -> Value {
        json!({
            "day": date_of(self.day).to_string(),
            "gameId": self.game,
            "verdict": self.verdict,
            "books": self.books,
            "expected": self.expected,
            "expectation": self.expectation,
            "observed": self.observed,
            "missing": self.missing,
            "why": self.why,
        })
    }
}

/// Is this game's night a full import, at [`DUMP_COMPLETE_SHARE`]? The denominator is the night's
/// own expansion list when its folder names one, and `history` — how big the game's book was on
/// the nights before it — when it does not. A night with no book is missing whichever of the two
/// measures it; a night with a book nothing measures is complete, because nothing can say a part
/// of it is gone, which is the only way a game that is new to the root can be read.
pub fn night_verdict(night: &NightBooks, history: Option<usize>) -> GameVerdict {
    let list = night.expansions.filter(|total| *total > 0);
    let expected = list.or_else(|| history.filter(|total| *total > 0));
    let expectation = if list.is_some() {
        "this night's list"
    } else if expected.is_some() {
        "earlier nights"
    } else {
        "nothing"
    };
    let why = night.short_of(None, DUMP_COMPLETE_SHARE, expected);
    let verdict = if night.books == 0 {
        "missing"
    } else if why.is_some() {
        "partial"
    } else {
        "complete"
    };
    GameVerdict {
        day: night.day,
        game: night.game,
        verdict,
        books: night.books,
        expected: expected.unwrap_or(0),
        expectation,
        observed: night.books,
        missing: expected.map_or(0, |total| total.saturating_sub(night.books)),
        why,
    }
}

/// A night with no folder of its own. The rule needs no denominator to call that missing — there
/// is no book — but the mail wants the number the game's own book was measured against, which is
/// `expected` here and nowhere else on such a night.
pub fn missing_night(day: Day, game: i64, expected: usize) -> GameVerdict {
    GameVerdict {
        day,
        game,
        verdict: "missing",
        books: 0,
        expected,
        expectation: if expected > 0 {
            "earlier nights"
        } else {
            "nothing"
        },
        observed: 0,
        missing: expected,
        why: Some("no dump folder for this night".to_string()),
    }
}

/// Run folders between `from` and `to` (inclusive) that hold listing books.
pub fn discover(root: &Path, from: Option<Day>, to: Option<Day>) -> Result<Vec<RunDir>, String> {
    let mut runs = Vec::new();
    for entry in std::fs::read_dir(root).map_err(|error| format!("{}: {error}", root.display()))? {
        let path = entry
            .map_err(|error| format!("{}: {error}", root.display()))?
            .path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let Ok(date) = parse_date(name) else { continue };
        let day = day_of(date);
        if from.is_some_and(|from| day < from) || to.is_some_and(|to| day > to) {
            continue;
        }
        if !path.join("listing-books").is_dir() {
            continue;
        }
        let dump = read_dump_status(&path.join("listing-dump-status.json"));
        let game_expansions = read_expansion_counts(&path.join("_expansions-all.json"));
        runs.push(RunDir {
            day,
            path,
            dump,
            game_expansions,
        });
    }
    runs.sort_by_key(|run| run.day);
    Ok(runs)
}

/// `listing-dump-status.json`. A file that is not there, and one that names none of the
/// fields the reader knows, say nothing: `known` stays false and the night is judged on
/// its book count. A file that is there and does not parse is the writer's crash, not the
/// book's — the dumpers rewrite the file inside their own loop, so a truncated one is a
/// real shape — and it says so once per night before leaving the counts to decide.
fn read_dump_status(path: &Path) -> DumpStatus {
    let Ok(text) = std::fs::read_to_string(path) else {
        return DumpStatus::default();
    };
    let status = decode_dump_status(&text);
    if status.unreadable {
        eprintln!(
            "pokoin-cardtrader-sold: {} is present but unreadable: the night is judged on its book counts",
            path.display()
        );
    }
    status
}

/// The keys [`read_dump_status`] reads, so an object with none of them can be told from one
/// that says the dump did not finish.
const STATUS_KEYS: [&str; 7] = [
    "finishedAt",
    "stoppedAtDeadline",
    "abandonedExpansionId",
    "blocked",
    "completed",
    "totalExpansions",
    "errors",
];

/// The same file from its text: unparsable, or not an object, is `unreadable`; an object
/// naming none of [`STATUS_KEYS`] is no verdict; anything else is read.
fn decode_dump_status(text: &str) -> DumpStatus {
    let Ok(Value::Object(status)) = serde_json::from_str::<Value>(text) else {
        return DumpStatus {
            unreadable: true,
            ..DumpStatus::default()
        };
    };
    let num = |key: &str| status.get(key).and_then(json_u64).unwrap_or(0);
    let mut errors: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
    for error in status
        .get("errors")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(expansion), game) = (
            error.get("expansionId").and_then(json_i64),
            error.get("gameId").and_then(json_i64).unwrap_or(0),
        ) else {
            continue;
        };
        errors.entry(game).or_default().insert(expansion);
    }
    DumpStatus {
        known: STATUS_KEYS.iter().any(|key| status.contains_key(*key)),
        unreadable: false,
        finished: status.contains_key("finishedAt"),
        stopped: status.contains_key("stoppedAtDeadline")
            || status.contains_key("abandonedExpansionId")
            || status.contains_key("blocked"),
        completed: num("completed"),
        total: num("totalExpansions"),
        errors,
    }
}

/// Expansions per game in `_expansions-all.json`, the list the dump built its books
/// from. An empty map when the folder has no such file: the night is then judged
/// against the window instead.
fn read_expansion_counts(path: &Path) -> BTreeMap<i64, usize> {
    let mut counts = BTreeMap::new();
    let Value::Array(expansions) = read_json(path).unwrap_or(Value::Null) else {
        return counts;
    };
    for expansion in expansions {
        if let Some(game) = expansion.get("game_id").and_then(json_i64) {
            *counts.entry(game).or_default() += 1;
        }
    }
    counts
}

fn json_u64(value: &Value) -> Option<u64> {
    json_i64(value).and_then(|value| u64::try_from(value).ok())
}

/// A decoded book (`.ctb` with the night's `sellers.jsonl`, or `.json.gz`).
pub fn read_book(path: &Path, sellers: Option<&ctbook::Sellers>) -> Result<Value, String> {
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if name.ends_with(".json.gz") || name.ends_with(".json") {
        return ctbook::read_json_book(path).map_err(|error| error.to_string());
    }
    let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let header = ctbook::read_header(&bytes).map_err(|error| error.to_string())?;
    if header.needs_sellers {
        let sellers =
            sellers.ok_or_else(|| format!("{} needs {}", path.display(), ctbook::SELLERS_FILE))?;
        ctbook::read_with_sellers(&bytes, sellers).map_err(|error| error.to_string())
    } else {
        ctbook::read(&bytes).map_err(|error| error.to_string())
    }
}

/// CardTrader's game id for Pokémon: the one database whose sold graph the Oracle SQL job
/// also writes, whose listings name their printing by expansion nationality, and whose
/// `reverse` column means a reverse holo only.
pub const POKEMON_GAME_ID: i64 = 5;

/// A game the daily job dumps (`<db>-target.json`).
#[derive(Clone, Debug)]
pub struct Game {
    pub slug: String,
    pub game_id: i64,
    pub database: String,
}

impl Game {
    pub fn is_pokemon(&self) -> bool {
        self.game_id == POKEMON_GAME_ID
    }
}

pub fn load_targets(run: &Path) -> Result<Vec<Game>, String> {
    let mut games = Vec::new();
    for entry in std::fs::read_dir(run).map_err(|error| format!("{}: {error}", run.display()))? {
        let path = entry
            .map_err(|error| format!("{}: {error}", run.display()))?
            .path();
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !name.ends_with("-target.json") {
            continue;
        }
        let value = read_json(&path)?;
        let game_id = value
            .get("cardtraderGameId")
            .and_then(json_i64)
            .ok_or_else(|| format!("{name}: missing cardtraderGameId"))?;
        let schema = value.get("schema").and_then(Value::as_str).unwrap_or("");
        let (slug, database) = if game_id == POKEMON_GAME_ID {
            ("pokemon".to_string(), "pokoin_marketplace".to_string())
        } else {
            let slug = value
                .get("game")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            (
                slug,
                format!(
                    "pokoin_{}",
                    schema.strip_prefix("marketplace_").unwrap_or(schema)
                ),
            )
        };
        if slug.is_empty() || !is_ident(&database) {
            return Err(format!("{name}: bad game slug or database"));
        }
        games.push(Game {
            slug,
            game_id,
            database,
        });
    }
    games.sort_by_key(|game| game.game_id);
    Ok(games)
}

pub fn is_ident(value: &str) -> bool {
    let mut chars = value.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

pub fn read_json(path: &Path) -> Result<Value, String> {
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn json_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
}
