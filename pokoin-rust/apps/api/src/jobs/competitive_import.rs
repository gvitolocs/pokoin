//! `job competitive-import [--game=<id>] [--max=<requests>] [--lists-only] [--apply]`
//!
//! Imports tournaments, standings, players, decklists, archetypes and core cards
//! for the eight non-Pokémon competitive TCGs from Limitless' public API
//! (`https://play.limitlesstcg.com/api`) and fills uncarded numeric One Piece list
//! pages from `https://onepiece.limitlesstcg.com`. Never reads for writing or
//! modifies any Pokémon row. `--lists-only` reads only the One Piece list pages: they
//! are another host with no quota, so that run may go beside one that reads the API. Dry run by default (`--max=20`); `--apply` commits
//! one transaction per event (`--max=1500`). Prints one JSON summary line at exit.
mod api;
mod archetypes;
mod one_piece;
mod rows;
#[cfg(test)]
mod rows_tests;
mod store;
mod store_meta;
#[cfg(test)]
mod store_tests;

use super::{now_ms, read_pool, writer_pool, Options};
use anyhow::{bail, Context, Result};
use serde::Serialize;
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap, HashSet};

const DEFAULT_DRY_MAX: usize = 20;
const DEFAULT_APPLY_MAX: usize = 1_500;
const PAGE_SIZE: usize = 500;
const DAY_MS: i64 = 86_400_000;
const VALUE_OPTIONS: [&str; 2] = ["--game", "--max"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Game {
    pub id: &'static str,
    pub apis: &'static [&'static str],
    pub format: &'static str,
}

const GAMES: [Game; 8] = [
    Game {
        id: "riftbound",
        apis: &["RB"],
        format: "Standard",
    },
    Game {
        id: "battle_spirits_saga",
        apis: &["BSS"],
        format: "Standard",
    },
    Game {
        id: "star_wars",
        apis: &["SWU"],
        format: "Standard",
    },
    Game {
        id: "lorcana",
        apis: &["LORCANA"],
        format: "Standard",
    },
    Game {
        id: "dragon_ball_super",
        apis: &["FW", "DBS"],
        format: "Standard",
    },
    Game {
        id: "gundam",
        apis: &["GUNDAM"],
        format: "Standard",
    },
    Game {
        id: "digimon",
        apis: &["DCG"],
        format: "Standard",
    },
    Game {
        id: "one_piece",
        apis: &["OP"],
        format: "OP16",
    },
];

#[derive(Clone, Debug, PartialEq, Eq)]
struct Job {
    games: Vec<Game>,
    max: usize,
    apply: bool,
    /// Only the One Piece list pages, no request to the API.
    lists_only: bool,
}

#[derive(Clone, Copy)]
struct RunCtx<'a> {
    read: &'a PgPool,
    write: &'a PgPool,
    apply: bool,
    now: i64,
}

impl<'a> RunCtx<'a> {
    fn db(self) -> &'a PgPool {
        if self.apply {
            self.write
        } else {
            self.read
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct GameReport {
    events_seen: usize,
    events_fetched: usize,
    lists: usize,
    cards: usize,
    archetypes: usize,
    core_cards: usize,
    requests: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    job: &'static str,
    apply: bool,
    max: usize,
    requests: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    stopped: Option<&'static str>,
    complete: bool,
    games: BTreeMap<&'static str, GameReport>,
}

fn find_game(raw: &str) -> Result<Game> {
    let key = raw.trim().to_ascii_lowercase().replace('-', "_");
    if key == "pokemon" {
        bail!("competitive-import only handles the eight non-pokemon games, not pokemon");
    }
    GAMES
        .iter()
        .copied()
        .find(|game| game.id == key)
        .ok_or_else(|| {
            let known = GAMES.iter().map(|g| g.id).collect::<Vec<_>>().join(", ");
            anyhow::anyhow!("unknown --game={raw:?}; expected one of: {known}")
        })
}

fn parse_max(raw: Option<&str>, apply: bool) -> Result<usize> {
    let Some(raw) = raw else {
        return Ok(if apply {
            DEFAULT_APPLY_MAX
        } else {
            DEFAULT_DRY_MAX
        });
    };
    let max: usize = raw
        .trim()
        .parse()
        .with_context(|| format!("--max=<n> wants a whole number of requests, not {raw:?}"))?;
    if max == 0 {
        bail!("--max=<n> wants at least 1 request");
    }
    Ok(max)
}

fn parse_job(options: &Options) -> Result<Job> {
    super::values_typed(&options.given, &VALUE_OPTIONS)?;
    let lists_only = options.given.iter().any(|arg| arg == "--lists-only");
    let games = match options.game.as_deref() {
        Some(raw) => vec![find_game(raw)?],
        None if lists_only => vec![find_game("one_piece")?],
        None => GAMES.to_vec(),
    };
    if lists_only && games.iter().any(|game| game.id != "one_piece") {
        bail!("--lists-only reads the One Piece list pages; no other game has them");
    }
    let max = parse_max(options.max.as_deref(), options.apply)?;
    Ok(Job {
        games,
        max,
        apply: options.apply,
        lists_only,
    })
}

pub(super) async fn run(options: &Options) -> Result<()> {
    let job = parse_job(options)?;
    let read = read_pool().await?;
    let write = if job.apply {
        writer_pool(&read).await?
    } else {
        read.clone()
    };
    let mut client = api::Client::new(job.max)?;
    let ctx = RunCtx {
        read: &read,
        write: &write,
        apply: job.apply,
        now: now_ms(),
    };
    let mut complete = true;
    let mut games = BTreeMap::new();

    for game in &job.games {
        if client.stopped().is_some() {
            complete = false;
            break;
        }
        let (report, game_done) = import_game(&mut client, ctx, game, job.lists_only).await?;
        complete &= game_done;
        games.insert(game.id, report);
    }

    let summary = Report {
        job: "competitive-import",
        apply: job.apply,
        max: job.max,
        requests: client.requests,
        stopped: client.stopped(),
        complete: complete && client.stopped().is_none(),
        games,
    };
    println!("{}", serde_json::to_string(&summary)?);
    Ok(())
}

/// Fetches one round of pages for `active_apis`, returning deduplicated events sorted
/// newest first, and updates `active_apis` to those that returned a full page.
async fn fetch_round(
    client: &mut api::Client,
    game: &Game,
    active_apis: &mut Vec<&'static str>,
    page: usize,
    seen_ids: &mut HashSet<String>,
) -> Result<(Vec<rows::Seen>, bool)> {
    let mut next_apis = Vec::new();
    let mut batch = Vec::new();
    let mut missed = false;
    for &api_id in active_apis.iter() {
        let Some(items) = client.tournaments(api_id, page).await? else {
            if client.stopped().is_some() {
                return Ok((batch, true));
            }
            missed = true;
            continue;
        };
        if items.len() >= PAGE_SIZE {
            next_apis.push(api_id);
        }
        for item in &items {
            if let Some(seen) = rows::seen(game, item) {
                if seen_ids.insert(seen.id.clone()) {
                    batch.push(seen);
                }
            }
        }
    }
    *active_apis = next_apis;
    batch.sort_by(|a, b| b.day.cmp(&a.day).then_with(|| b.api.cmp(&a.api)));
    Ok((batch, missed))
}

/// Fetches `/standings` for each wanted event in `batch` and writes it.
async fn fetch_events(
    client: &mut api::Client,
    ctx: RunCtx<'_>,
    game: &Game,
    batch: &[rows::Seen],
    known: &mut HashMap<String, Option<rows::Stamp>>,
    newest_format: Option<&str>,
    report: &mut GameReport,
) -> Result<bool> {
    let mut missed = false;
    for seen in batch {
        report.events_seen += 1;
        let in_table = known.contains_key(&seen.id);
        let stamp = known.get(&seen.id).copied().flatten();
        if !rows::wanted(game, seen, in_table, stamp, ctx.now) {
            continue;
        }
        if client.remaining() == 0 {
            client.stop_budget();
            break;
        }
        let Some(standings) = client.standings(&seen.api).await? else {
            if client.stopped().is_some() {
                break;
            }
            missed = true;
            continue;
        };
        let ev = rows::event(game, seen, &standings, newest_format, ctx.now);
        store::write_event(ctx.write, game, &ev, ctx.apply).await?;
        known.insert(
            seen.id.clone(),
            Some(rows::Stamp {
                at: ctx.now,
                lists: ev.lists.len() as i64,
            }),
        );
        report.events_fetched += 1;
        report.lists += ev.lists.len();
        report.cards += ev.lists.iter().map(|list| list.cards.len()).sum::<usize>();
    }
    Ok(missed)
}

/// Runs the archetype, core-card and player-ranking pass. For `one_piece`, only
/// core cards and `raw.featured` on existing site archetypes are rewritten over
/// the site's 180-day / 25-event window, and site player rankings are untouched.
async fn refresh_archetypes(ctx: RunCtx<'_>, game: &Game, format: &str) -> Result<(usize, usize)> {
    let db = ctx.db();
    let events = store::events(db, game).await?;
    let cutoff =
        pokoin_external::time_util::utc_day_key_from_ms(ctx.now - archetypes::READ_DAYS * DAY_MS);
    let win = if game.id == "one_piece" {
        archetypes::one_piece_window(&events, &cutoff)
    } else {
        archetypes::window(&events, &cutoff)
    };
    if win.is_empty() {
        return Ok((0, 0));
    }
    let cards = store_meta::deck_cards(db, game, &win).await?;
    let has_cards = store_meta::carded(db, game, &win).await?;
    let best = store_meta::finishes(db, game, &win).await?;
    if game.id == "one_piece" {
        let existing = store_meta::existing_decks(db, game).await?;
        let computed = archetypes::one_piece_core(&existing, cards, &has_cards, &best);
        return store_meta::write_one_piece_archetypes(ctx.write, game, &computed, ctx.apply).await;
    }
    let deck_stats = store_meta::stats(db, game, &win).await?;
    let computed = archetypes::archetypes(deck_stats, cards, has_cards, best);
    let counts =
        store_meta::write_archetypes(ctx.write, game, format, &computed, ctx.apply).await?;
    let ranked = store_meta::rankings(db, game, &win).await?;
    store_meta::write_rankings(ctx.write, game, &ranked, ctx.apply).await?;
    Ok(counts)
}

async fn import_game(
    client: &mut api::Client,
    ctx: RunCtx<'_>,
    game: &Game,
    lists_only: bool,
) -> Result<(GameReport, bool)> {
    let mut report = GameReport::default();
    let req_start = client.requests;
    let db = ctx.db();
    let mut known = store::known(db, game).await?;
    let stored_format = store::newest_stored_format(db, game).await?;
    let mut api_format: Option<String> = None;
    let mut active_apis: Vec<&'static str> = if lists_only {
        Vec::new()
    } else {
        game.apis.to_vec()
    };
    let mut seen_ids = HashSet::new();
    let mut page = 1usize;
    let mut missed = false;

    while !active_apis.is_empty() && client.stopped().is_none() {
        let (batch, round_missed) =
            fetch_round(client, game, &mut active_apis, page, &mut seen_ids).await?;
        missed |= round_missed;
        if api_format.is_none() {
            api_format = batch
                .iter()
                .find_map(|s| s.format.as_deref().map(rows::label));
        }
        let newest = api_format.as_deref().or(stored_format.as_deref());
        missed |= fetch_events(client, ctx, game, &batch, &mut known, newest, &mut report).await?;
        page += 1;
    }

    let mut op_stopped = false;
    if game.id == "one_piece" && client.stopped().is_none() {
        let open = store::open_lists(db, client.remaining().saturating_add(1)).await?;
        let want = store::numbers(&open);
        let (lists, cards, stopped) = one_piece::fill(client, ctx.write, &want, ctx.apply).await?;
        report.lists += lists;
        report.cards += cards;
        op_stopped = stopped;
    }

    let final_format = rows::game_format(game, api_format.as_deref(), stored_format.as_deref());
    store_meta::fix_placeholder_format(ctx.write, game, &final_format, ctx.apply).await?;

    let (arch_n, core_n) = refresh_archetypes(ctx, game, &final_format).await?;
    report.archetypes = arch_n;
    report.core_cards = core_n;
    report.requests = client.requests - req_start;

    let done = active_apis.is_empty() && !op_stopped && !missed && client.stopped().is_none();
    Ok((report, done))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_parse_defaults_single_game_and_refuse_pokemon() {
        let dry = Options::parse(["job".into(), "competitive-import".into()]);
        let job = parse_job(&dry).unwrap();
        assert!(!job.apply);
        assert_eq!(job.max, 20);
        assert_eq!(job.games.len(), 8);
        assert_eq!(
            job.games.iter().map(|g| g.id).collect::<Vec<_>>(),
            vec![
                "riftbound",
                "battle_spirits_saga",
                "star_wars",
                "lorcana",
                "dragon_ball_super",
                "gundam",
                "digimon",
                "one_piece",
            ]
        );
        assert!(!job.games.iter().any(|g| g.id == "pokemon"));

        let applied = Options::parse([
            "job".into(),
            "competitive-import".into(),
            "--game=dragon-ball-super".into(),
            "--apply".into(),
        ]);
        let job = parse_job(&applied).unwrap();
        assert!(job.apply);
        assert_eq!(job.max, 1_500);
        assert_eq!(job.games.len(), 1);
        assert_eq!(job.games[0].apis, &["FW", "DBS"]);

        let custom = Options::parse(["--game=one_piece".into(), "--max=75".into()]);
        assert_eq!(parse_job(&custom).unwrap().max, 75);

        let poke = Options::parse(["--game=pokemon".into()]);
        assert!(parse_job(&poke).is_err(), "pokemon must be refused");

        let zero = Options::parse(["--max=0".into()]);
        assert!(parse_job(&zero).is_err());

        let lists = Options::parse(["--lists-only".into()]);
        let job = parse_job(&lists).unwrap();
        assert!(job.lists_only && job.games.len() == 1 && job.games[0].id == "one_piece");
        let other = Options::parse(["--lists-only".into(), "--game=digimon".into()]);
        assert!(parse_job(&other).is_err(), "only One Piece has list pages");

        let unknown = Options::parse(["--game=magic".into()]);
        assert!(parse_job(&unknown).is_err());
    }
}
