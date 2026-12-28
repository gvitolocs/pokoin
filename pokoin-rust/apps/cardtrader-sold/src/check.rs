//! `--check-night DAY`: did the nightly dump bring in a full book for every game it expects?
//!
//! The dump is meant to write every expansion book of every game, so a night that did not has to be
//! said out loud rather than priced quietly. The nights read before this existed came in with no
//! folder at all, with a book of one expansion, and with a third of a catalog, and every reader of
//! them saw a run that had finished. The judgement is [`crate::nights::night_verdict`] — the rule
//! the replay already uses to scope a partial night's write, at the stricter bar a full import is
//! held to — and this module only walks folders.
//!
//! Read-only by construction: the folder listing and the status files a night writes, never a book,
//! and nothing is written unless `--out` names a file. Exit 0 when every expected game came in
//! whole, 1 when a game is partial or missing, 2 when the check could not be done at all.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{json, Value};

use crate::engine::Day;
use crate::nights::{self, date_of, DumpStatus, GameVerdict, NightBooks, RunDir};

/// How many nights before the checked one are read for the size of a game's book. A night whose own
/// folder names no expansion count is measured against these, so a catalog that grew is not called
/// short on the night it grew.
pub const HISTORY_NIGHTS: Day = 14;

/// How many of a night's short games its line names. The file carries all of them.
const NAMED_GAMES: usize = 6;

/// One game of the night, named the way the night's own targets name it.
#[derive(Debug)]
pub struct Row {
    pub game: String,
    pub verdict: GameVerdict,
}

impl Row {
    /// The game, the books found, the books expected and the verdict: what a night that is not a
    /// full import says, one line per game.
    fn line(&self) -> String {
        let verdict = &self.verdict;
        let expected = match verdict.expected {
            0 => "nothing".to_string(),
            total => format!("{total} ({})", verdict.expectation),
        };
        let name = &self.game;
        let found = verdict.books;
        let state = verdict.verdict;
        let head = format!("{name}: {found} books, expected {expected}, {state}");
        match &verdict.why {
            Some(why) => format!("{head} — {why}"),
            None => head,
        }
    }

    /// The verdict's facts, with the game's name beside its id.
    fn value(&self) -> Value {
        let mut facts = self.verdict.value();
        if let Some(facts) = facts.as_object_mut() {
            facts.insert("game".to_string(), json!(self.game));
        }
        facts
    }
}

/// One night of the dump, judged game by game.
#[derive(Debug)]
pub struct Report {
    pub day: Day,
    /// Whether the night had a folder of its own. Without one, every game the earlier nights had a
    /// book for is missing: that is all a folder that was never written can be read as.
    pub folder: bool,
    pub games: Vec<Row>,
}

impl Report {
    /// How many games came in whole, how many fell short of the bar and how many had no book.
    fn counts(&self) -> (usize, usize, usize) {
        let mut counts = (0, 0, 0);
        for row in &self.games {
            match row.verdict.verdict {
                "complete" => counts.0 += 1,
                "partial" => counts.1 += 1,
                _ => counts.2 += 1,
            }
        }
        counts
    }

    /// The games whose night is not a full import, in the order they are reported.
    pub fn incomplete(&self) -> Vec<&Row> {
        let mut short = Vec::new();
        for row in &self.games {
            if row.verdict.verdict != "complete" {
                short.push(row);
            }
        }
        short
    }

    /// Every expected game came in whole, which is what the exit code says.
    pub fn is_complete(&self) -> bool {
        self.incomplete().is_empty()
    }

    /// One line for the night, naming the games that fell short with their counts so the journal,
    /// and the mail built from it, carry the answer without the file.
    fn summary(&self) -> String {
        let day = date_of(self.day);
        let short = self.incomplete();
        if short.is_empty() {
            let games = self.games.len();
            let books: usize = self.games.iter().map(|row| row.verdict.books).sum();
            let one = if games == 1 { "" } else { "s" };
            return format!("{day}: full import, {books} books of {games} game{one}.");
        }
        let head = if self.folder {
            format!("{day}: NOT a full import")
        } else {
            format!("{day}: no dump folder, so nothing was dumped")
        };
        let (_whole, partial, missing) = self.counts();
        let mut named = Vec::new();
        for row in short.iter().take(NAMED_GAMES) {
            let total = row.verdict.expected;
            let found = row.verdict.books;
            let label = if total > 0 {
                format!("{} {found} of {total}", row.game)
            } else {
                format!("{} {found}", row.game)
            };
            named.push(label);
        }
        if short.len() > NAMED_GAMES {
            let rest = short.len() - NAMED_GAMES;
            named.push(format!("and {rest} more"));
        }
        let named = named.join(", ");
        format!("{head}: {named} ({partial} partial, {missing} missing).")
    }

    /// One line per game that is not a full import, then the night's own line.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for row in self.incomplete() {
            lines.push(row.line());
        }
        lines.push(self.summary());
        lines
    }

    /// The same facts the lines carry, as one object.
    pub fn value(&self) -> Value {
        let (whole, partial, missing) = self.counts();
        json!({
            "day": date_of(self.day).to_string(),
            "folder": self.folder,
            "complete": self.is_complete(),
            "summary": {
                "games": self.games.len(),
                "complete": whole,
                "partial": partial,
                "missing": missing,
                "line": self.summary(),
            },
            "games": self.games.iter().map(Row::value).collect::<Vec<Value>>(),
            "lines": self.lines(),
        })
    }
}

/// The targets of the newest night on disk, so a report says `magic` rather than `1`. A folder
/// whose target files are gone is named by its game ids, which the mail can still read.
fn game_names(run: &RunDir) -> BTreeMap<i64, String> {
    nights::load_targets(&run.path)
        .unwrap_or_default()
        .into_iter()
        .map(|target| (target.game_id, target.slug))
        .collect()
}

/// The name the targets give a game id, or the id itself.
fn game_name(names: &BTreeMap<i64, String>, game: i64) -> String {
    names
        .get(&game)
        .cloned()
        .unwrap_or_else(|| format!("game {game}"))
}

/// Read one night and the [`HISTORY_NIGHTS`] before it, and judge every game either of them holds a
/// book for. A game neither has a book for is not expected and says nothing: the targets name a
/// game the dump never reached as readily as one it never meant to have, and a night is judged by
/// the book the catalog actually showed, not by a list of promises.
pub fn check(root: &Path, day: Day) -> Result<Report, String> {
    let from = day - HISTORY_NIGHTS;
    let runs = nights::discover(root, Some(from), Some(day))?;
    if runs.is_empty() {
        let here = root.display();
        let first = date_of(from);
        return Err(format!(
            "{here} has no night with listing books between {first} and {}",
            date_of(day)
        ));
    }
    let folder = runs.iter().any(|run| run.day == day);
    let names = game_names(runs.last().expect("emptiness checked above"));
    let mut found: BTreeMap<i64, (usize, BTreeSet<i64>)> = BTreeMap::new();
    let mut earlier: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
    let mut lists: BTreeMap<i64, usize> = BTreeMap::new();
    let mut dump = DumpStatus::default();
    for run in &runs {
        let books = run.night_books_by_game()?;
        if run.day != day {
            for (game, (_, ids)) in books {
                earlier.entry(game).or_default().extend(ids);
            }
            continue;
        }
        dump = run.dump.clone();
        lists = run.game_expansions.clone();
        found = books;
    }
    let mut games: BTreeSet<i64> = found.keys().copied().collect();
    games.extend(earlier.keys().copied());
    let mut rows = Vec::new();
    for game in games {
        let (books, ids) = found.get(&game).cloned().unwrap_or_default();
        let history = earlier.get(&game).map(|ids| ids.len());
        let verdict = if folder {
            let night = NightBooks {
                day,
                game,
                books,
                // The check never decodes a book, so it has none that failed to decode; the dump's
                // own status still names the expansions it admitted failing.
                failed: 0,
                expansions: lists.get(&game).copied(),
                book_expansions: ids,
                dump: dump.clone(),
            };
            nights::night_verdict(&night, history)
        } else {
            let expected = history.unwrap_or(0);
            nights::missing_night(day, game, expected)
        };
        rows.push(Row {
            game: game_name(&names, game),
            verdict,
        });
    }
    rows.sort_by_key(|row| row.game.clone());
    Ok(Report {
        day,
        folder,
        games: rows,
    })
}

/// Run the check and say what it found: the lines on stdout, or the object when `--json` asked for
/// it, and the object in `--out` when a path was given. The return value is the exit code, and 2 is
/// kept for a night that could not be read at all, so a caller that acts on 1 never mistakes an
/// unreadable root for a dump that came in whole.
pub fn run(root: &Path, day: Day, json: bool, out: Option<&Path>) -> i32 {
    let report = match check(root, day) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("pokoin-cardtrader-sold: {error}");
            return 2;
        }
    };
    let text = match serde_json::to_string_pretty(&report.value()) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("pokoin-cardtrader-sold: the night report did not serialize: {error}");
            return 2;
        }
    };
    if let Some(path) = out {
        if let Err(error) = std::fs::write(path, format!("{text}\n")) {
            eprintln!("pokoin-cardtrader-sold: {}: {error}", path.display());
            return 2;
        }
    }
    if json {
        println!("{text}");
    } else {
        for line in report.lines() {
            println!("{line}");
        }
    }
    if report.is_complete() {
        0
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nights::{day_of, parse_date};
    use std::path::PathBuf;

    /// A throwaway root for one test's fixtures, under a name no other test of this file writes.
    fn root(case: &str) -> PathBuf {
        let tag = std::process::id();
        let name = format!("pokoin-sold-check-{case}-{tag}");
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("fixture root");
        path
    }

    fn day(text: &str) -> Day {
        day_of(parse_date(text).expect("fixture day"))
    }

    /// A night of empty files named like books: `<game>-<expansion>.ctb`, which is all a folder
    /// listing can tell about one.
    fn books(root: &Path, day: &str, game: i64, count: usize) {
        let dir = root.join(day).join("listing-books");
        std::fs::create_dir_all(&dir).expect("listing books");
        for expansion in 1..=count as i64 {
            let name = format!("{game}-{expansion}.ctb");
            std::fs::write(dir.join(name), b"").expect("book");
        }
    }

    /// The list the dump worked from, which is the denominator a night names for itself.
    fn list(root: &Path, day: &str, game: i64, total: usize) {
        let mut expansions = Vec::new();
        for expansion in 1..=total as i64 {
            expansions.push(json!({"id": expansion, "game_id": game}));
        }
        let body = serde_json::to_string(&expansions).expect("list json");
        let path = root.join(day).join("_expansions-all.json");
        std::fs::write(path, body).expect("expansion list");
    }

    /// So a game is named in the report rather than by its id.
    fn target(root: &Path, day: &str, database: &str, game: i64, slug: &str) {
        let body = json!({"cardtraderGameId": game, "game": slug, "schema": database});
        let path = root.join(day).join(format!("{database}-target.json"));
        std::fs::write(path, body.to_string()).expect("target");
    }

    fn row<'a>(report: &'a Report, game: &str) -> &'a Row {
        for row in &report.games {
            if row.game == game {
                return row;
            }
        }
        panic!("no {game} in {:?}", report.games);
    }

    fn verdict<'a>(report: &'a Report, game: &str) -> &'a GameVerdict {
        &row(report, game).verdict
    }

    #[test]
    fn a_full_night_says_only_its_summary_line() {
        let root = root("full");
        books(&root, "2026-12-27", 1, 20);
        books(&root, "2026-12-28", 1, 20);
        list(&root, "2026-12-28", 1, 20);
        target(&root, "2026-12-28", "pokoin_magic", 1, "magic");
        let report = check(&root, day("2026-12-28")).expect("night read");
        assert_eq!(verdict(&report, "magic").verdict, "complete");
        assert!(report.is_complete());
        assert_eq!(
            report.lines(),
            vec!["2026-12-28: full import, 20 books of 1 game."]
        );
        std::fs::remove_dir_all(&root).expect("fixture removed");
    }

    #[test]
    fn a_game_just_under_the_bar_is_partial() {
        // 94% of the book: the replay still writes the whole day at its own 90% bar, and the night
        // is not a full import. This is the line that says so.
        let root = root("under");
        books(&root, "2026-12-27", 1, 100);
        books(&root, "2026-12-28", 1, 94);
        list(&root, "2026-12-28", 1, 100);
        target(&root, "2026-12-28", "pokoin_magic", 1, "magic");
        let report = check(&root, day("2026-12-28")).expect("night read");
        let verdict = verdict(&report, "magic");
        assert_eq!(verdict.verdict, "partial");
        assert_eq!(verdict.books, 94);
        assert_eq!(verdict.expected, 100);
        assert_eq!(verdict.expectation, "this night's list");
        assert_eq!(verdict.observed, 94);
        assert_eq!(verdict.missing, 6);
        let why = "94 of 100 expansions, below 95% of it";
        let want = format!("magic: 94 books, expected 100 (this night's list), partial — {why}");
        let lines = report.lines();
        assert_eq!(lines[0], want);
        assert!(!report.is_complete());
        std::fs::remove_dir_all(&root).expect("fixture removed");
    }

    #[test]
    fn a_game_exactly_at_the_bar_is_complete() {
        let root = root("bar");
        books(&root, "2026-12-27", 1, 100);
        books(&root, "2026-12-28", 1, 95);
        list(&root, "2026-12-28", 1, 100);
        target(&root, "2026-12-28", "pokoin_magic", 1, "magic");
        let report = check(&root, day("2026-12-28")).expect("night read");
        assert_eq!(verdict(&report, "magic").verdict, "complete");
        assert!(report.is_complete());
        std::fs::remove_dir_all(&root).expect("fixture removed");
    }

    #[test]
    fn a_game_with_no_books_of_its_own_is_missing() {
        let root = root("empty");
        books(&root, "2026-12-27", 1, 20);
        books(&root, "2026-12-27", 4, 10);
        // The night's folder is there with Magic's books and nothing else: a game the night before
        // had a book for is missing tonight, measured by the book of the nights before it.
        books(&root, "2026-12-28", 1, 20);
        target(&root, "2026-12-28", "pokoin_digimon", 4, "digimon");
        let report = check(&root, day("2026-12-28")).expect("night read");
        let verdict = verdict(&report, "digimon");
        assert_eq!(verdict.verdict, "missing");
        assert_eq!(verdict.books, 0);
        assert_eq!(verdict.expected, 10);
        assert_eq!(verdict.expectation, "earlier nights");
        assert_eq!(verdict.why.as_deref(), Some("no book for this game"));
        let lines = report.lines();
        let head = "digimon: 0 books, expected 10 (earlier nights), missing";
        assert!(lines[0].starts_with(head), "{}", lines[0]);
        assert!(lines[0].ends_with("no book for this game"), "{}", lines[0]);
        assert!(!report.is_complete());
        std::fs::remove_dir_all(&root).expect("fixture removed");
    }

    #[test]
    fn a_night_with_no_folder_is_missing_for_every_game_it_owed() {
        let root = root("nofolder");
        books(&root, "2026-12-26", 1, 20);
        books(&root, "2026-12-27", 4, 10);
        // 10 December again: no folder at all, and every game the earlier nights had a book for is
        // missing because of it.
        let report = check(&root, day("2026-12-28")).expect("night read");
        assert!(!report.folder);
        assert_eq!(report.games.len(), 2);
        assert!(report
            .games
            .iter()
            .all(|row| row.verdict.verdict == "missing"));
        let summary = report.summary();
        assert!(
            summary.starts_with("2026-12-28: no dump folder"),
            "{summary}"
        );
        assert!(summary.contains("game 1 0 of 20"), "{summary}");
        assert!(summary.contains("game 4 0 of 10"), "{summary}");
        assert!(summary.ends_with("(0 partial, 2 missing)."), "{summary}");
        std::fs::remove_dir_all(&root).expect("fixture removed");
    }

    #[test]
    fn a_game_new_to_the_night_is_judged_on_its_own_folder() {
        let root = root("new");
        // A game with no earlier book has nothing to be measured against, so its night is whole
        // unless its own folder says otherwise.
        books(&root, "2026-12-28", 1, 20);
        books(&root, "2026-12-28", 4, 8);
        let report = check(&root, day("2026-12-28")).expect("night read");
        assert_eq!(report.games.len(), 2);
        assert_eq!(verdict(&report, "game 1").expectation, "nothing");
        assert!(report.is_complete(), "{:?}", report.lines());
        // The night after, the folder names 20 expansions for it: 8 of them is a partial night
        // however its own history read.
        books(&root, "2026-12-29", 4, 8);
        list(&root, "2026-12-29", 4, 20);
        let report = check(&root, day("2026-12-29")).expect("night read");
        let verdict = verdict(&report, "game 4");
        assert_eq!(verdict.verdict, "partial");
        assert_eq!(verdict.expectation, "this night's list");
        std::fs::remove_dir_all(&root).expect("fixture removed");
    }

    #[test]
    fn a_status_file_can_call_a_book_short() {
        let root = root("status");
        books(&root, "2026-12-28", 1, 10);
        // No expansion list and no earlier night, so only the file the dump left itself can say
        // what the run was meant to write. It finished, and it wrote a quarter of the book.
        let done = "2026-12-28T05:00:00Z";
        let status = json!({"completed": 10, "totalExpansions": 40, "finishedAt": done});
        let path = root.join("2026-12-28/listing-dump-status.json");
        std::fs::write(path, status.to_string()).expect("status");
        let report = check(&root, day("2026-12-28")).expect("night read");
        let verdict = verdict(&report, "game 1");
        assert_eq!(verdict.verdict, "partial");
        assert_eq!(verdict.expectation, "nothing");
        assert_eq!(verdict.expected, 0);
        let why = "the dump ended after 10 of 40 expansions";
        assert_eq!(verdict.why.as_deref(), Some(why));
        std::fs::remove_dir_all(&root).expect("fixture removed");
    }

    #[test]
    fn the_json_report_carries_the_same_facts_as_the_lines() {
        let root = root("json");
        books(&root, "2026-12-27", 1, 100);
        books(&root, "2026-12-28", 1, 40);
        list(&root, "2026-12-28", 1, 100);
        target(&root, "2026-12-28", "pokoin_magic", 1, "magic");
        let report = check(&root, day("2026-12-28")).expect("night read");
        let value = report.value();
        assert_eq!(value["day"], json!("2026-12-28"));
        assert_eq!(value["folder"], json!(true));
        assert_eq!(value["complete"], json!(false));
        assert_eq!(value["summary"]["games"], json!(1));
        assert_eq!(value["summary"]["partial"], json!(1));
        assert_eq!(value["summary"]["line"], json!(report.summary()));
        assert_eq!(value["lines"], json!(report.lines()));
        let games = value["games"].as_array().expect("games array");
        assert_eq!(games.len(), 1);
        assert_eq!(games[0]["game"], json!("magic"));
        assert_eq!(games[0]["gameId"], json!(1));
        assert_eq!(games[0]["verdict"], json!("partial"));
        assert_eq!(games[0]["books"], json!(40));
        assert_eq!(games[0]["expected"], json!(100));
        assert_eq!(games[0]["missing"], json!(60));
        let short = "40 of 100 expansions, below 95% of it";
        assert_eq!(games[0]["why"], json!(short));
        std::fs::remove_dir_all(&root).expect("fixture removed");
    }

    #[test]
    fn the_exit_code_says_whether_the_night_was_whole() {
        let root = root("codes");
        let out = root.join("dump-check.json");
        books(&root, "2026-12-27", 1, 40);
        books(&root, "2026-12-28", 1, 40);
        assert_eq!(run(&root, day("2026-12-28"), false, Some(&out)), 0);
        let written = std::fs::read_to_string(&out).expect("report written");
        assert!(written.contains("\"verdict\": \"complete\""), "{written}");
        // A third of the book the night before had: partial, and the file says the same.
        let books_dir = root.join("2026-12-28/listing-books");
        std::fs::remove_dir_all(&books_dir).expect("books gone");
        books(&root, "2026-12-28", 1, 20);
        assert_eq!(run(&root, day("2026-12-28"), true, Some(&out)), 1);
        let written = std::fs::read_to_string(&out).expect("report written");
        let read: Value = serde_json::from_str(&written).expect("written json");
        assert_eq!(read["summary"]["partial"], json!(1));
        assert_eq!(read["summary"]["missing"], json!(0));
        assert_eq!(read["complete"], json!(false));
        // A night with no folder of its own is a verdict, not a healthy dump.
        assert_eq!(run(&root, day("2026-12-29"), false, None), 1);
        // A root with no night in range, and a path that cannot be written, are the check's 2.
        assert_eq!(run(&root, day("2026-01-01"), false, None), 2);
        let deep = root.join("gone/deeper/dump-check.json");
        assert_eq!(run(&root, day("2026-12-28"), false, Some(&deep)), 2);
        assert!(!deep.exists(), "{} written", deep.display());
        std::fs::remove_dir_all(&root).expect("fixture removed");
    }
}
