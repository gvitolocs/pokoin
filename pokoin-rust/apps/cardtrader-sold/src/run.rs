//! One pass: replay the recent nights of every game's books and store the
//! sold graph of the days that can no longer change much.
//!
//! Replay starts `REPLAY_NIGHTS` nights back from a cold book, so the first
//! `WARMUP_NIGHTS` nights only build state (a listing seen on the first night
//! looks brand new, and 101 keeps listings under three days old out of sales).
//! Rows are written for `[from + WARMUP_NIGHTS, to]`; older days keep what an
//! earlier run wrote, and `--write-from` / `--write-to` move the two ends of that range
//! without shortening the replay. 093's three complete absences mean the newest days fill
//! in over the next two nights, exactly as on the Pokémon graph.
//!
//! `--check-night YYYY-MM-DD` asks a different question of one night and writes nothing: was the
//! dump a full import for every game it expects (`crate::check`). The nightly runner asks it before
//! it prices anything.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::{json, Value};

use crate::check;
use crate::db;
use crate::engine::{Day, Engine, Night};
use crate::listing::{Listing, Raw, Rules, Shaper};
use crate::nights::{self, date_of, day_of, parse_date, Game, RunDir};
use crate::sold::{sold_rows_guarded, SoldRow};

pub const REPLAY_NIGHTS: Day = 16;
pub const WARMUP_NIGHTS: Day = 4;
const DEFAULT_ROOT_SUFFIX: &str = "data/pokoin-catalog-refresh/daily";

const USAGE: &str =
    "usage: pokoin-cardtrader-sold [--root DIR] [--game SLUG,...] [--from YYYY-MM-DD] \
[--to YYYY-MM-DD] [--write-from YYYY-MM-DD] [--write-to YYYY-MM-DD] [--dry-run] [--compare] \
[--sample BLUEPRINT_ID] [--check-night YYYY-MM-DD] [--json] [--out FILE]";

#[derive(Default)]
struct Args {
    root: Option<PathBuf>,
    games: Vec<String>,
    from: Option<Day>,
    to: Option<Day>,
    write_from: Option<Day>,
    write_to: Option<Day>,
    dry_run: bool,
    compare: bool,
    sample: Option<i64>,
    /// Read-only: judge one night of the dump as a full import or not, and say nothing else.
    check_night: Option<Day>,
    json: bool,
    out: Option<PathBuf>,
}

impl Args {
    fn parse() -> Result<Self, String> {
        let mut args = Self::default();
        let mut rest = std::env::args().skip(1);
        while let Some(arg) = rest.next() {
            let (name, inline) = match arg.split_once('=') {
                Some((name, value)) => (name.to_string(), Some(value.to_string())),
                None => (arg.clone(), None),
            };
            let mut value = |name: &str| -> Result<String, String> {
                inline
                    .clone()
                    .or_else(|| rest.next())
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| format!("{name} needs a value"))
            };
            match name.as_str() {
                "--dry-run" => args.dry_run = true,
                "--compare" => args.compare = true,
                "--root" => args.root = Some(PathBuf::from(value("--root")?)),
                "--game" => args.games.extend(
                    value("--game")?
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                ),
                "--from" => args.from = Some(day_of(parse_date(&value("--from")?)?)),
                "--to" => args.to = Some(day_of(parse_date(&value("--to")?)?)),
                "--write-from" => {
                    args.write_from = Some(day_of(parse_date(&value("--write-from")?)?))
                }
                "--write-to" => args.write_to = Some(day_of(parse_date(&value("--write-to")?)?)),
                "--sample" => {
                    args.sample = Some(
                        value("--sample")?
                            .parse()
                            .map_err(|_| "--sample needs a blueprint id".to_string())?,
                    )
                }
                "--check-night" => {
                    args.check_night = Some(day_of(parse_date(&value("--check-night")?)?))
                }
                "--json" => args.json = true,
                "--out" => args.out = Some(PathBuf::from(value("--out")?)),
                "--help" | "-h" => return Err(USAGE.into()),
                _ => return Err(format!("unknown argument {arg}\n{USAGE}")),
            }
        }
        Ok(args)
    }
}

/// The first removed day the roll may write: `WARMUP_NIGHTS` after the replay starts,
/// because the nights before it only build the book. An explicit `--write-from` earlier
/// than that is raised to it — rewriting a day the replay cannot see would delete it and
/// write nothing back.
fn write_window(replayed: Day, to: Day, requested: Option<Day>) -> Day {
    requested
        .unwrap_or(replayed + WARMUP_NIGHTS)
        .max(replayed + WARMUP_NIGHTS)
        .min(to)
}

/// The days one pass may write, `from` after `to` when it may write none of them.
type WriteRange = (Day, Day);

/// The days one pass may write: `[write_window, min(last night, --write-to)]`. The upper bound
/// cuts the WRITE only — the delete, the insert, the ownership claim and the `--compare` numbers
/// — while the replay still runs to the newest night, because a sale of the last writable day is
/// confirmed by the absences of the nights after it. An empty range, `from` past `to`, is a run
/// that writes nothing: `--write-to` below the first writable day asks for days the replay cannot
/// judge, and the nights around them are not evidence for them.
fn write_span(
    replayed: Day,
    to: Day,
    requested_from: Option<Day>,
    requested_to: Option<Day>,
) -> WriteRange {
    (
        write_window(replayed, to, requested_from),
        requested_to.unwrap_or(to).min(to),
    )
}

/// The `writing …` field of the run's first line: the span the pass may write, and when the bound
/// leaves it empty, the reason it writes nothing. One field, not a line of its own too: a run that
/// may write no day says so once.
fn writing_field(write: WriteRange, last: Day) -> String {
    let (from, to) = write;
    if from > to {
        format!(
            "nothing (--write-to {} is before the first writable day {})",
            date_of(to),
            date_of(from)
        )
    } else if to == last {
        format!("from {}", date_of(from))
    } else {
        format!("{}..{}", date_of(from), date_of(to))
    }
}

pub async fn run() -> Result<i32, String> {
    // A check asked for by name owes the exit code `crate::check` documents: 2 for a command line
    // it could not read, where a bad roll of the graph keeps the app's own 1.
    let checking =
        std::env::args().any(|arg| arg == "--check-night" || arg.starts_with("--check-night="));
    let args = match Args::parse() {
        Ok(args) => args,
        Err(error) if checking => {
            eprintln!("pokoin-cardtrader-sold: {error}");
            return Ok(2);
        }
        Err(error) => return Err(error),
    };
    if let Some(day) = args.check_night {
        let root = args.root.clone().unwrap_or_else(default_root);
        return Ok(check::run(&root, day, args.json, args.out.as_deref()));
    }
    let root = args.root.clone().unwrap_or_else(default_root);
    let to = match args.to.or_else(run_root_day) {
        Some(day) => day,
        None => nights::discover(&root, None, None)?
            .last()
            .map(|run| run.day)
            .ok_or("no run folders with listing books")?,
    };
    let from = args.from.unwrap_or(to - (REPLAY_NIGHTS - 1));
    let runs = nights::discover(&root, Some(from), Some(to))?;
    let Some(latest) = runs.last() else {
        return Err("no run folders in range".into());
    };
    // The replay reaches the nights on disk, which a deep --from may not cover: the
    // written window follows them so a pass never deletes days it could not measure.
    let replayed = runs[0].day;
    let write = write_span(replayed, to, args.write_from, args.write_to);
    let (write_from, write_to) = write;
    let writable = write_from <= write_to;
    let mut games = nights::load_targets(&latest.path)?;
    if !args.games.is_empty() {
        games.retain(|game| {
            args.games
                .iter()
                .any(|slug| *slug == game.slug || *slug == game.game_id.to_string())
        });
        if games.is_empty() {
            return Err(format!("no target for {}", args.games.join(",")));
        }
    }
    let rate = std::env::var("PKN_CHECKOUT_USDT_PRICE")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.005);
    // A write needs the database; a dry run reads it for the before/after report when the
    // credentials are there and measures offline when they are not.
    let login = match (credentials(), pg_port()) {
        (Ok(creds), Ok(port)) => Some((creds, port)),
        _ if args.dry_run => None,
        (Err(error), _) | (_, Err(error)) => return Err(error),
    };

    eprintln!(
        "pokoin-cardtrader-sold: {} nights on disk {}..{}, requested --from {}, writing {}{} (per database: {}",
        runs.len(),
        date_of(runs[0].day),
        date_of(runs[runs.len() - 1].day),
        date_of(from),
        writing_field(write, to),
        if args.dry_run { " (dry run)" } else { "" },
        if args.dry_run { "nothing written" } else { "days below it stay as an earlier run left them" }
    );
    let started = now_iso();
    let mut reports = Vec::new();
    let mut failed = false;
    for game in &games {
        let report = run_game(game, &runs, write, to, rate, &args, login.as_ref()).await;
        if report.get("error").is_some_and(|value| !value.is_null()) {
            failed = true;
        }
        // A night with no book for this game is not a pass that went well: nothing was priced for
        // it. `error` is a broken run, and this is a missing one, so the status says which.
        let verdict = report["newestNight"]["verdict"].as_str().unwrap_or("");
        if verdict == "missing" {
            failed = true;
        }
        println!("{}", report);
        reports.push(report);
    }
    let status = json!({
        "startedAt": started,
        "finishedAt": now_iso(),
        "dryRun": args.dry_run,
        "from": date_of(from).to_string(),
        "to": date_of(to).to_string(),
        "writeFrom": writable.then(|| date_of(write_from).to_string()),
        "writeTo": writable.then(|| date_of(write_to).to_string()),
        "nights": runs.len(),
        "games": reports,
    });
    let name = if args.dry_run {
        "sold-dry-status.json"
    } else {
        "sold-status.json"
    };
    let _ = std::fs::write(
        latest.path.join(name),
        serde_json::to_string_pretty(&status).unwrap_or_default(),
    );
    Ok(if failed { 1 } else { 0 })
}

type Login = ((String, String), u16);

/// One game's pass: replay every night in `runs`, then write only the days of `write`
/// (`write_span`'s empty range writes nothing and opens no transaction). `to` is the last night
/// the replay reaches, which `--write-to` may put behind the write bound: the nights after it are
/// what confirms a sale of the last day it may write.
async fn run_game(
    game: &Game,
    runs: &[RunDir],
    write: WriteRange,
    to: Day,
    rate: f64,
    args: &Args,
    login: Option<&Login>,
) -> Value {
    let started = Instant::now();
    let (write_from, write_to) = write;
    let writable = write_from <= write_to;
    let mut report = json!({"game": game.slug, "gameId": game.game_id, "database": game.database, "error": null});
    let mut nationality = HashMap::new();
    // Pokémon's sold graph used to belong to the Oracle SQL rebuild. This engine may write
    // it only where migration 153's ownership ledger exists, because that ledger is what
    // stops `refresh_cardtrader_sold_daily` from rebuilding a day this job priced: without
    // it two writers would overwrite each other every night. The refusal is per database,
    // so the other games and a measuring --dry-run are unaffected, and a pass whose write
    // range is empty is unaffected too: it claims no day, so it has nothing to fight over.
    let mut claims_days = false;
    if game.is_pokemon() && writable {
        let Some(((user, password), port)) = login else {
            report["error"] =
                json!("Pokémon needs the database login: its nationality and its ownership ledger are both there");
            return report;
        };
        match db::connect(&game.database, user, password, *port, true).await {
            Ok(pool) => {
                match db::pokemon_nationality(&pool).await {
                    Ok(map) => nationality = map,
                    Err(error) => report["error"] = json!(format!("nationality: {error}")),
                }
                match db::has_owner_ledger(&pool).await {
                    Ok(ledger) => claims_days = ledger,
                    Err(error) => report["error"] = json!(format!("ownership ledger: {error}")),
                }
            }
            Err(error) => report["error"] = json!(error),
        }
        if !report["error"].is_null() {
            return report;
        }
        if claims_days && !args.dry_run {
            eprintln!(
                "pokoin-cardtrader-sold: {}: the Oracle rebuild defers to the days this job claims in cardtrader_sold_daily_owner",
                game.slug
            );
        }
        if !claims_days {
            report["pokemonOwnerLedger"] = json!(false);
            if !args.dry_run {
                report["error"] = json!(
                    "scripts/sql/153_cardtrader_sold_engine_ownership.sql is not applied in {}: the Oracle job still writes this graph, and two writers would fight over the same days"
                        .to_string()
                );
                return report;
            }
            eprintln!(
                "pokoin-cardtrader-sold: {}: dry run only, migration 153 is not applied so the Oracle job keeps the graph",
                game.slug
            );
        }
    }
    let mut shaper = Shaper::new(rate, nationality);
    let mut engine = Engine::default();
    // The sold row's `reverse` column is a reverse holo here and any foil facet
    // elsewhere: the other games' stored rows and their readers agree on that today.
    engine.pokemon = game.is_pokemon();
    let mut night_reports = Vec::new();
    // One row per night of this game's book, the evidence the completeness rule reads.
    let mut evidence: Vec<nights::NightBooks> = Vec::new();
    // The blueprints each night may rewrite, for as long as it can still turn out partial (see
    // the decode loop). A partial night's write replaces exactly these rows.
    let mut observed: BTreeMap<Day, BTreeSet<i64>> = BTreeMap::new();
    // The expansions each night fed the engine, so its folder can be asked for their blueprint
    // lists afterwards (`widen_scopes`).
    let mut seen: BTreeMap<Day, BTreeSet<i64>> = BTreeMap::new();
    for run in runs {
        let night_started = Instant::now();
        let night = Night::new(run.day);
        let before = engine.counts.clone();
        let books = match observe_night(
            run,
            game.game_id,
            night,
            &mut engine,
            &mut shaper,
            &mut observed,
            &mut seen,
        ) {
            Ok(night) => night,
            Err(error) => {
                report["error"] = json!(error);
                return report;
            }
        };
        let (read, failed, decode_seconds, engine_seconds) = books;
        let finalize_started = Instant::now();
        engine.finalize(night);
        let finalize_seconds = finalize_started.elapsed().as_secs_f64();
        let after = &engine.counts;
        evidence.push(nights::NightBooks {
            day: run.day,
            game: game.game_id,
            books: read,
            failed,
            expansions: run.game_expansions.get(&game.game_id).copied(),
            book_expansions: run.game_book_expansions(game.game_id),
            dump: run.dump.clone(),
        });
        night_reports.push(json!({
            "day": date_of(run.day).to_string(),
            "books": read,
            "booksFailed": failed,
            "listings": after.listings - before.listings,
            "drips": after.drips - before.drips,
            "inferred": after.inferred - before.inferred,
            "rotated": after.rotated - before.rotated,
            "young": after.young - before.young,
            "cutover": after.cutover - before.cutover,
            "confirmed": after.confirmed - before.confirmed,
            "retracted": after.retracted - before.retracted,
            "suspiciousBlueprints": after.suspicious_blueprints - before.suspicious_blueprints,
            "vacationRows": after.vacation_rows - before.vacation_rows,
            "withdrawnRows": after.withdrawn_rows - before.withdrawn_rows,
            "seconds": round(night_started.elapsed().as_secs_f64()),
            "decodeSeconds": round(decode_seconds),
            "engineSeconds": round(engine_seconds),
            "finalizeSeconds": round(finalize_seconds),
        }));
        eprintln!(
            "pokoin-cardtrader-sold: {} {} books {read} listings {} ({:.1}s: decode {decode_seconds:.1}s, engine {engine_seconds:.1}s, finalize {finalize_seconds:.1}s)",
            game.slug,
            date_of(run.day),
            after.listings - before.listings,
            night_started.elapsed().as_secs_f64()
        );
    }
    // What this pass can say about each night: the ones whose book covers the game's own
    // expansions, from the first of them it can judge. `write_window` starts the roll
    // WARMUP_NIGHTS after the replay, because the nights before it only build the book:
    // a listing first seen on the opening night looks brand new, 101 keeps a listing
    // under three days old out of sales, and 093 needs three complete absences before a
    // vanished stack counts. A night whose book covers part of the catalog is not thrown
    // away with that part: it is written, scoped to the blueprints it saw, so the day's other
    // rows keep what an earlier complete night left on them.
    let booked: Vec<Day> = nights::complete_nights(&evidence).into_iter().collect();
    let partial: BTreeSet<Day> = evidence
        .iter()
        .filter(|night| !booked.contains(&night.day))
        .map(|night| night.day)
        .collect();
    // A partial night is answerable for the whole of every expansion it observed, not only for
    // the blueprints its book happened to list, so its scope widens before the plan is built.
    widen_scopes(&mut observed, &seen, &partial, runs);
    let partial_rows = nights::partial_nights(&evidence);
    report["bookReference"] = json!(nights::book_reference(&evidence));
    report["partialNights"] = json!(partial_rows);
    for row in &partial_rows {
        eprintln!(
            "pokoin-cardtrader-sold: {} {} is a partial night: {} of {} expansions, {} — only the blueprints of its observed expansions are rewritten",
            game.slug,
            row["day"].as_str().unwrap_or(""),
            row["books"].as_i64().unwrap_or(0),
            row["expansions"]
                .as_i64()
                .map(|total| total.to_string())
                .unwrap_or_else(|| "?".to_string()),
            row["why"].as_str().unwrap_or(""),
        );
    }
    // The night this pass priced last, judged by the bar a full import is held to (the check's
    // own) rather than by the looser one that scoped its write: a pass that brought the whole
    // catalog and a pass that brought a third of it are not the same night, and `error` says
    // nothing about either. A night with no folder of its own is missing by itself: `discover`
    // only walks the folders that are there, so the newest row would be an older night's.
    let history = nights::book_reference(&evidence).map(|books| books as usize);
    let newest = match evidence.last() {
        Some(night) if night.day == to => nights::night_verdict(night, history),
        Some(night) => nights::missing_night(to, game.game_id, night.books),
        None => nights::missing_night(to, game.game_id, history.unwrap_or(0)),
    };
    report["newestNight"] = newest.value();
    if newest.verdict == "missing" {
        let day = date_of(to);
        eprintln!(
            "pokoin-cardtrader-sold: {} had no book for {}; the day was not priced",
            game.slug, day
        );
    }
    // Every per-night row says what the pass made of that night, and a partial one how far
    // the book went.
    stamp_verdicts(
        &mut night_reports,
        &evidence,
        &booked.iter().copied().collect(),
    );
    let mut judge_from = write_from;
    let plan = write_plan(&booked, &observed, write_from, write_to);
    let scoped = plan
        .iter()
        .filter(|(_, scope)| scope.blueprints().is_some())
        .count();
    let rewrite: Vec<Day> = plan.keys().copied().collect();
    let gaps = gap_days(&plan, &partial, write_from, write_to);
    if let Some(first) = rewrite.first() {
        judge_from = *first;
    }
    let untouched = match login {
        Some(((user, password), port)) => {
            match db::connect(&game.database, user, password, *port, true).await {
                Ok(pool) => match db::stored_span(&pool, write_from, write_to).await {
                    Ok(value) => Some(value),
                    Err(error) => {
                        report["error"] = json!(db::redact(&error.to_string(), password));
                        return report;
                    }
                },
                Err(error) => {
                    report["error"] = json!(db::redact(&error, password));
                    return report;
                }
            }
        }
        None => None,
    };
    eprintln!(
        "pokoin-cardtrader-sold: {}: books {}..{} on {} nights, first night it can judge is {} (the {} before it build the book), rewriting {} nights {} ({} whole, {} scoped){}",
        game.slug,
        booked.first().map_or_else(|| "-".to_string(), |day| date_of(*day).to_string()),
        booked.last().map_or_else(|| "-".to_string(), |day| date_of(*day).to_string()),
        booked.len(),
        date_of(judge_from),
        judge_from - booked.first().copied().unwrap_or(judge_from),
        rewrite.len(),
        if rewrite.is_empty() {
            // A bounded-empty pass says so on the run's own first line, once; this field names
            // the nights the plan holds, and an empty plan holds no range to name.
            if writable {
                "nothing".to_string()
            } else {
                "-".to_string()
            }
        } else {
            format!(
                "{}..{}",
                date_of(rewrite[0]),
                date_of(rewrite[rewrite.len() - 1])
            )
        },
        rewrite.len() - scoped,
        scoped,
        if write_to == to || !writable {
            String::new()
        } else {
            format!(
                ", --write-to {} is the bound: {} nights after it are not written",
                date_of(write_to),
                to - write_to
            )
        },
    );
    if !gaps.is_empty() {
        eprintln!(
            "pokoin-cardtrader-sold: {} leaves {} nights in the window untouched, no book: {}",
            game.slug,
            gaps.len(),
            gaps.iter()
                .map(|day| date_of(*day).to_string())
                .collect::<Vec<_>>()
                .join(",")
        );
    }
    if let Some(span) = &untouched {
        eprintln!(
            "pokoin-cardtrader-sold: {} stored days older than {} stay as an earlier run left them: {} rows over {} days {}..{} ({} rows inside the window, replaced where the plan reaches)",
            game.slug,
            date_of(write_from),
            span["olderRows"].as_i64().unwrap_or(0),
            span["olderDays"].as_i64().unwrap_or(0),
            span["olderFirst"].as_str().unwrap_or("-"),
            span["olderLast"].as_str().unwrap_or("-"),
            span["windowRows"].as_i64().unwrap_or(0),
        );
        report["storedSpan"] = span.clone();
    }
    report["bookFirst"] = json!(booked.first().map(|day| date_of(*day).to_string()));
    report["bookLast"] = json!(booked.last().map(|day| date_of(*day).to_string()));
    report["bookNights"] = json!(booked.len());
    report["judgeFrom"] = json!(date_of(judge_from).to_string());
    // The days this pass may write, as they came out of `--write-from` and `--write-to`: null,
    // with a null `writeRange`, when the bound is below the first writable day, which writes
    // nothing at all.
    report["writeFrom"] = json!(writable.then(|| date_of(write_from).to_string()));
    report["writeTo"] = json!(writable.then(|| date_of(write_to).to_string()));
    report["writeRange"] = json!(writable.then(|| json!({
        "from": date_of(write_from).to_string(),
        "to": date_of(write_to).to_string(),
    })));
    report["rewriteNights"] = json!(rewrite.len());
    report["rewriteWholeNights"] = json!(rewrite.len() - scoped);
    report["rewriteScopedNights"] = json!(scoped);
    report["rewriteScopedBlueprints"] = json!(plan
        .values()
        .map(|scope| scope.blueprints().map_or(0, BTreeSet::len))
        .sum::<usize>());
    // `rewriteGaps` is what it always named: window nights this game has no book for at all,
    // so nothing here prices them and their stored rows stay. It is not the list of partial
    // nights — those are in `partialNights`, each with its verdict, and the write replaces the
    // blueprints they did observe.
    report["rewriteGaps"] = json!(gaps
        .iter()
        .map(|day| date_of(*day).to_string())
        .collect::<Vec<_>>());
    // `partialNights` (day, book count, denominator, reason, observed, missing) is set above,
    // before the write.
    // What the per-night reference of the cap costs the process: one (night, facet, price)
    // record per facet per night it lost a sale, kept for the whole replay.
    let floor_count = engine.floors().len();
    let floor_bytes = std::mem::size_of_val(engine.floors());
    eprintln!(
        "pokoin-cardtrader-sold: {} keeps {} night floors ({} bytes each, about {:.1} MiB)",
        game.slug,
        floor_count,
        std::mem::size_of::<crate::sold::NightFloor>(),
        floor_bytes as f64 / 1_048_576.0,
    );
    report["nightFloors"] = json!(floor_count);
    report["nightFloorBytes"] = json!(floor_bytes);
    let (rows, skipped, drops) = sold_rows_guarded(&engine, &shaper.strings, write_from, write_to);
    let mut per_day: BTreeMap<String, (u64, i64)> = BTreeMap::new();
    for row in &rows {
        let entry = per_day.entry(date_of(row.key.day).to_string()).or_default();
        entry.0 += 1;
        entry.1 += row.sold_qty;
    }
    // One line per night: a pulled overpriced ask is not a sale, and the days that
    // lost rows to that guard say so.
    for (day, skipped_rows) in &skipped {
        eprintln!(
            "pokoin-cardtrader-sold: {} {} outlier guard skipped {} sale rows",
            game.slug,
            date_of(*day),
            skipped_rows
        );
    }
    // And one per rule: a removal that never became a sale row at all, which is what
    // a row-count difference against the stored table is made of. The engine is not the
    // only writer, so this names the reason without changing the row set.
    report["saleDrops"] = json!(drops
        .iter()
        .map(|(drop, count)| json!({"reason": drop.name(), "episodes": count}))
        .collect::<Vec<_>>());
    if !drops.is_empty() {
        eprintln!(
            "pokoin-cardtrader-sold: {} removals in the window never became a sale row: {}",
            game.slug,
            drops
                .iter()
                .map(|(drop, count)| format!("{}={}", drop.name(), count))
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    report["nights"] = json!(night_reports);
    report["liveListings"] = json!(engine.books.values().map(|book| book.len()).sum::<usize>());
    report["episodes"] = json!(engine.episodes.len());
    report["soldRows"] = json!(rows.len());
    // How much of the capped series came from a book of its own night rather than the
    // guard: the nights the replay could measure, versus the nights it could not.
    report["pricedFromBook"] = json!(rows
        .iter()
        .filter(|row| booked.contains(&row.key.day))
        .count());
    report["outlierSkipped"] = json!(skipped.values().sum::<usize>());
    report["soldBlueprints"] = json!(rows
        .iter()
        .map(|row| row.key.blueprint)
        .collect::<std::collections::HashSet<_>>()
        .len());
    report["soldByDay"] = json!(per_day
        .iter()
        .map(|(day, (rows, qty))| json!({"day": day, "rows": rows, "soldQty": qty}))
        .collect::<Vec<_>>());
    if let Some(blueprint) = args.sample {
        report["sample"] = sample(&engine, &shaper, &rows, blueprint);
    }

    if let Some(login) = login {
        let ((user, password), port) = login;
        // A dry run reports what a rewrite would change, which is the same measure the
        // parity check prints: a measuring pass that says nothing is a measuring pass
        // nobody can review.
        if args.compare || args.dry_run {
            match compare(game, &rows, &plan, &partial, write_from, write_to, login).await {
                Ok(value) => {
                    report["compare"] = value.clone();
                    eprintln!(
                        "pokoin-cardtrader-sold: {} rows {} -> {}, {} sale rows change price, sum of the change {} PKN",
                        game.slug,
                        value["rowsBefore"].as_i64().unwrap_or(0),
                        value["rowsAfter"].as_i64().unwrap_or(0),
                        value["changedRows"].as_i64().unwrap_or(0),
                        value["medianSumChange"].as_f64().unwrap_or(0.0),
                    );
                    for change in value["largestChanges"].as_array().into_iter().flatten() {
                        eprintln!(
                            "pokoin-cardtrader-sold:   {} blueprint {} {}: {} -> {} PKN",
                            change["day"].as_str().unwrap_or("-"),
                            change["blueprint"].as_i64().unwrap_or(0),
                            change["facet"].as_str().unwrap_or("-"),
                            change["from"].as_f64().unwrap_or(0.0),
                            change["to"].as_f64().unwrap_or(0.0),
                        );
                    }
                    print_key_diff(&game.slug, &value);
                }
                Err(error) => report["error"] = json!(error),
            }
        }
        if !args.dry_run {
            // Exactly what the plan replaces: a whole day for a complete night, the observed
            // blueprints of the day for a partial one. The insert covers the same rows the
            // delete does, and so does the ownership claim — all three take their days from the
            // plan, so a day past `--write-to` is deleted by nothing, written by nothing and
            // claimed by nothing: the Oracle job keeps whatever it stored there.
            let mine = write_batch(&plan, &rows);
            // What the rewrite leaves as an earlier run left it, split by why: on a partial
            // night, a blueprint whose expansion that night did not observe; a gap, a night
            // the folder never had a book for.
            report["partialRows"] = json!(rows
                .iter()
                .filter(|row| {
                    partial.contains(&row.key.day)
                        && in_scope(&plan, row.key.day, row.key.blueprint)
                })
                .count());
            report["partialLeftAlone"] = json!(rows
                .iter()
                .filter(|row| {
                    partial.contains(&row.key.day)
                        && !in_scope(&plan, row.key.day, row.key.blueprint)
                })
                .count());
            report["unbookedRows"] = json!(rows.len() - mine.as_ref().map_or(0, Vec::len));
            match mine {
                // Nothing for the transaction to do: an empty plan deletes no day, inserts no
                // row and claims no night, and opening one anyway takes the advisory lock
                // migration 153 guards on for a round trip that changes nothing.
                None => report["written"] = json!(0),
                Some(mine) => {
                    let written =
                        match db::connect(&game.database, user, password, *port, false).await {
                            Ok(pool) => db::write_rows(&pool, &plan, &mine)
                                .await
                                .map_err(|error| db::redact(&error.to_string(), password)),
                            Err(error) => Err(error),
                        };
                    match written {
                        Ok(count) => report["written"] = json!(count),
                        Err(error) => report["error"] = json!(error),
                    }
                }
            }
        }
    }
    report["seconds"] = json!(round(started.elapsed().as_secs_f64()));
    report
}

fn sample(engine: &Engine, shaper: &Shaper, rows: &[SoldRow], blueprint: i64) -> Value {
    let strings = &shaper.strings;
    let episodes: Vec<Value> = engine
        .episodes
        .iter()
        .filter(|episode| episode.listing.blueprint == blueprint)
        .map(|episode| {
            json!({
                "listing": episode.listing.id,
                "seller": strings.get(episode.listing.seller_name),
                "removed": date_of(episode.removed_day).to_string(),
                "firstSeen": date_of(episode.first_seen).to_string(),
                "reason": episode.reason.name(),
                "status": format!("{:?}", episode.status),
                "qty": episode.listing.quantity,
                "pkn": episode.listing.price_pkn,
                "condition": strings.get(episode.listing.condition),
                "language": strings.get(episode.listing.sold_language),
                "foil": strings.get(episode.listing.foil),
                "observed": episode.observed,
            })
        })
        .collect();
    let live = engine.books.get(&blueprint).map_or(0, |book| book.len());
    let sold: Vec<Value> = rows
        .iter()
        .filter(|row| row.key.blueprint == blueprint)
        .map(|row| {
            json!({"day": date_of(row.key.day).to_string(), "condition": row.key.condition, "language": row.key.language,
                "reverse": row.key.reverse, "medianPkn": row.median_pkn, "soldQty": row.sold_qty, "listings": row.listings})
        })
        .collect();
    json!({"blueprint": blueprint, "liveListings": live, "episodes": episodes, "soldRows": sold})
}

/// One night of one game's books: decode them, shape them, hand them to the engine, and
/// remember what the night observed. Split out of `run_game` so a test can build real night
/// folders and read back the scope the write takes. The return is `(books that decoded, books
/// that did not, seconds decoding, seconds in the engine)`.
fn observe_night(
    run: &RunDir,
    game_id: i64,
    night: Night,
    engine: &mut Engine,
    shaper: &mut Shaper,
    observed: &mut BTreeMap<Day, BTreeSet<i64>>,
    seen: &mut BTreeMap<Day, BTreeSet<i64>>,
) -> Result<(usize, usize, f64, f64), String> {
    let sellers = ctbook::Sellers::load(&run.books_dir().join(ctbook::SELLERS_FILE)).ok();
    let books = run.game_books(game_id)?;
    let known = run.game_expansions.get(&game_id).copied();
    let (mut read, mut failed) = (0usize, 0usize);
    let (mut decode_seconds, mut engine_seconds) = (0f64, 0f64);
    // Books decode and shape in parallel (brotli + JSON is most of the time);
    // the engine still takes them one by one in expansion order.
    let Shaper { strings, rules } = shaper;
    decode_in_order(
        &books,
        sellers.as_ref(),
        rules,
        decode_threads(),
        |index, result, waited| {
            decode_seconds += waited;
            let engine_started = Instant::now();
            let (expansion, path) = &books[index];
            match result {
                Ok(raws) => {
                    let rows: Vec<Listing> =
                        raws.into_iter().map(|raw| strings.listing(raw)).collect();
                    read += 1;
                    engine.expansion(night, *expansion, rows);
                    // The engine scopes its work for a book to the blueprints it carried for that
                    // expansion plus the ones the book lists (`Engine::expansion`), so this night
                    // can price a blueprint the book has no listing for: the card whose last copy
                    // left. The write's scope has to be the same set, which is why it is taken
                    // from the engine after the book is in it rather than from the rows before.
                    note_observed(
                        observed,
                        night.removed,
                        known,
                        read,
                        engine.known_blueprints(*expansion),
                    );
                    seen.entry(night.removed).or_default().insert(*expansion);
                }
                Err(error) => {
                    failed += 1;
                    eprintln!(
                        "pokoin-cardtrader-sold: skipped {}: {error}",
                        path.display()
                    );
                }
            }
            engine_seconds += engine_started.elapsed().as_secs_f64();
        },
    );
    Ok((read, failed, decode_seconds, engine_seconds))
}

/// Every blueprint of every expansion a partial night observed, from the sources a book cannot
/// be: the blueprints the engine carries are already in `observed` (`observe_night`), and
/// the night folder's `_blueprints_export-<expansion>.json` is the expansion's own blueprint
/// list, which also names the printings the engine never saw a listing of. A stored row of that
/// kind is on a day this night claims, so the night has to replace or delete it.
///
/// Only partial nights are read: a complete night owns its whole day, and the export of 863
/// expansions would be the bulk of the folder for nothing.
fn widen_scopes(
    observed: &mut BTreeMap<Day, BTreeSet<i64>>,
    seen: &BTreeMap<Day, BTreeSet<i64>>,
    partial: &BTreeSet<Day>,
    runs: &[RunDir],
) {
    for run in runs.iter().filter(|run| partial.contains(&run.day)) {
        let (Some(expansions), Some(scope)) = (seen.get(&run.day), observed.get_mut(&run.day))
        else {
            continue;
        };
        for expansion in expansions {
            scope.extend(blueprint_export(&run.path, *expansion));
        }
    }
}

/// The blueprint ids in `_blueprints_export-<expansion>.json`, the file the nightly picture
/// refresh reads the same way (`scripts/refresh-all-cardtrader-pictures.py`). A night whose
/// folder has no such file, or one that does not parse as a list of objects with ids, names
/// nothing: the scope then stays at the blueprints the engine knows.
fn blueprint_export(folder: &Path, expansion: i64) -> BTreeSet<i64> {
    let path = folder.join(format!("_blueprints_export-{expansion}.json"));
    let Ok(Value::Array(rows)) = nights::read_json(&path) else {
        return BTreeSet::new();
    };
    rows.iter()
        .filter_map(|row| row.get("id").and_then(nights::json_i64))
        .collect()
}

/// What the replay remembers of a night while it decodes it: the blueprints a partial night's
/// write is allowed to replace, which is every blueprint of each expansion it observed rather
/// than the ones its book happened to list — see `observe_night` and `widen_scopes`.
///
/// A night whose folder names the game's expansion count and whose decodes have already reached
/// the complete share cannot end partial — a book that does not decode only lowers the count,
/// and this one is over the line — so its list is dropped rather than kept: that day is
/// rewritten whole, and holding a blueprint list for every complete night of a replay is holding
/// a copy of the catalog for each of them. A night whose folder names no count keeps its list,
/// because nothing can promise it will end complete.
fn note_observed(
    observed: &mut BTreeMap<Day, BTreeSet<i64>>,
    night: Day,
    total: Option<usize>,
    decoded: usize,
    blueprints: impl Iterator<Item = i64>,
) {
    if total.is_some_and(|total| !nights::book_is_short(decoded, total as f64)) {
        observed.remove(&night);
    } else {
        observed.entry(night).or_default().extend(blueprints);
    }
}

/// Each per-night row of the report carries the verdict the pass reached for that night, and a
/// partial one carries how far its book went: `observed` expansions in it, `missing` out of the
/// count the folder names. Without the verdict a row that says `books 129` is indistinguishable
/// from a night that was skipped, and the review of a run cannot tell a rewrite from a skip.
fn stamp_verdicts(rows: &mut [Value], evidence: &[nights::NightBooks], booked: &BTreeSet<Day>) {
    let mut verdicts: BTreeMap<String, Value> = BTreeMap::new();
    for night in evidence {
        let missing = night
            .expansions
            .map_or(0, |total| total.saturating_sub(night.books));
        verdicts.insert(
            date_of(night.day).to_string(),
            json!({"verdict": if booked.contains(&night.day) { "complete" } else { "partial" },
                  "observed": night.books, "missing": missing}),
        );
    }
    for row in rows {
        let Some(verdict) = verdicts.get(row["day"].as_str().unwrap_or("")) else {
            continue;
        };
        for (field, value) in verdict.as_object().into_iter().flat_map(|map| map.iter()) {
            row[field.as_str()] = value.clone();
        }
    }
}

/// What the write of one pass covers: each day it replaces, and how far into it.
///
/// A complete night is that day's whole book, so the day is `Whole` and every stored row of it
/// goes. A partial night is a sample of the day — the expansions whose books did not decode are
/// simply not observed — so it owns `observed`: every blueprint of every expansion it did
/// observe, from the book, the engine and the folder's blueprint export (`widen_scopes`). The
/// rows of the expansions it did not see keep whatever an earlier complete night left on them,
/// and nothing here invents a price for them. A night with no book at all is in neither set and
/// is not in the plan, which is what makes a hole in the archive safe: rewriting it from the
/// nights around it would replace stored prices with none.
///
/// `to` is the write bound of [`write_span`], not the replay's last night: a day after it is in no
/// scope, which is the one place the delete, the insert and the ledger claim are all decided.
fn write_plan(
    booked: &[Day],
    observed: &BTreeMap<Day, BTreeSet<i64>>,
    from: Day,
    to: Day,
) -> BTreeMap<Day, db::DayScope> {
    let complete: BTreeSet<Day> = booked.iter().copied().collect();
    let mut plan = BTreeMap::new();
    for day in from..=to {
        if complete.contains(&day) {
            plan.insert(day, db::DayScope::Whole);
        } else if let Some(blueprints) = observed.get(&day) {
            if !blueprints.is_empty() {
                plan.insert(day, db::DayScope::Blueprints(blueprints.clone()));
            }
        }
    }
    plan
}

/// The window nights the write leaves alone because this game has no book for them at all:
/// not in the plan, and not one of the `partial` nights reported with its own reason. A night
/// that only decoded part of its book is not a gap — it is in the plan, scoped — which is what
/// `rewriteGaps` names, and always named.
fn gap_days(
    plan: &BTreeMap<Day, db::DayScope>,
    partial: &BTreeSet<Day>,
    from: Day,
    to: Day,
) -> Vec<Day> {
    (from..=to)
        .filter(|day| !plan.contains_key(day) && !partial.contains(day))
        .collect()
}

/// Whether the plan replaces the rows of one blueprint on one day.
fn in_scope(plan: &BTreeMap<Day, db::DayScope>, day: Day, blueprint: i64) -> bool {
    match plan.get(&day) {
        None => false,
        Some(db::DayScope::Whole) => true,
        Some(db::DayScope::Blueprints(blueprints)) => blueprints.contains(&blueprint),
    }
}

/// The rows the write transaction is handed: the measured rows whose day the plan replaces and
/// whose blueprint that day's scope names. `None` is a pass with nothing to do — an empty write
/// range, or a window whose nights named no blueprint at all — and `run_game` opens no transaction
/// for it: an empty write still takes the advisory lock of every planned day, and the writer that
/// owns those days waits for a round trip that cannot change a row. This is the one place that
/// decides, so an empty write range — a bound below the first writable day, a `--write-from` past
/// the bound — cannot reach `db::write_rows`.
fn write_batch(plan: &BTreeMap<Day, db::DayScope>, rows: &[SoldRow]) -> Option<Vec<SoldRow>> {
    (!plan.is_empty()).then(|| {
        rows.iter()
            .filter(|row| in_scope(plan, row.key.day, row.key.blueprint))
            .cloned()
            .collect()
    })
}

/// What a rewrite would do to the stored rows: how many are there before and after, how
/// many sale rows change price, the sum of the change and the largest ones. PKN is a whole
/// number, so the report prices both sides with [`crate::db::stored_price`] — the same
/// boundary the write uses — rather than the floats the engine carries in memory: a
/// difference of float dust is reported as no change, and no change is printed as a
/// fraction.
fn compare_diff(before: &[SoldRow], after: &[SoldRow], top: usize) -> Value {
    let median = |row: &SoldRow| {
        crate::db::stored_price(row.median_pkn, crate::db::stored_price(row.min_pkn, 1))
    };
    let changes: Vec<(&SoldRow, &SoldRow)> = before
        .iter()
        .filter_map(|old| {
            let new = after.iter().find(|row| row.key == old.key)?;
            (median(new) != median(old)).then_some((old, new))
        })
        .collect();
    let sum: i64 = changes
        .iter()
        .map(|(old, new)| median(new) - median(old))
        .sum();
    let mut largest: Vec<&(&SoldRow, &SoldRow)> = changes.iter().collect();
    largest.sort_by_key(|(old, new)| (median(new) - median(old)).abs());
    largest.reverse();
    largest.truncate(top);
    json!({
        "rowsBefore": before.len(),
        "rowsAfter": after.len(),
        "changedRows": changes.len(),
        "medianSumChange": sum,
        "largestChanges": largest.iter().map(|(old, new)| json!({
            "blueprint": old.key.blueprint,
            "facet": format!("{}/{}/r{}/f{}/g{}", old.key.condition, old.key.language,
                old.key.reverse, old.key.first_edition, old.key.graded),
            "day": date_of(old.key.day).to_string(),
            "from": median(old),
            "to": median(new),
        })).collect::<Vec<_>>(),
    })
}

/// The `--compare` line for the one column whose meaning this engine changed on Pokémon:
/// rows that pair with a stored row on every key field except `reverse`. Every other game
/// must read zero — its mapping is deliberately untouched.
fn reverse_only(stored: &[SoldRow], ours: &[SoldRow]) -> Value {
    let (rows, examples) = crate::sold::reverse_only_pairs(stored, ours, 10);
    json!({"rows": rows, "examples": examples})
}

/// Our rows against the stored ones (the Pokémon parity check). `plan` is the write plan of
/// this pass: a difference on a day it does not name — or on a blueprint of a day it names
/// only in part — is reported as such rather than blamed on a rule, because the write would
/// not touch it. `partial` is the nights whose book covers only part of the catalog, which
/// the check counts apart from both. `[from, to]` is the write span, so the stored days past
/// `--write-to` are not even read: the numbers are the rewrite's, not the window's.
async fn compare(
    game: &Game,
    rows: &[SoldRow],
    plan: &BTreeMap<Day, db::DayScope>,
    partial: &BTreeSet<Day>,
    from: Day,
    to: Day,
    login: &Login,
) -> Result<Value, String> {
    let ((user, password), port) = login;
    let pool = db::connect(&game.database, user, password, *port, true).await?;
    let stored = db::read_rows(&pool, from, to)
        .await
        .map_err(|error| db::redact(&error.to_string(), password))?;
    let key = |blueprint: i64,
               day: &str,
               condition: &str,
               language: &str,
               reverse: bool,
               first: bool,
               graded: bool| {
        format!("{blueprint}|{day}|{condition}|{language}|{reverse}|{first}|{graded}")
    };
    let mut theirs: HashMap<String, (f64, i64)> = HashMap::new();
    let mut by_day: BTreeMap<String, [f64; 8]> = BTreeMap::new();
    for row in &stored {
        let day = row["day"].as_str().unwrap_or("").to_string();
        let k = key(
            row["blueprint"].as_i64().unwrap_or(0),
            &day,
            row["condition"].as_str().unwrap_or(""),
            row["language"].as_str().unwrap_or(""),
            row["reverse"].as_bool().unwrap_or(false),
            row["firstEdition"].as_bool().unwrap_or(false),
            row["graded"].as_bool().unwrap_or(false),
        );
        theirs.insert(
            k,
            (
                row["median"].as_f64().unwrap_or(0.0),
                row["qty"].as_i64().unwrap_or(0),
            ),
        );
        let entry = by_day.entry(day).or_default();
        entry[1] += 1.0;
        entry[3] += row["qty"].as_f64().unwrap_or(0.0);
    }
    let (mut both, mut same_median, mut near_median) = (0u64, 0u64, 0u64);
    for row in rows {
        let day = date_of(row.key.day).to_string();
        let k = key(
            row.key.blueprint,
            &day,
            &row.key.condition,
            &row.key.language,
            row.key.reverse,
            row.key.first_edition,
            row.key.graded,
        );
        let entry = by_day.entry(day).or_default();
        entry[0] += 1.0;
        entry[2] += row.sold_qty as f64;
        if let Some((median, _)) = theirs.get(&k) {
            both += 1;
            entry[4] += 1.0;
            if (median - row.median_pkn).abs() < 0.01 {
                same_median += 1;
                entry[5] += 1.0;
            }
            if (median - row.median_pkn).abs() <= 0.1 * median.abs().max(1.0) {
                near_median += 1;
            }
        }
    }
    let stored_rows = stored.iter().map(SoldRow::from_json).collect::<Vec<_>>();
    // Rule 2 decides what the rewrite is allowed to claim, so the measure counts only the rows
    // it would actually replace: a stored row the plan leaves alone, and the engine row that
    // would have overwritten it, both stay out of `changedRows`, `medianSumChange` and
    // `largestChanges`. Otherwise a dry run reports a price change that is not coming.
    let scoped = |row: &SoldRow| in_scope(plan, row.key.day, row.key.blueprint);
    let touched: Vec<SoldRow> = stored_rows
        .iter()
        .filter(|row| scoped(row))
        .cloned()
        .collect();
    let ours: Vec<SoldRow> = rows.iter().filter(|row| scoped(row)).cloned().collect();
    let diff = compare_diff(&touched, &ours, 20);
    let rewritten: BTreeSet<Day> = plan.keys().copied().collect();
    // The one column whose Pokémon meaning this engine changed: rows that pair up on every
    // other key field and disagree only on `reverse`. Counted per database so a dry run
    // shows what the rule moves before anything is written.
    let reverse_only = reverse_only(&stored_rows, rows);
    // Which keys disagree, not just how many: the row-count difference is the sum of
    // these buckets, and each one says whether to read the engine or the SQL.
    let (only_stored, only_ours) =
        crate::sold::key_diff(&stored_rows, rows, &rewritten, partial, 10);
    let buckets = |map: &BTreeMap<String, crate::sold::DiffBucket>| {
        let total = map.values().map(|bucket| bucket.count).sum::<usize>();
        let mut list = map
            .iter()
            .map(|(reason, bucket)| {
                json!({"reason": reason, "rows": bucket.count, "examples": bucket.examples})
            })
            .collect::<Vec<_>>();
        list.sort_by(|a, b| {
            b["rows"]
                .as_i64()
                .unwrap_or(0)
                .cmp(&a["rows"].as_i64().unwrap_or(0))
        });
        json!({"rows": total, "byReason": list})
    };
    Ok(json!({
        "ours": rows.len(),
        "stored": stored.len(),
        "bothKeys": both,
        "sameMedian": same_median,
        "medianWithin10pct": near_median,
        "rowsBefore": diff["rowsBefore"],
        "rowsAfter": diff["rowsAfter"],
        "changedRows": diff["changedRows"],
        "medianSumChange": diff["medianSumChange"],
        "largestChanges": diff["largestChanges"],
        "keyDiff": json!({"onlyStored": buckets(&only_stored), "onlyEngine": buckets(&only_ours)}),
        "reverseOnly": reverse_only,
        "byDay": by_day.iter().map(|(day, v)| json!({"day": day, "oursRows": v[0], "storedRows": v[1],
            "oursQty": v[2], "storedQty": v[3], "bothKeys": v[4], "sameMedian": v[5]})).collect::<Vec<_>>(),
    }))
}

/// The `--compare` line on the difference in keys, largest reason first, so a row-count
/// gap is readable off the run log without the JSON.
fn print_key_diff(slug: &str, value: &Value) {
    // One line per database for the `reverse` rule, whose two sides are the same row:
    // the count is what the Pokémon facet fix moves, and every other game should read 0.
    let flips = value["reverseOnly"]["rows"].as_i64().unwrap_or(0);
    eprintln!(
        "pokoin-cardtrader-sold: {slug} {flips} rows differ from the stored row in reverse only"
    );
    if flips > 0 {
        for example in value["reverseOnly"]["examples"]
            .as_array()
            .into_iter()
            .flatten()
        {
            eprintln!(
                "pokoin-cardtrader-sold:   {}",
                example.as_str().unwrap_or("-")
            );
        }
    }
    for (side, label) in [
        ("onlyStored", "stored has, engine has not"),
        ("onlyEngine", "engine has, stored has not"),
    ] {
        let Some(list) = value["keyDiff"][side]["byReason"].as_array() else {
            continue;
        };
        eprintln!(
            "pokoin-cardtrader-sold: {} {} {} rows",
            slug,
            label,
            value["keyDiff"][side]["rows"].as_i64().unwrap_or(0)
        );
        for bucket in list {
            eprintln!(
                "pokoin-cardtrader-sold:   {} {}",
                bucket["reason"].as_str().unwrap_or("-"),
                bucket["rows"].as_i64().unwrap_or(0)
            );
            for example in bucket["examples"].as_array().into_iter().flatten() {
                eprintln!(
                    "pokoin-cardtrader-sold:     {}",
                    example.as_str().unwrap_or("-")
                );
            }
        }
    }
}

fn default_root_fallback() -> PathBuf {
    let home = std::env::var("HOME")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "/home/nes".to_string());
    Path::new(&home).join(DEFAULT_ROOT_SUFFIX)
}

fn default_root() -> PathBuf {
    match std::env::var("POKOIN_CATALOG_RUN_ROOT") {
        Ok(run) if !run.trim().is_empty() => Path::new(run.trim())
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(default_root_fallback),
        _ => default_root_fallback(),
    }
}

/// The daily job's own run folder, when it calls us.
fn run_root_day() -> Option<Day> {
    let run = std::env::var("POKOIN_CATALOG_RUN_ROOT").ok()?;
    let name = Path::new(run.trim()).file_name()?.to_str()?.to_string();
    parse_date(&name).ok().map(day_of)
}

fn credentials() -> Result<(String, String), String> {
    for (user_var, password_var) in [
        ("POKOIN_CT_SOLD_PG_USER", "POKOIN_CT_SOLD_PG_PASSWORD"),
        (
            "POKOIN_PRICE_CACHE_PG_USER",
            "POKOIN_PRICE_CACHE_PG_PASSWORD",
        ),
        ("POSTGRES_USER", "POSTGRES_PASSWORD"),
    ] {
        if let (Ok(user), Ok(password)) = (std::env::var(user_var), std::env::var(password_var)) {
            if !user.is_empty() && !password.is_empty() {
                return Ok((user, password));
            }
        }
    }
    let output = std::process::Command::new("docker")
        .args([
            "inspect",
            "pokoin-marketplace-postgres-15t",
            "--format",
            "{{json .Config.Env}}",
        ])
        .output()
        .map_err(|error| format!("docker inspect failed: {error}"))?;
    if !output.status.success() {
        return Err("docker inspect pokoin-marketplace-postgres-15t failed".into());
    }
    let list: Vec<String> = serde_json::from_slice(&output.stdout)
        .map_err(|_| "docker inspect env is not a JSON list".to_string())?;
    let find = |prefix: &str| {
        list.iter()
            .find_map(|item| item.strip_prefix(prefix))
            .map(str::to_string)
            .filter(|v| !v.is_empty())
    };
    match (find("POSTGRES_USER="), find("POSTGRES_PASSWORD=")) {
        (Some(user), Some(password)) => Ok((user, password)),
        _ => Err("postgres credentials are not in the container environment".into()),
    }
}

fn pg_port() -> Result<u16, String> {
    for var in ["POKOIN_CT_SOLD_PG_PORT", "POKOIN_PRICE_CACHE_PG_PORT"] {
        if let Ok(value) = std::env::var(var) {
            if !value.trim().is_empty() {
                return value
                    .trim()
                    .parse()
                    .map_err(|_| format!("{var} is not a port"));
            }
        }
    }
    Ok(25433)
}

/// Decodes and shapes `books` on `threads` workers and hands each result to
/// `each(index, result, seconds waited)` in book order. Workers stay at most
/// `2 × threads` books ahead, so memory holds a bounded number of books.
fn decode_in_order(
    books: &[(i64, PathBuf)],
    sellers: Option<&ctbook::Sellers>,
    rules: &Rules,
    threads: usize,
    mut each: impl FnMut(usize, Result<Vec<Raw>, String>, f64),
) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Condvar, Mutex};
    let next = AtomicUsize::new(0);
    let consumed = (Mutex::new(0usize), Condvar::new());
    let window = threads * 2;
    let (tx, rx) = mpsc::channel::<(usize, Result<Vec<Raw>, String>)>();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            let tx = tx.clone();
            let (next, consumed) = (&next, &consumed);
            scope.spawn(move || loop {
                let index = next.fetch_add(1, Ordering::SeqCst);
                if index >= books.len() {
                    break;
                }
                {
                    let mut done = consumed
                        .0
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner());
                    while index >= *done + window {
                        done = consumed
                            .1
                            .wait(done)
                            .unwrap_or_else(|poison| poison.into_inner());
                    }
                }
                let result =
                    nights::read_book(&books[index].1, sellers).map(|book| rules.book(&book));
                if tx.send((index, result)).is_err() {
                    break;
                }
            });
        }
        drop(tx);
        let mut pending: BTreeMap<usize, Result<Vec<Raw>, String>> = BTreeMap::new();
        let mut want = 0usize;
        let mut waiting = Instant::now();
        for (index, result) in rx {
            pending.insert(index, result);
            while let Some(result) = pending.remove(&want) {
                each(want, result, waiting.elapsed().as_secs_f64());
                want += 1;
                *consumed
                    .0
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner()) = want;
                consumed.1.notify_all();
                waiting = Instant::now();
            }
        }
        for index in want..books.len() {
            each(index, Err("decode worker stopped".into()), 0.0);
        }
    });
}

/// `POKOIN_CT_SOLD_THREADS`, else up to 6 (the job shares nespc with the writer).
fn decode_threads() -> usize {
    std::env::var("POKOIN_CT_SOLD_THREADS")
        .ok()
        .and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map_or(4, |n| n.get())
                .min(6)
        })
}

fn now_iso() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn round(seconds: f64) -> f64 {
    (seconds * 10.0).round() / 10.0
}
