//! `pokoin-newset upstream`: what CardTrader lists that our databases do not hold.
//!
//! The nightly catalogue refresh (`docs/NEW_SET_IMPORT.md` §1) imports a new
//! CardTrader expansion by itself, so what nobody sees is the set the night did
//! *not* bring: one with no raw row in that game's own table yet, or one that
//! arrived and stopped halfway (raw rows, no projection, no symbol file). This
//! command asks CardTrader for `/games` and `/expansions` through the Oracle
//! bridge — the same GET hop `scripts/dump-all-cardtrader-listings.py` uses, so the
//! reader token never leaves `pokoin-marketplace` — asks the writer which expansion
//! ids each tracked game's raw table already knows, and prints the difference.
//!
//! It writes nothing to a database and asks CardTrader for nothing but a GET.
//! `--write-state` is the only file it touches, and only its own state, written
//! through a `.tmp` and renamed.
//!
//! The state is what turns four thousand sets into a report of one: an expansion
//! counts as *new* when the previous run did not already have its id. On the very
//! first run there is no previous run, and "new" would mean "every set we do not
//! hold" — for Pokémon that is fifty twenty-year-old promo sets with no blueprints.
//! A first run therefore highlights `recent_missing`: the missing ids within
//! [`RECENT_ID_WINDOW`] of the highest id CardTrader has handed out, ids having been
//! handed out in release order. [`fingerprint`] covers the highlighted rows alone, so
//! the handoff that reads this report can stay quiet about news it already carried.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command as OsCommand, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use unicode_normalization::UnicodeNormalization;

/// The Oracle host: the only CardTrader GET hop that is not Cloudflare-blocked
/// (`docs/NEW_SET_IMPORT.md` §3).
pub const DEFAULT_BRIDGE_HOST: &str = "pokoin-marketplace";
/// The bridge script, relative to `--repo`. It keeps the token on Oracle and lets
/// only the replies come back.
pub const DEFAULT_BRIDGE_SCRIPT: &str = "scripts/cardtrader-fetch-bridge.py";
/// The writer container on nezopt (`docs/NEW_SET_IMPORT.md` §3).
pub const DEFAULT_DB_CONTAINER: &str = "pokoin-marketplace-postgres-15t";
/// How far back "recently imported" reaches for the integration read.
pub const DEFAULT_RECENT_DAYS: i64 = 14;
/// The role every one of these databases belongs to.
pub const PG_USER: &str = "pokoin_marketplace";
/// The shape of the report and of the state file.
pub const SCHEMA_VERSION: i64 = 1;
/// How far below the newest expansion id a first run still calls a set recent.
/// CardTrader hands ids out in release order, so a window of the last few hundred
/// is "fresh" without dragging in the ancient promo sets no raw table ever held.
pub const RECENT_ID_WINDOW: i64 = 150;
/// How many rows of each list the human summary names. The counts above them are
/// the whole truth and `--json` carries every row.
pub const SUMMARY_ROWS: usize = 20;
/// The game whose extra reads (projection, symbol file) exist at all: see
/// `docs/NEW_SET_IMPORT.md` §7 — no other game has either.
pub const POKEMON: &str = "pokemon";
/// Where the SPA's expansion symbols live in the checkout.
pub const SYMBOL_DIR: &str = "market/public/expansion-symbols";
/// The three marks the SPA will paint, in the order it looks for them.
pub const SYMBOL_EXTENSIONS: [&str; 3] = ["png", "svg", "webp"];
/// The catalog a Pokémon set has to reach before it is browsable. Keyed by name,
/// which is why [`unprojected_sql`] joins on the title and not the id.
pub const POKEMON_CATALOG: &str = "public.pokoin_pokemon_expansions";

/// A CardTrader game Pokoin keeps a raw expansion table for. The four fields are
/// `docs/NEW_SET_IMPORT.md` §2, read back in the order that table lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Game {
    /// CardTrader's own game id, as it appears on an `/expansions` row.
    pub id: i64,
    /// Pokoin's game key.
    pub slug: &'static str,
    /// The database on the writer that holds the raw table.
    pub db: &'static str,
    /// The schema-qualified raw table whose `expansion_id` column we compare with.
    pub table: &'static str,
}

/// The sixteen CardTrader games — family A and family B. Family C is
/// Cardmarket-only, so it has no CardTrader expansions to be behind on.
pub const GAMES: [Game; 16] = [
    Game {
        id: 5,
        slug: "pokemon",
        db: "pokoin_marketplace",
        table: "public.cardtrader_pokemon_expansions",
    },
    Game {
        id: 15,
        slug: "one_piece",
        db: "pokoin_one_piece",
        table: "marketplace_one_piece.cardtrader_blueprints",
    },
    Game {
        id: 22,
        slug: "riftbound",
        db: "pokoin_riftbound",
        table: "marketplace_riftbound.cardtrader_blueprints",
    },
    Game {
        id: 1,
        slug: "magic",
        db: "pokoin_magic",
        table: "marketplace_magic.cardtrader_blueprints",
    },
    Game {
        id: 4,
        slug: "yugioh",
        db: "pokoin_yugioh",
        table: "marketplace_yugioh.cardtrader_blueprints",
    },
    Game {
        id: 18,
        slug: "lorcana",
        db: "pokoin_lorcana",
        table: "marketplace_lorcana.cardtrader_blueprints",
    },
    Game {
        id: 6,
        slug: "flesh_and_blood",
        db: "pokoin_flesh_and_blood",
        table: "marketplace_flesh_and_blood.cardtrader_blueprints",
    },
    Game {
        id: 8,
        slug: "digimon",
        db: "pokoin_digimon",
        table: "marketplace_digimon.cardtrader_blueprints",
    },
    Game {
        id: 9,
        slug: "dragon_ball_super",
        db: "pokoin_dragon_ball_super",
        table: "marketplace_dragon_ball_super.cardtrader_blueprints",
    },
    Game {
        id: 10,
        slug: "vanguard",
        db: "pokoin_vanguard",
        table: "marketplace_vanguard.cardtrader_blueprints",
    },
    Game {
        id: 20,
        slug: "star_wars",
        db: "pokoin_star_wars",
        table: "marketplace_star_wars.cardtrader_blueprints",
    },
    Game {
        id: 21,
        slug: "union_arena",
        db: "pokoin_union_arena",
        table: "marketplace_union_arena.cardtrader_blueprints",
    },
    Game {
        id: 23,
        slug: "gundam",
        db: "pokoin_gundam",
        table: "marketplace_gundam.cardtrader_blueprints",
    },
    Game {
        id: 24,
        slug: "sorcery",
        db: "pokoin_sorcery",
        table: "marketplace_sorcery.cardtrader_blueprints",
    },
    Game {
        id: 26,
        slug: "palworld",
        db: "pokoin_palworld",
        table: "marketplace_palworld.cardtrader_blueprints",
    },
    Game {
        id: 27,
        slug: "cyberpunk",
        db: "pokoin_cyberpunk",
        table: "marketplace_cyberpunk.cardtrader_blueprints",
    },
];

/// What the caller asked for, already parsed — see [`crate::args`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub json: bool,
    pub state: Option<PathBuf>,
    pub write_state: bool,
    pub from_file: Option<PathBuf>,
    pub db_snapshot: Option<PathBuf>,
    pub bridge_host: String,
    pub bridge_script: PathBuf,
    pub db_container: String,
    pub db_host: Option<String>,
    pub repo: PathBuf,
    pub pokemon_only: bool,
    pub recent_days: i64,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            json: false,
            state: None,
            write_state: false,
            from_file: None,
            db_snapshot: None,
            bridge_host: DEFAULT_BRIDGE_HOST.to_string(),
            bridge_script: PathBuf::from(DEFAULT_BRIDGE_SCRIPT),
            db_container: DEFAULT_DB_CONTAINER.to_string(),
            db_host: None,
            repo: PathBuf::from("."),
            pokemon_only: false,
            recent_days: DEFAULT_RECENT_DAYS,
        }
    }
}

/// One expansion as CardTrader lists it today.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveExpansion {
    pub id: i64,
    pub game_id: i64,
    pub code: String,
    pub name: String,
}

/// What the bridge answered: the game list, and every expansion it named.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    pub games: Vec<Value>,
    pub expansions: Vec<LiveExpansion>,
}

/// A Pokémon expansion the raw table imported recently.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecentImport {
    pub expansion_id: i64,
    pub code: String,
    pub name: String,
    pub created_at: String,
}

/// What the databases hold, one entry per tracked game slug. A game whose read
/// failed is absent from `known` and present in `errors`, and the report keeps going
/// with the games that answered: one satellite container being unreachable is not a
/// reason to say nothing about Pokémon.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DbState {
    pub known: BTreeMap<String, Vec<i64>>,
    pub errors: BTreeMap<String, String>,
    pub unprojected: Vec<i64>,
    pub recent: Vec<RecentImport>,
}

/// The state of the previous run, which is the whole of what "new" can mean.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub seen_expansion_ids: Vec<i64>,
    /// Expansion id -> the first check that reported it, RFC 3339. The key is a
    /// string because that is what a JSON object has.
    #[serde(default)]
    pub first_seen: BTreeMap<String, String>,
}

/// One expansion the caller is being told about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delta {
    pub game: String,
    pub game_id: i64,
    pub expansion_id: i64,
    pub code: String,
    pub name: String,
    pub first_seen_at: String,
    pub in_db: bool,
}

/// One tracked game's numbers, and the reason it has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GameReport {
    pub game: String,
    pub game_id: i64,
    pub db: String,
    pub live_count: usize,
    pub db_count: usize,
    pub missing_count: usize,
    /// The rows this run highlighted for this game: the new ones after a first run,
    /// the recent ones during it.
    pub new_count: usize,
    pub error: Option<String>,
}

/// A set that arrived and stopped before it was browsable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationRow {
    pub game: String,
    pub expansion_id: i64,
    pub code: String,
    pub name: String,
    pub created_at: String,
    pub projected: bool,
    pub has_symbol_file: bool,
}

/// One check: ready to print, and ready to become the next run's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub checked_at: String,
    pub fingerprint: String,
    pub first_run: bool,
    /// CardTrader expansions belonging to a tracked game. A game Pokoin does not
    /// track cannot be behind on, so its sets are not counted here.
    pub total_live_expansions: usize,
    pub games: Vec<GameReport>,
    pub new_since_last_check: Vec<Delta>,
    pub recent_missing: Vec<Delta>,
    pub missing_from_db: Vec<Delta>,
    pub needs_integration: Vec<IntegrationRow>,
    pub state: State,
}

impl Report {
    /// The rows this run chose to highlight, whichever of the two lists holds them.
    pub fn highlighted(&self) -> &[Delta] {
        if self.first_run {
            &self.recent_missing
        } else {
            &self.new_since_last_check
        }
    }
}

/// The games the run compares: all sixteen, or Pokémon alone.
pub fn tracked_games(pokemon_only: bool) -> Vec<Game> {
    GAMES
        .iter()
        .copied()
        .filter(|game| !pokemon_only || game.slug == POKEMON)
        .collect()
}

/// The id a first run calls recent: the newest id the writer knows, less the window.
pub fn recent_threshold(newest_id: i64) -> i64 {
    newest_id.saturating_sub(RECENT_ID_WINDOW)
}

/// Is a missing expansion worth reporting?
///
/// After a first run the answer is the state's: an id the previous check already
/// saw has already been handed off. During it there is nothing to compare with, so
/// recency stands in — see the module document for why the id window and not the
/// whole missing list.
pub fn flagged_new(expansion_id: i64, prior: Option<&State>, newest_id: i64) -> bool {
    match prior {
        None => expansion_id >= recent_threshold(newest_id),
        Some(state) => !state.seen_expansion_ids.contains(&expansion_id),
    }
}

/// `FNV-1a` over the highlighted `(game, expansion_id)` pairs, in sorted order.
///
/// It is a change detector, not a signature: enough for a watcher to notice the
/// news moved, and to keep it from passing the same news on twice. SHA-256 would
/// need a dependency this app does not carry, and what matters here is that two runs
/// over the same sets print the same string, which any stable hash gives.
pub fn fingerprint(rows: &[Delta]) -> String {
    let mut keys: Vec<String> = rows
        .iter()
        .map(|row| format!("{}:{}", row.game, row.expansion_id))
        .collect();
    keys.sort();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for key in &keys {
        for byte in key.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("{hash:016x}")
}

/// The report, from the three reads and the previous state. Pure: the caller fetches
/// CardTrader, the writer and the checkout, and passes the answers in.
pub fn build_report(
    live: &[LiveExpansion],
    games: &[Game],
    db: &DbState,
    prior: Option<&State>,
    symbols: &BTreeSet<String>,
    checked_at: &str,
) -> Report {
    let first_run = prior.is_none();
    // CardTrader ids are one sequence shared by every game, so a game whose own read
    // came back empty is still bounded by the ids known elsewhere. Without that, one
    // unreachable satellite would turn its whole catalogue into "new sets".
    let newest_known = db.known.values().flatten().copied().max().unwrap_or(0);
    let mut game_rows: Vec<GameReport> = Vec::with_capacity(games.len());
    let mut highlighted: Vec<Delta> = Vec::new();
    let mut missing: Vec<Delta> = Vec::new();
    let mut live_ids: BTreeSet<i64> = BTreeSet::new();
    let mut total_live = 0usize;
    for game in games {
        let known: BTreeSet<i64> = db
            .known
            .get(game.slug)
            .map(|ids| ids.iter().copied().collect())
            .unwrap_or_default();
        let listed: Vec<&LiveExpansion> =
            live.iter().filter(|row| row.game_id == game.id).collect();
        total_live += listed.len();
        for row in &listed {
            live_ids.insert(row.id);
        }
        let newest = known.iter().copied().max().unwrap_or(0).max(newest_known);
        let mut new_count = 0usize;
        let mut game_missing = 0usize;
        let db_error = db.errors.get(game.slug).cloned();
        for row in listed.iter() {
            if db_error.is_some() {
                break;
            }
            if known.contains(&row.id) {
                continue;
            }
            let delta = Delta {
                game: game.slug.to_string(),
                game_id: game.id,
                expansion_id: row.id,
                code: row.code.clone(),
                name: row.name.clone(),
                first_seen_at: first_seen_at(prior, checked_at, row.id),
                // Every row of these lists is missing by construction; the flag is
                // there so a reader never has to infer it from which list it is in.
                in_db: false,
            };
            if flagged_new(row.id, prior, newest) {
                new_count += 1;
                highlighted.push(delta.clone());
            }
            game_missing += 1;
            missing.push(delta);
        }
        game_rows.push(GameReport {
            game: game.slug.to_string(),
            game_id: game.id,
            db: game.db.to_string(),
            live_count: listed.len(),
            db_count: known.len(),
            missing_count: game_missing,
            new_count,
            error: db_error,
        });
    }
    sort_rows(&mut highlighted);
    sort_rows(&mut missing);
    // A first run has no comparison to make, so it fills `recent_missing` and leaves
    // `new_since_last_check` empty; every later run does the opposite.
    let news = if first_run {
        Vec::new()
    } else {
        highlighted.clone()
    };
    let recent = if first_run {
        highlighted.clone()
    } else {
        Vec::new()
    };
    Report {
        checked_at: checked_at.to_string(),
        fingerprint: fingerprint(&highlighted),
        first_run,
        total_live_expansions: total_live,
        games: game_rows,
        new_since_last_check: news,
        recent_missing: recent,
        missing_from_db: missing,
        needs_integration: integration_rows(live, db, symbols),
        state: next_state(prior, &highlighted, &live_ids, checked_at),
    }
}

fn sort_rows(rows: &mut [Delta]) {
    rows.sort_by(|left, right| right.expansion_id.cmp(&left.expansion_id));
}

fn first_seen_at(prior: Option<&State>, checked_at: &str, expansion_id: i64) -> String {
    prior
        .and_then(|state| state.first_seen.get(&expansion_id.to_string()))
        .cloned()
        .unwrap_or_else(|| checked_at.to_string())
}

/// What the next run needs in order to call this run's news old: every id
/// CardTrader listed, so a set that is still missing tomorrow is *still* missing
/// rather than newly so, and every highlighted id keeps the date it was first
/// reported.
fn next_state(
    prior: Option<&State>,
    highlighted: &[Delta],
    live_ids: &BTreeSet<i64>,
    checked_at: &str,
) -> State {
    let mut seen: BTreeSet<i64> = prior
        .map(|state| state.seen_expansion_ids.iter().copied().collect())
        .unwrap_or_default();
    seen.extend(live_ids.iter().copied());
    let mut first_seen = prior
        .map(|state| state.first_seen.clone())
        .unwrap_or_default();
    for row in highlighted {
        first_seen
            .entry(row.expansion_id.to_string())
            .or_insert_with(|| checked_at.to_string());
    }
    State {
        seen_expansion_ids: seen.into_iter().collect(),
        first_seen,
    }
}

/// A recently imported Pokémon set is still waiting on somebody when the catalog
/// cannot show it or the checkout has no mark for it.
fn integration_rows(
    live: &[LiveExpansion],
    db: &DbState,
    symbols: &BTreeSet<String>,
) -> Vec<IntegrationRow> {
    let mut rows: Vec<IntegrationRow> = Vec::new();
    for import in &db.recent {
        let projected = !db.unprojected.contains(&import.expansion_id);
        let has_symbol_file = symbols.contains(&expansion_slug(&import.name));
        if projected && has_symbol_file {
            continue;
        }
        // A raw row carries no code column of its own; the live CardTrader row is
        // where a code is defined.
        let code = if import.code.is_empty() {
            live.iter()
                .find(|row| row.id == import.expansion_id)
                .map(|row| row.code.clone())
                .unwrap_or_default()
        } else {
            import.code.clone()
        };
        rows.push(IntegrationRow {
            game: POKEMON.to_string(),
            expansion_id: import.expansion_id,
            code,
            name: import.name.clone(),
            created_at: import.created_at.clone(),
            projected,
            has_symbol_file,
        });
    }
    rows.sort_by(|left, right| right.expansion_id.cmp(&left.expansion_id));
    rows
}

/// The slug a set title gets on the CDN and in the repository: the same rule as
/// `refresh_marketplace_set_catalog_counts()` (`scripts/sql/098_…sql`) and `slugify`
/// of `scripts/check-new-set.py` — accents folded away, `&` read as " and ", every
/// other run of characters one `-`, none of them kept at either end.
pub fn expansion_slug(name: &str) -> String {
    let folded: String = name
        .nfkd()
        .filter(|ch| !('\u{0300}'..='\u{036f}').contains(ch))
        .collect();
    let lowered = folded.to_lowercase().replace('&', " and ");
    let mut out = String::with_capacity(lowered.len());
    let mut pending = false;
    for ch in lowered.chars() {
        if ch.is_ascii_alphanumeric() {
            if pending {
                out.push('-');
            }
            out.push(ch);
            pending = false;
        } else {
            pending = !out.is_empty();
        }
    }
    out
}

/// Which of these set titles already have a symbol file in the checkout. The desk
/// paints the CDN's `expansions/symbols/<slug>.{png,svg,webp}` and falls back to a
/// letter mark, so a set with none of the three is unfinished work.
pub fn symbol_slugs(repo: &Path, names: &[String]) -> BTreeSet<String> {
    names
        .iter()
        .map(|name| expansion_slug(name))
        .filter(|slug| !slug.is_empty() && has_symbol_file(repo, slug))
        .collect()
}

pub fn has_symbol_file(repo: &Path, slug: &str) -> bool {
    SYMBOL_EXTENSIONS.iter().any(|ext| {
        repo.join(SYMBOL_DIR)
            .join(format!("{slug}.{ext}"))
            .is_file()
    })
}

/// The read that answers "which expansion ids does this game's raw table know".
/// `table` is always one of [`GAMES`], never a caller's string.
pub fn known_ids_sql(table: &str) -> String {
    format!("SELECT DISTINCT expansion_id FROM {table} WHERE expansion_id IS NOT NULL;")
}

/// Pokémon expansions with no `pokoin_pokemon_expansions` row: imported, never
/// projected, so the catalog cannot show them.
pub fn unprojected_sql() -> String {
    format!(
        "SELECT e.expansion_id FROM {raw} e WHERE e.expansion_id IS NOT NULL \
         AND NOT EXISTS (SELECT 1 FROM {catalog} p WHERE p.name = e.name) \
         ORDER BY 1 DESC;",
        raw = GAMES[0].table,
        catalog = POKEMON_CATALOG,
    )
}

/// The Pokémon expansions imported inside the window, newest id first. `name` is
/// selected for its slug and `created_at` for the report; the code comes from the
/// live CardTrader row.
pub fn recent_sql(days: i64) -> String {
    format!(
        "SELECT expansion_id, created_at, name FROM {raw} WHERE expansion_id IS NOT NULL \
         AND created_at >= now() - interval '{days} days' ORDER BY 1 DESC;",
        raw = GAMES[0].table,
    )
}

/// `docker exec <container> psql -X -U pokoin_marketplace -d <db> -At
/// -v ON_ERROR_STOP=1 -c <sql>`: the reader the repository's own scripts use, with
/// no rc file read and no half-run statement.
pub fn docker_argv(container: &str, db: &str, sql: &str) -> Vec<String> {
    vec![
        "docker".to_string(),
        "exec".to_string(),
        container.to_string(),
        "psql".to_string(),
        "-X".to_string(),
        "-U".to_string(),
        PG_USER.to_string(),
        "-d".to_string(),
        db.to_string(),
        "-At".to_string(),
        "-v".to_string(),
        "ON_ERROR_STOP=1".to_string(),
        "-c".to_string(),
        sql.to_string(),
    ]
}

/// Run [`docker_argv`] locally, or over `ssh -o BatchMode=yes` when the writer
/// lives on another LAN host (e.g. `nes@192.168.178.47` after the nespc move).
pub fn psql_argv(host: Option<&str>, container: &str, db: &str, sql: &str) -> Vec<String> {
    let local = docker_argv(container, db, sql);
    let Some(remote) = host.map(str::trim).filter(|h| !h.is_empty()) else {
        return local;
    };
    let quoted = local
        .iter()
        .map(|arg| shell_quote(arg))
        .collect::<Vec<_>>()
        .join(" ");
    vec![
        "ssh".to_string(),
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "ConnectTimeout=20".to_string(),
        remote.to_string(),
        quoted,
    ]
}

/// One bridge request line: the protocol `scripts/cardtrader-fetch-bridge.py`
/// reads, one JSON object per line on stdin.
pub fn bridge_request_line(id: i64, path: &str) -> String {
    json!({ "id": id, "path": path, "params": {} }).to_string()
}

/// `ssh -o BatchMode=yes -o ConnectTimeout=20 <host> python3 -u -c '<script>'`.
/// The script travels as source because it is not installed on Oracle, and the
/// single quotes are what keep its `"` and `$` from reaching a remote shell.
pub fn ssh_argv(host: &str, script_source: &str) -> Vec<String> {
    vec![
        "ssh".to_string(),
        "-o".to_string(),
        "BatchMode=yes".to_string(),
        "-o".to_string(),
        "ConnectTimeout=20".to_string(),
        host.to_string(),
        format!("python3 -u -c {}", shell_quote(script_source)),
    ]
}

/// POSIX single quotes: everything inside is literal, and a literal `'` is spelled
/// `'\''`.
pub fn shell_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

/// The bridge's two replies, matched by request id. An `error` reply fails the whole
/// run: with no live list there is no delta to report, and a silent "nothing new"
/// would read as an all-clear.
pub fn bridge_replies(stdout: &str) -> Result<Live, String> {
    let mut answers: BTreeMap<i64, Value> = BTreeMap::new();
    for line in stdout.lines() {
        let Ok(value) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let Some(id) = as_i64(value.get("id")) else {
            continue;
        };
        if let Some(error) = value.get("error") {
            return Err(format!(
                "the CardTrader bridge answered request {id} with an error: {}",
                as_text(Some(error))
            ));
        }
        answers.insert(id, value);
    }
    let games = answers
        .get(&1)
        .ok_or("the CardTrader bridge sent no reply to its /games request")?;
    let expansions = answers
        .get(&2)
        .ok_or("the CardTrader bridge sent no reply to its /expansions request")?;
    Ok(Live {
        games: catalogue_rows(games),
        expansions: parse_expansions(expansions),
    })
}

/// A catalogue array, unwrapped the way the bridge's own callers do it.
pub fn parse_expansions(value: &Value) -> Vec<LiveExpansion> {
    catalogue_rows(value)
        .iter()
        .filter_map(expansion_from_value)
        .collect()
}

fn expansion_from_value(value: &Value) -> Option<LiveExpansion> {
    let id = as_i64(value.get("id"))?;
    let game_id = as_i64(value.get("game_id")).or_else(|| {
        value
            .get("game")
            .and_then(Value::as_object)
            .and_then(|game| as_i64(game.get("id").or_else(|| game.get("game_id"))))
    })?;
    Some(LiveExpansion {
        id,
        game_id,
        code: as_text(value.get("code")),
        name: as_text(value.get("name")),
    })
}

/// The rows of a reply: `{"id":n,"data":…}`, the payload being either the array
/// itself or the `{"array":[…]}` CardTrader wraps some lists in. The bridge relays
/// both shapes unchanged.
fn catalogue_rows(value: &Value) -> Vec<Value> {
    let payload = match value.get("data") {
        Some(inner) if !inner.is_null() => inner,
        _ => value,
    };
    if let Some(items) = payload.as_array() {
        return items.clone();
    }
    payload
        .get("array")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn as_i64(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn as_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// The offline database, for a deterministic run: the same three reads, as JSON.
pub fn snapshot_from_value(value: &Value) -> DbState {
    let mut out = DbState::default();
    if let Some(entries) = value.get("known_by_game").and_then(Value::as_object) {
        for (slug, ids) in entries {
            out.known.insert(slug.clone(), ids_of(Some(ids)));
        }
    }
    out.unprojected = ids_of(value.get("unprojected_pokemon"));
    if let Some(rows) = value.get("recent_pokemon").and_then(Value::as_array) {
        out.recent = rows
            .iter()
            .map(|row| RecentImport {
                expansion_id: as_i64(row.get("expansion_id")).unwrap_or(0),
                code: as_text(row.get("code")),
                name: as_text(row.get("name")),
                created_at: as_text(row.get("created_at")),
            })
            .collect();
    }
    out
}

fn ids_of(value: Option<&Value>) -> Vec<i64> {
    value
        .and_then(Value::as_array)
        .map_or_else(Vec::new, |rows| {
            rows.iter().filter_map(|v| as_i64(Some(v))).collect()
        })
}

/// `-At` lines to ids. A line that is not a number is not an id and is dropped
/// rather than guessed at: `psql` reports its own failures on stderr.
pub fn parse_ids(stdout: &str) -> Vec<i64> {
    stdout
        .lines()
        .filter_map(|line| line.trim().parse::<i64>().ok())
        .collect()
}

/// `expansion_id|created_at|name` — the name is last because it is the one field
/// that could hold the separator, and `splitn` gives it whatever is left over.
pub fn parse_recent(stdout: &str) -> Vec<RecentImport> {
    let mut rows = Vec::new();
    for line in stdout.lines() {
        let mut parts = line.splitn(3, '|');
        let (Some(id), Some(created_at), Some(name)) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Ok(expansion_id) = id.trim().parse::<i64>() else {
            continue;
        };
        rows.push(RecentImport {
            expansion_id,
            code: String::new(),
            name: name.trim().to_string(),
            created_at: created_at.trim().to_string(),
        });
    }
    rows
}

// ---------------------------------------------------------------------------
// the reads
// ---------------------------------------------------------------------------

/// A tracked game CardTrader no longer lists is worth one error line: the check
/// would otherwise report that game as "nothing new" forever. A `/games` reply that
/// was never asked for (a `--from-file` of expansions alone) says nothing at all.
pub fn merge_missing_games(errors: &mut BTreeMap<String, String>, games: &[Game], live: &[Value]) {
    if live.is_empty() {
        return;
    }
    let listed: BTreeSet<i64> = live
        .iter()
        .filter_map(|row| as_i64(row.get("id")))
        .collect();
    for game in games {
        if !listed.contains(&game.id) {
            errors
                .entry(game.slug.to_string())
                .or_insert_with(|| format!("CardTrader /games lists no game {}", game.id));
        }
    }
}

fn push_error(errors: &mut BTreeMap<String, String>, slug: &str, message: &str) {
    match errors.get_mut(slug) {
        Some(existing) => existing.push_str(&format!("; {message}")),
        None => {
            errors.insert(slug.to_string(), message.to_string());
        }
    }
}

fn read_db_state(options: &Options, games: &[Game]) -> Result<DbState, String> {
    if let Some(path) = &options.db_snapshot {
        return read_json(path).map(|value| snapshot_from_value(&value));
    }
    let mut out = DbState::default();
    for game in games {
        match psql_stdout(
            options.db_host.as_deref(),
            &options.db_container,
            game.db,
            &known_ids_sql(game.table),
        ) {
            Ok(stdout) => {
                out.known.insert(game.slug.to_string(), parse_ids(&stdout));
            }
            Err(error) => {
                out.errors.insert(game.slug.to_string(), error);
            }
        }
        if game.slug != POKEMON {
            continue;
        }
        match psql_stdout(
            options.db_host.as_deref(),
            &options.db_container,
            game.db,
            &unprojected_sql(),
        ) {
            Ok(stdout) => out.unprojected = parse_ids(&stdout),
            Err(error) => push_error(&mut out.errors, game.slug, &format!("projection: {error}")),
        }
        match psql_stdout(
            options.db_host.as_deref(),
            &options.db_container,
            game.db,
            &recent_sql(options.recent_days),
        ) {
            Ok(stdout) => out.recent = parse_recent(&stdout),
            Err(error) => push_error(
                &mut out.errors,
                game.slug,
                &format!("recent imports: {error}"),
            ),
        }
    }
    Ok(out)
}

fn psql_stdout(host: Option<&str>, container: &str, db: &str, sql: &str) -> Result<String, String> {
    let (code, stdout, stderr) = capture(&psql_argv(host, container, db, sql))?;
    if code != 0 {
        return Err(format!(
            "psql on {container}/{db} exited {code}: {}",
            last_line(&stderr)
        ));
    }
    Ok(stdout)
}

fn capture(argv: &[String]) -> Result<(i32, String, String), String> {
    let Some((program, args)) = argv.split_first() else {
        return Err("nothing to run".to_string());
    };
    let output = OsCommand::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("cannot start {program}: {error}"))?;
    Ok((
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

/// The last non-empty line, cut short: a psql or ssh failure explains itself on its
/// last line, and a whole traceback inside a report row is noise.
fn last_line(text: &str) -> String {
    let line = text.trim().lines().last().unwrap_or_default().trim();
    let cut: String = line.chars().take(300).collect();
    if cut.is_empty() {
        "no message".to_string()
    } else if cut.chars().count() < line.chars().count() {
        format!("{cut}…")
    } else {
        cut
    }
}

/// A relative bridge path belongs to the checkout, the same way `--repo` carries the
/// nightly's scripts.
pub fn bridge_script_path(repo: &Path, script: &Path) -> PathBuf {
    if script.is_absolute() {
        return script.to_path_buf();
    }
    repo.join(script)
}

fn read_json(path: &Path) -> Result<Value, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    serde_json::from_str(&raw).map_err(|error| format!("{} is not JSON: {error}", path.display()))
}

fn fetch_live(options: &Options) -> Result<Live, String> {
    if let Some(path) = &options.from_file {
        let value = read_json(path)?;
        if value.is_array() {
            return Ok(Live {
                games: Vec::new(),
                expansions: parse_expansions(&value),
            });
        }
        let games = value.get("games").map(catalogue_rows).unwrap_or_default();
        let expansions = value
            .get("expansions")
            .map(parse_expansions)
            .unwrap_or_default();
        if expansions.is_empty() {
            return Err(format!(
                "{} holds no CardTrader expansions: it must be an array of them, or an \
                 object with an \"expansions\" key",
                path.display()
            ));
        }
        return Ok(Live { games, expansions });
    }
    let script = bridge_script_path(&options.repo, &options.bridge_script);
    let source = std::fs::read_to_string(&script).map_err(|error| {
        format!(
            "cannot read the bridge script {}: {error}",
            script.display()
        )
    })?;
    if source.trim().is_empty() {
        return Err(format!("{} is empty", script.display()));
    }
    let argv = ssh_argv(&options.bridge_host, &source);
    let mut child = OsCommand::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot start {}: {error}", argv[0]))?;
    {
        let stdin = child
            .stdin
            .as_mut()
            .ok_or("cannot write to the CardTrader bridge")?;
        for line in [
            bridge_request_line(1, "/games"),
            bridge_request_line(2, "/expansions"),
        ] {
            stdin
                .write_all(line.as_bytes())
                .and_then(|()| stdin.write_all(b"\n"))
                .map_err(|error| format!("cannot ask the CardTrader bridge: {error}"))?;
        }
    }
    // Closing the write half is what tells the bridge there are no more requests, so
    // it answers both and exits instead of waiting for a third.
    drop(child.stdin.take());
    let output = child
        .wait_with_output()
        .map_err(|error| format!("the CardTrader bridge died: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "ssh to {} exited {}: {}",
            options.bridge_host,
            output.status.code().unwrap_or(-1),
            last_line(&String::from_utf8_lossy(&output.stderr))
        ));
    }
    bridge_replies(&String::from_utf8_lossy(&output.stdout))
}

// ---------------------------------------------------------------------------
// the state file
// ---------------------------------------------------------------------------

/// `--state`, or the user's own state directory. An unset `HOME` is an error rather
/// than a surprise file in whatever directory the tool happened to start in.
pub fn default_state_path() -> Result<PathBuf, String> {
    let home =
        std::env::var("HOME").map_err(|_| "HOME is not set: pass --state FILE".to_string())?;
    Ok(Path::new(&home)
        .join(".local/state/pokoin-newset")
        .join("upstream-state.json"))
}

/// The previous state, or `None` when there is no file yet: that absence is what a
/// first run *is*, and it is the only way [`build_report`] learns one.
pub fn read_state(path: &Path) -> Result<Option<State>, String> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let value = serde_json::from_str::<Value>(&raw).map_err(|error| {
        format!(
            "{} is not JSON ({error}), so no delta can be trusted: repair or remove it",
            path.display()
        )
    })?;
    serde_json::from_value(value)
        .map(Some)
        .map_err(|error| format!("{} is not an upstream state file: {error}", path.display()))
}

/// Write it through one temporary file and rename, so a run that dies halfway leaves
/// the old state intact: a truncated state reads as a first run, and a first run
/// re-announces every set the old one had already handed off.
pub fn write_state(path: &Path, state: &State) -> Result<(), String> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let mut temp = path.as_os_str().to_os_string();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    let body = serde_json::to_string_pretty(state)
        .map_err(|error| format!("cannot encode the upstream state: {error}"))?;
    std::fs::write(&temp, format!("{body}\n"))
        .map_err(|error| format!("cannot write {}: {error}", temp.display()))?;
    std::fs::rename(&temp, path).map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        format!(
            "cannot move {} onto {}: {error}",
            temp.display(),
            path.display()
        )
    })
}

// ---------------------------------------------------------------------------
// the two prints
// ---------------------------------------------------------------------------

pub fn report_json(report: &Report) -> String {
    let payload = json!({
        "schema_version": SCHEMA_VERSION,
        "checked_at": report.checked_at,
        "fingerprint": report.fingerprint,
        "first_run": report.first_run,
        "total_live_expansions": report.total_live_expansions,
        "games": report.games.iter().map(game_json).collect::<Vec<Value>>(),
        "new_since_last_check": report
            .new_since_last_check
            .iter()
            .map(delta_json)
            .collect::<Vec<Value>>(),
        "recent_missing": report
            .recent_missing
            .iter()
            .map(delta_json)
            .collect::<Vec<Value>>(),
        "missing_from_db": report
            .missing_from_db
            .iter()
            .map(delta_json)
            .collect::<Vec<Value>>(),
        "needs_integration": report
            .needs_integration
            .iter()
            .map(integration_json)
            .collect::<Vec<Value>>(),
        "seen_expansion_ids": report.state.seen_expansion_ids,
        "first_seen": report.state.first_seen,
    });
    let body = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    format!("{body}\n")
}

fn game_json(row: &GameReport) -> Value {
    json!({
        "game": row.game,
        "game_id": row.game_id,
        "db": row.db,
        "live_count": row.live_count,
        "db_count": row.db_count,
        "missing_count": row.missing_count,
        "new_count": row.new_count,
        "error": row.error,
    })
}

fn delta_json(row: &Delta) -> Value {
    json!({
        "game": row.game,
        "game_id": row.game_id,
        "expansion_id": row.expansion_id,
        "code": row.code,
        "name": row.name,
        "first_seen_at": row.first_seen_at,
        "in_db": row.in_db,
    })
}

fn integration_json(row: &IntegrationRow) -> Value {
    json!({
        "game": row.game,
        "expansion_id": row.expansion_id,
        "code": row.code,
        "name": row.name,
        "created_at": row.created_at,
        "projected": row.projected,
        "has_symbol_file": row.has_symbol_file,
    })
}

/// The concise reading of one report: one line of totals, one line per game with
/// anything to say, then the rows themselves.
pub fn summary(report: &Report) -> String {
    let missing = report
        .games
        .iter()
        .map(|row| row.missing_count)
        .sum::<usize>();
    let highlighted = report.highlighted();
    let label = if report.first_run { "recent" } else { "new" };
    let mut out = format!(
        "newset upstream: checked={} games={} live={} missing={} {label}={} first_run={} \
         fingerprint={}\n",
        report.checked_at,
        report.games.len(),
        report.total_live_expansions,
        missing,
        highlighted.len(),
        report.first_run,
        report.fingerprint,
    );
    for row in &report.games {
        if row.error.is_none() && row.missing_count == 0 && row.new_count == 0 {
            continue;
        }
        out.push_str(&format!(
            "  {:<18} live={:>5} db={:>5} missing={:>4} new={:>3}{}\n",
            row.game,
            row.live_count,
            row.db_count,
            row.missing_count,
            row.new_count,
            row.error
                .as_deref()
                .map_or_else(String::new, |error| format!(" error={error}")),
        ));
    }
    for row in highlighted.iter().take(SUMMARY_ROWS) {
        out.push_str(&format!(
            "  {label}: {} {} \"{}\" ({})\n",
            row.expansion_id, row.code, row.name, row.game
        ));
    }
    if highlighted.len() > SUMMARY_ROWS {
        out.push_str(&format!(
            "  {label}: … and {} more\n",
            highlighted.len() - SUMMARY_ROWS
        ));
    }
    for row in report.needs_integration.iter().take(SUMMARY_ROWS) {
        out.push_str(&format!(
            "  integrate: {} {} \"{}\" projected={} symbol={}\n",
            row.expansion_id, row.code, row.name, row.projected, row.has_symbol_file
        ));
    }
    if report.needs_integration.len() > SUMMARY_ROWS {
        out.push_str(&format!(
            "  integrate: … and {} more\n",
            report.needs_integration.len() - SUMMARY_ROWS
        ));
    }
    out
}

fn now_stamp() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// One read-only check: read, compare, print, and (when told) file the state.
pub fn run(options: &Options) -> Result<i32, String> {
    let checked_at = now_stamp();
    let games = tracked_games(options.pokemon_only);
    let state_path = match &options.state {
        Some(path) => path.clone(),
        None => default_state_path()?,
    };
    let prior = read_state(&state_path)?;
    let live = fetch_live(options)?;
    let mut db = read_db_state(options, &games)?;
    merge_missing_games(&mut db.errors, &games, &live.games);
    let names: Vec<String> = db.recent.iter().map(|row| row.name.clone()).collect();
    let symbols = symbol_slugs(&options.repo, &names);
    let report = build_report(
        &live.expansions,
        &games,
        &db,
        prior.as_ref(),
        &symbols,
        &checked_at,
    );
    if options.write_state {
        write_state(&state_path, &report.state)?;
    }
    if options.json {
        print!("{}", report_json(&report));
    } else {
        print!("{}", summary(&report));
        println!(
            "newset upstream: state={} written={}",
            state_path.display(),
            options.write_state
        );
    }
    // A run that could not read a single game has reported nothing, whatever its
    // lists say: that is the one case a caller must not read as "all caught up".
    Ok(if report.games.iter().all(|row| row.error.is_some()) {
        1
    } else {
        0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-15T23:00:00Z";

    fn live(id: i64, game_id: i64, code: &str, name: &str) -> LiveExpansion {
        LiveExpansion {
            id,
            game_id,
            code: code.to_string(),
            name: name.to_string(),
        }
    }

    fn snapshot(pokemon: &[i64], one_piece: &[i64]) -> DbState {
        let mut db = DbState::default();
        db.known.insert("pokemon".to_string(), pokemon.to_vec());
        db.known.insert("one_piece".to_string(), one_piece.to_vec());
        db
    }

    /// CardTrader today: three Pokémon sets we do not hold (4962, 4959, 4948), one
    /// we do (4946), one ancient set no table ever held (4200), and the One Piece
    /// pair 5101 new / 5100 held.
    fn book() -> Vec<LiveExpansion> {
        vec![
            live(4962, 5, "cm1d", "Mega Sky Streak"),
            live(4959, 5, "cm1c", "Mega Spectral Tides"),
            live(4948, 5, "val", "Pokémon TCG Valentine's Box"),
            live(4946, 5, "old", "An Old Promo Set"),
            live(4200, 5, "xy9p", "An Ancient Promotional"),
            live(5101, 15, "op10", "A New Hero"),
            live(5100, 15, "op9", "The One Already Held"),
        ]
    }

    fn two_games() -> Vec<Game> {
        vec![GAMES[0], GAMES[1]]
    }

    fn ids(rows: &[Delta]) -> Vec<i64> {
        rows.iter().map(|row| row.expansion_id).collect()
    }

    #[test]
    fn the_sixteen_cardtrader_games_are_the_ones_the_docs_list() {
        assert_eq!(GAMES.len(), 16);
        assert_eq!(GAMES[0].slug, POKEMON);
        assert_eq!(GAMES[0].id, 5);
        assert_eq!(GAMES[0].db, "pokoin_marketplace");
        assert_eq!(GAMES[0].table, "public.cardtrader_pokemon_expansions");
        for game in &GAMES[1..] {
            assert_eq!(game.db, format!("pokoin_{}", game.slug), "{}", game.slug);
            assert_eq!(
                game.table,
                format!("marketplace_{}.cardtrader_blueprints", game.slug),
                "{}",
                game.slug
            );
        }
        let by_id: BTreeSet<i64> = GAMES.iter().map(|game| game.id).collect();
        assert_eq!(
            by_id,
            [1, 4, 5, 6, 8, 9, 10, 15, 18, 20, 21, 22, 23, 24, 26, 27]
                .iter()
                .copied()
                .collect::<BTreeSet<i64>>()
        );
        // Family C is Cardmarket-sourced: no CardTrader expansions to be behind on.
        assert!(!GAMES.iter().any(|game| game.slug.contains("final_fantasy")));
        assert_eq!(tracked_games(false).len(), 16);
        assert_eq!(
            tracked_games(true),
            vec![GAMES[0]],
            "--pokemon-only checks game 5 alone"
        );
    }

    #[test]
    fn a_first_run_highlights_only_the_recent_missing_ids() {
        // The newest id anywhere is 5100, so the window starts at 4950: 4962 and
        // 4959 are news, while 4948 and the 4200 promo are missing but not *newly*
        // released. Without the window a first run would shout about every
        // 0-blueprint set CardTrader has ever filed.
        let db = snapshot(&[4940, 4946], &[5100]);
        let report = build_report(&book(), &two_games(), &db, None, &BTreeSet::new(), NOW);
        assert!(report.first_run);
        assert!(report.new_since_last_check.is_empty());
        assert_eq!(ids(&report.recent_missing), vec![5101, 4962, 4959]);
        assert_eq!(report.games[0].new_count, 2);
        assert_eq!(report.games[1].new_count, 1);
        assert_eq!(recent_threshold(5100), 4950);
        // The window's own edges, and what a reader that knows nothing gets.
        assert!(flagged_new(4812, None, 4962), "4812 is the window's floor");
        assert!(!flagged_new(4811, None, 4962), "one below it is not");
        assert!(
            !flagged_new(4200, None, 4962),
            "an ancient promo id is not news"
        );
        assert!(
            flagged_new(1, None, 0),
            "with no ids known at all, nothing is old"
        );
    }

    #[test]
    fn a_second_run_highlights_only_the_ids_the_last_run_never_saw() {
        let prior = State {
            seen_expansion_ids: vec![4200, 4946, 4948, 4959, 4962, 5100, 5101],
            first_seen: BTreeMap::from([("4959".to_string(), "2026-12-01T00:00:00Z".to_string())]),
        };
        // 4963 appeared at CardTrader since that check; 4962 is still missing from
        // the database but was already reported, so it is not news twice.
        let mut rows = book();
        rows.push(live(4963, 5, "cm1e", "Mega Dawn Deck"));
        let db = snapshot(&[4940, 4946], &[5100]);
        let report = build_report(
            &rows,
            &two_games(),
            &db,
            Some(&prior),
            &BTreeSet::new(),
            NOW,
        );
        assert!(!report.first_run);
        assert!(report.recent_missing.is_empty());
        assert_eq!(ids(&report.new_since_last_check), vec![4963]);
        assert_eq!(report.new_since_last_check[0].code, "cm1e");
        assert_eq!(report.new_since_last_check[0].first_seen_at, NOW);
        assert_eq!(report.games[0].new_count, 1);
        assert_eq!(report.games[1].new_count, 0);
        // A set that is still missing tomorrow keeps the date it was first seen.
        assert_eq!(
            report.state.first_seen.get("4959").map(String::as_str),
            Some("2026-12-01T00:00:00Z"),
            "the previous first_seen is kept, not rewritten"
        );
        assert_eq!(
            report.state.first_seen.get("4963").map(String::as_str),
            Some(NOW)
        );
        assert!(report.state.seen_expansion_ids.contains(&4963));
    }

    #[test]
    fn every_missing_id_is_listed_whatever_the_run_number() {
        let prior = State {
            seen_expansion_ids: vec![4200, 4946, 4948, 4959, 4962, 5100, 5101],
            first_seen: BTreeMap::new(),
        };
        let db = snapshot(&[4940, 4946], &[5100]);
        let report = build_report(
            &book(),
            &two_games(),
            &db,
            Some(&prior),
            &BTreeSet::new(),
            NOW,
        );
        assert!(report.new_since_last_check.is_empty(), "all seen");
        // Nothing is dropped from the full list because it was not "new".
        assert_eq!(
            ids(&report.missing_from_db),
            vec![5101, 4962, 4959, 4948, 4200]
        );
        assert_eq!(report.missing_from_db[0].game, "one_piece");
        assert_eq!(report.missing_from_db[1].game, POKEMON);
        assert_eq!(report.missing_from_db[1].game_id, 5);
        assert!(report
            .missing_from_db
            .iter()
            .all(|row| !row.in_db && !row.first_seen_at.is_empty()));
        assert_eq!(report.games[0].missing_count, 4);
        assert_eq!(report.games[0].live_count, 5);
        assert_eq!(report.games[0].db_count, 2);
        assert_eq!(report.games[1].missing_count, 1);
        assert_eq!(report.games[1].db_count, 1);
        assert_eq!(report.total_live_expansions, 7);
        // The state now holds every id CardTrader listed, sorted and without repeats.
        assert_eq!(
            report.state.seen_expansion_ids,
            vec![4200, 4946, 4948, 4959, 4962, 5100, 5101]
        );
    }

    #[test]
    fn the_highlighted_rows_are_in_one_list_or_the_other_never_both() {
        let db = snapshot(&[4940, 4946], &[5100]);
        for prior in [None, Some(State::default())] {
            let report = build_report(
                &book(),
                &two_games(),
                &db,
                prior.as_ref(),
                &BTreeSet::new(),
                NOW,
            );
            assert_eq!(report.first_run, prior.is_none());
            assert!(
                report.new_since_last_check.is_empty() || report.recent_missing.is_empty(),
                "a run fills one list, never both"
            );
            assert_eq!(
                report.highlighted().len(),
                report.new_since_last_check.len() + report.recent_missing.len()
            );
            assert!(!report.highlighted().is_empty(), "the book has news");
            // Highlighted rows are the missing rows, so `missing_from_db` covers them.
            for row in report.highlighted() {
                assert!(report
                    .missing_from_db
                    .iter()
                    .any(|other| other.expansion_id == row.expansion_id && other.game == row.game));
            }
        }
    }

    #[test]
    fn a_game_the_writer_cannot_answer_is_reported_and_not_fatal() {
        let mut db = snapshot(&[4940, 4946], &[]);
        db.errors.insert(
            "one_piece".to_string(),
            "psql exited 2: database does not exist".to_string(),
        );
        let report = build_report(&book(), &two_games(), &db, None, &BTreeSet::new(), NOW);
        assert_eq!(report.games[1].db_count, 0);
        assert_eq!(
            report.games[1].error.as_deref(),
            Some("psql exited 2: database does not exist")
        );
        assert!(report.games[0].error.is_none(), "Pokémon answered");
        // A game whose DB read failed is reported via `error` and never emits false
        // missing/new deltas; only healthy games (Pokémon) contribute rows.
        assert_eq!(report.games[1].missing_count, 0);
        assert_eq!(ids(&report.recent_missing), vec![4962, 4959, 4948]);
        // A run in which *nothing* answered is the one case that is not a report.
        let mut all = DbState::default();
        for game in &GAMES {
            all.errors
                .insert(game.slug.to_string(), "container not running".to_string());
        }
        let dead = build_report(&book(), &GAMES, &all, None, &BTreeSet::new(), NOW);
        assert!(dead.games.iter().all(|row| row.error.is_some()));
    }

    #[test]
    fn a_tracked_game_cardtrader_no_longer_lists_is_named() {
        let listed = vec![json!({"id": 5}), json!({"id": 15})];
        let mut both = BTreeMap::new();
        merge_missing_games(&mut both, &two_games(), &listed);
        assert!(both.is_empty(), "both games are live");
        // No /games reply at all (--from-file with expansions only) says nothing.
        let mut quiet = BTreeMap::new();
        merge_missing_games(&mut quiet, &two_games(), &[]);
        assert!(quiet.is_empty(), "an unread reply is not an error");
        let mut gone = BTreeMap::new();
        merge_missing_games(&mut gone, &two_games(), &[json!({"id": 5})]);
        assert_eq!(
            gone.get("one_piece").map(String::as_str),
            Some("CardTrader /games lists no game 15")
        );
        // The reason the database read gave is the better one and stays.
        let mut held = BTreeMap::from([("one_piece".to_string(), "psql exited 1".to_string())]);
        merge_missing_games(&mut held, &two_games(), &[json!({"id": 5})]);
        assert_eq!(
            held.get("one_piece").map(String::as_str),
            Some("psql exited 1")
        );
    }

    #[test]
    fn a_recent_set_waits_for_integration_until_it_is_projected_and_marked() {
        let mut db = snapshot(&[4940], &[]);
        db.recent = vec![
            RecentImport {
                expansion_id: 4948,
                code: String::new(),
                name: "Pokémon TCG Valentine's Box".to_string(),
                created_at: "2026-12-10T00:00:00Z".to_string(),
            },
            RecentImport {
                expansion_id: 4947,
                code: "sv9".to_string(),
                name: "Storm Emeralda".to_string(),
                created_at: "2026-12-09T00:00:00Z".to_string(),
            },
            RecentImport {
                expansion_id: 4946,
                code: "ok".to_string(),
                name: "Already Shown".to_string(),
                created_at: "2026-12-08T00:00:00Z".to_string(),
            },
        ];
        // 4948 has no raw→catalog projection; 4947 is projected but has no mark in
        // the checkout; 4946 has both and is therefore nobody's work.
        db.unprojected = vec![4948];
        let symbols = BTreeSet::from(["already-shown".to_string()]);
        let report = build_report(&book(), &two_games(), &db, None, &symbols, NOW);
        let rows = &report.needs_integration;
        assert_eq!(
            rows.iter()
                .map(|row| row.expansion_id)
                .collect::<Vec<i64>>(),
            vec![4948, 4947]
        );
        assert!(!rows[0].projected, "4948 is not in the catalog");
        assert!(!rows[0].has_symbol_file);
        // The code the import row did not carry comes from the live CardTrader row.
        assert_eq!(rows[0].code, "val");
        assert_eq!(rows[0].name, "Pokémon TCG Valentine's Box");
        assert_eq!(rows[0].game, POKEMON);
        assert_eq!(rows[0].created_at, "2026-12-10T00:00:00Z");
        assert!(rows[1].projected, "4947 is in the catalog");
        assert!(!rows[1].has_symbol_file, "4947 has no mark in the checkout");
        assert_eq!(rows[1].code, "sv9", "the row's own code wins");
    }

    #[test]
    fn a_set_title_becomes_the_slug_the_cdn_and_the_checkout_use() {
        assert_eq!(expansion_slug("Delta Reign"), "delta-reign");
        assert_eq!(
            expansion_slug("Pokémon Center Large Size Pikachu & Friends Collection"),
            "pokemon-center-large-size-pikachu-and-friends-collection"
        );
        assert_eq!(
            expansion_slug("EB-05: Heroines Edition Vol.2"),
            "eb-05-heroines-edition-vol-2"
        );
        assert_eq!(
            expansion_slug("  — Messy —  "),
            "messy",
            "marks at either end go"
        );
        assert_eq!(expansion_slug("Sword & Shield"), "sword-and-shield");
        assert_eq!(expansion_slug(""), "");
        assert_eq!(SYMBOL_DIR, "market/public/expansion-symbols");
        let dir = Scratch::new("symbols");
        std::fs::create_dir_all(dir.path.join(SYMBOL_DIR)).unwrap();
        std::fs::write(dir.path.join(SYMBOL_DIR).join("delta-reign.svg"), "x").unwrap();
        assert!(has_symbol_file(&dir.path, "delta-reign"), "svg counts");
        assert!(!has_symbol_file(&dir.path, "mega-sky-streak"));
        let names = vec![
            "Delta Reign".to_string(),
            "Mega Sky Streak".to_string(),
            "".to_string(),
        ];
        assert_eq!(
            symbol_slugs(&dir.path, &names),
            BTreeSet::from(["delta-reign".to_string()]),
            "a titleless row is not a symbol"
        );
    }

    #[test]
    fn the_fingerprint_follows_the_highlighted_rows_alone() {
        let db = snapshot(&[4940, 4946], &[5100]);
        let first = build_report(&book(), &two_games(), &db, None, &BTreeSet::new(), NOW);
        let again = build_report(&book(), &two_games(), &db, None, &BTreeSet::new(), NOW);
        assert_eq!(
            first.fingerprint, again.fingerprint,
            "the same news is the same string"
        );
        assert_eq!(first.fingerprint.len(), 16, "FNV-1a/64 in hex");
        // A different set of highlighted rows is a different report.
        let mut rows = book();
        rows.push(live(4963, 5, "cm1e", "Mega Dawn Deck"));
        let more = build_report(&rows, &two_games(), &db, None, &BTreeSet::new(), NOW);
        assert_ne!(first.fingerprint, more.fingerprint);
        // The order the rows arrived in does not matter: the pairs are sorted first.
        let mut shuffled = book();
        shuffled.reverse();
        let back = build_report(&shuffled, &two_games(), &db, None, &BTreeSet::new(), NOW);
        assert_eq!(first.fingerprint, back.fingerprint);
        assert_eq!(fingerprint(&[]), fingerprint(&[]));
        assert_ne!(fingerprint(&[]), first.fingerprint);
    }

    #[test]
    fn psql_argv_wraps_with_ssh_when_db_host_is_set() {
        let local = psql_argv(None, "pg", "pokoin_marketplace", "SELECT 1;");
        assert_eq!(local[0], "docker");
        let remote = psql_argv(
            Some("nes@192.168.178.47"),
            "pg",
            "pokoin_marketplace",
            "SELECT 1;",
        );
        assert_eq!(remote[0], "ssh");
        assert_eq!(remote[5], "nes@192.168.178.47");
        assert!(remote[6].contains("docker") && remote[6].contains("SELECT 1;"));
    }

    #[test]
    fn the_bridge_protocol_is_two_numbered_requests_and_two_answers() {
        assert_eq!(
            bridge_request_line(1, "/games"),
            r#"{"id":1,"path":"/games","params":{}}"#
        );
        assert_eq!(
            bridge_request_line(2, "/expansions"),
            r#"{"id":2,"path":"/expansions","params":{}}"#
        );
        let argv = ssh_argv(DEFAULT_BRIDGE_HOST, "print('hi')");
        let head: Vec<&str> = argv[..6].iter().map(String::as_str).collect();
        assert_eq!(
            head,
            vec![
                "ssh",
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=20",
                DEFAULT_BRIDGE_HOST
            ]
        );
        assert_eq!(
            argv[6], r#"python3 -u -c 'print('\''hi'\'')'"#,
            "the script is quoted so no remote shell sees its punctuation"
        );
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), r#"'it'\''s'"#);
        assert_eq!(shell_quote(""), "''");
        assert_eq!(
            bridge_script_path(Path::new("/repo"), Path::new("scripts/bridge.py")),
            PathBuf::from("/repo/scripts/bridge.py"),
            "a relative --bridge-script is the checkout's"
        );
        assert_eq!(
            bridge_script_path(Path::new("/repo"), Path::new("/opt/bridge.py")),
            PathBuf::from("/opt/bridge.py")
        );
    }

    #[test]
    fn the_bridge_answers_are_matched_by_id_and_an_error_is_fatal() {
        let stdout = concat!(
            "{\"id\":2,\"data\":[{\"id\":4959,\"game_id\":5,\"code\":\"cm1c\",\"name\":\"Mega Spectral Tides\"}]}\n",
            "{\"id\":1,\"data\":{\"array\":[{\"id\":5,\"name\":\"Pokemon\"}]}}\n",
        );
        let live = bridge_replies(stdout).expect("two replies");
        assert_eq!(live.expansions.len(), 1);
        assert_eq!(live.expansions[0].id, 4959);
        assert_eq!(live.games.len(), 1);
        // A reply that says `error` fails the run rather than reporting a clean
        // "nothing new".
        let bad = bridge_replies("{\"id\":2,\"error\":\"HTTPError: 401\"}\n{\"id\":1,\"data\":[]}");
        let error = bad.unwrap_err();
        assert!(
            error.contains("/expansions") || error.contains("request 2"),
            "{error}"
        );
        assert!(error.contains("401"), "{error}");
        assert!(bridge_replies("").unwrap_err().contains("/games"));
        assert!(bridge_replies("{\"id\":2,\"data\":[]}")
            .unwrap_err()
            .contains("/games"));
        // Text that is not a reply at all is ignored, not guessed at.
        assert!(bridge_replies(
            "warning: something\n{\"id\":1,\"data\":[]}\n{\"id\":2,\"data\":[]}"
        )
        .expect("only the replies count")
        .expansions
        .is_empty());
    }

    #[test]
    fn a_live_row_is_read_whatever_shape_cardtrader_sent_it_in() {
        let wrapped = json!({"array": [{"id": "7", "game_id": "5", "name": "X"}]});
        assert_eq!(
            parse_expansions(&wrapped),
            vec![LiveExpansion {
                id: 7,
                game_id: 5,
                code: String::new(),
                name: "X".to_string()
            }],
            "ids arrive as strings sometimes, and a promo has no code"
        );
        assert_eq!(
            parse_expansions(&json!([{"id": 8, "game": {"id": 15}}]))[0].game_id,
            15
        );
        assert_eq!(
            parse_expansions(&json!({"data": [{"id": 9, "game_id": 5}]}))[0].id,
            9
        );
        assert!(parse_expansions(&json!([{"name": "no id"}])).is_empty());
        assert!(parse_expansions(&json!([])).is_empty());
        assert!(parse_expansions(&json!(null)).is_empty());
    }

    #[test]
    fn the_reads_are_the_ones_the_raw_tables_answer() {
        assert_eq!(
            known_ids_sql("marketplace_magic.cardtrader_blueprints"),
            "SELECT DISTINCT expansion_id FROM marketplace_magic.cardtrader_blueprints \
             WHERE expansion_id IS NOT NULL;"
        );
        let unprojected = unprojected_sql();
        assert!(unprojected.contains("public.cardtrader_pokemon_expansions"));
        assert!(unprojected.contains(POKEMON_CATALOG));
        // The catalog is keyed by name, so the join is on the title.
        assert!(unprojected.contains("p.name = e.name"), "{unprojected}");
        let recent = recent_sql(14);
        assert!(recent.contains("interval '14 days'"), "{recent}");
        assert!(recent.contains("ORDER BY 1 DESC"), "{recent}");
        let argv = docker_argv(DEFAULT_DB_CONTAINER, "pokoin_magic", "select 1");
        assert_eq!(argv[0], "docker");
        assert_eq!(argv[1], "exec");
        assert_eq!(argv[2], DEFAULT_DB_CONTAINER);
        let tail: Vec<&str> = argv[3..].iter().map(String::as_str).collect();
        assert_eq!(
            tail,
            vec![
                "psql",
                "-X",
                "-U",
                "pokoin_marketplace",
                "-d",
                "pokoin_magic",
                "-At",
                "-v",
                "ON_ERROR_STOP=1",
                "-c",
                "select 1"
            ]
        );
        assert_eq!(parse_ids("4959\n 4962 \nnope\n\n"), vec![4959, 4962]);
        let rows = parse_recent("4948|2026-12-10 00:00:00+00|Pokémon TCG Valentine's Box");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].expansion_id, 4948);
        assert_eq!(rows[0].name, "Pokémon TCG Valentine's Box");
        assert!(
            rows[0].created_at.starts_with("2026-12-10"),
            "{:?}",
            rows[0]
        );
        assert!(parse_recent("x|y|z").is_empty());
        assert_eq!(
            last_line("a\n\n  PSQLException: death \n"),
            "PSQLException: death"
        );
        assert_eq!(last_line(""), "no message");
    }

    #[test]
    fn the_snapshot_file_is_the_offline_database() {
        let value: Value = serde_json::from_str(
            r#"{"known_by_game": {"pokemon": [4940, 4946], "magic": []},
                "unprojected_pokemon": [4948],
                "recent_pokemon": [{"expansion_id": 4948, "code": "val",
                                    "name": "Valentine", "created_at": "2026-12-10T00:00:00Z"}]}"#,
        )
        .unwrap();
        let db = snapshot_from_value(&value);
        assert_eq!(db.known["pokemon"], vec![4940, 4946]);
        assert!(db.known.contains_key("magic"));
        assert_eq!(db.unprojected, vec![4948]);
        assert_eq!(db.recent.len(), 1);
        assert_eq!(db.recent[0].code, "val");
        assert!(db.errors.is_empty());
        // An absent key is an empty read, not a crash: a snapshot written by hand to
        // answer one question need not answer the others.
        let bare = snapshot_from_value(&json!({}));
        assert!(bare.known.is_empty() && bare.recent.is_empty() && bare.unprojected.is_empty());
    }

    #[test]
    fn the_state_round_trips_and_leaves_no_second_file() {
        let dir = Scratch::new("state");
        let path = dir.path.join("nested/upstream.json");
        // No file yet is a first run, and it is not an error.
        assert_eq!(read_state(&path).expect("absent is not a failure"), None);
        let state = State {
            seen_expansion_ids: vec![4959, 4948],
            first_seen: BTreeMap::from([("4959".to_string(), NOW.to_string())]),
        };
        write_state(&path, &state).expect("the parent folder is made");
        let read = read_state(&path).expect("readable").expect("present");
        assert_eq!(read, state, "what was written is what comes back");
        assert_eq!(
            read.seen_expansion_ids,
            vec![4959, 4948],
            "the file's order"
        );
        let mut left: Vec<String> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            vec!["upstream.json".to_string()],
            "the .tmp was renamed"
        );
        // A whole report reads as a state, so `--json` output can be replayed.
        let replay = dir.path.join("replay.json");
        std::fs::write(
            &replay,
            r#"{"schema_version":1,"checked_at":"x","games":[],"seen_expansion_ids":[1,2],
                "first_seen":{"1":"x"}}"#,
        )
        .unwrap();
        assert_eq!(
            read_state(&replay)
                .expect("extra keys are fine")
                .unwrap()
                .seen_expansion_ids,
            vec![1, 2]
        );
        // A broken state is refused, not read as a first run: a first run that is
        // really a lost file re-announces every set it had already handed off.
        let broken = dir.path.join("broken.json");
        std::fs::write(&broken, "{ not json").unwrap();
        assert!(read_state(&broken).unwrap_err().contains("not JSON"));
        let wrong = dir.path.join("wrong.json");
        std::fs::write(&wrong, "[1,2,3]").unwrap();
        assert!(read_state(&wrong)
            .unwrap_err()
            .contains("not an upstream state file"));
    }

    #[test]
    fn the_json_carries_the_promised_schema() {
        let db = snapshot(&[4940, 4946], &[5100]);
        let report = build_report(&book(), &two_games(), &db, None, &BTreeSet::new(), NOW);
        let printed = report_json(&report);
        let value: Value = serde_json::from_str(&printed).expect("valid json");
        for key in [
            "schema_version",
            "checked_at",
            "fingerprint",
            "first_run",
            "total_live_expansions",
            "games",
            "new_since_last_check",
            "recent_missing",
            "missing_from_db",
            "needs_integration",
            "seen_expansion_ids",
            "first_seen",
        ] {
            assert!(value.get(key).is_some(), "{key} is missing from the report");
        }
        assert!(
            printed.ends_with('\n') && printed.contains("\n  \"fingerprint\""),
            "{printed}"
        );
        assert_eq!(value["schema_version"], SCHEMA_VERSION);
        assert_eq!(value["checked_at"], NOW);
        assert_eq!(value["first_run"], true);
        assert_eq!(value["total_live_expansions"], 7);
        assert_eq!(value["games"][0]["game"], "pokemon");
        assert_eq!(value["games"][0]["game_id"], 5);
        assert_eq!(value["games"][0]["db"], "pokoin_marketplace");
        assert_eq!(value["games"][0]["live_count"], 5);
        assert_eq!(value["games"][0]["missing_count"], 4);
        assert_eq!(value["games"][0]["new_count"], 2);
        assert!(value["games"][0]["error"].is_null());
        assert_eq!(value["new_since_last_check"].as_array().unwrap().len(), 0);
        assert_eq!(value["recent_missing"][0]["expansion_id"], 5101);
        assert_eq!(value["recent_missing"][1]["code"], "cm1d");
        assert_eq!(value["recent_missing"][0]["in_db"], false);
        assert_eq!(value["recent_missing"][0]["first_seen_at"], NOW);
        assert_eq!(value["missing_from_db"].as_array().unwrap().len(), 5);
        assert_eq!(value["seen_expansion_ids"].as_array().unwrap().len(), 7);
        assert_eq!(value["first_seen"]["4962"], NOW);
        assert!(value["needs_integration"].as_array().unwrap().is_empty());
    }

    #[test]
    fn the_summary_names_the_games_with_something_to_say() {
        let db = snapshot(&[4940, 4946], &[5100]);
        let report = build_report(&book(), &two_games(), &db, None, &BTreeSet::new(), NOW);
        let text = summary(&report);
        let head = text.lines().next().unwrap_or_default();
        assert!(
            head.starts_with("newset upstream: checked=2026-12-15T23:00:00Z"),
            "{head}"
        );
        assert!(head.contains("games=2"), "{head}");
        assert!(head.contains("live=7"), "{head}");
        assert!(head.contains("missing=5"), "{head}");
        assert!(
            head.contains("recent=3"),
            "a first run counts recent: {head}"
        );
        assert!(head.contains("first_run=true"), "{head}");
        // Both games have something missing, so both are printed.
        assert!(text.contains("pokemon "), "{text}");
        assert!(text.contains("one_piece"), "{text}");
        assert!(
            text.contains("recent: 4962 cm1d \"Mega Sky Streak\" (pokemon)"),
            "{text}"
        );
        // 4948 is missing but below the window: counted, not named.
        assert!(!text.contains("recent: 4948"), "{text}");
        // A game that is caught up and answering is not noise.
        let quiet = build_report(
            &[live(4940, 5, "held", "Held")],
            &[GAMES[0]],
            &snapshot(&[4940], &[]),
            None,
            &BTreeSet::new(),
            NOW,
        );
        assert_eq!(summary(&quiet).lines().count(), 1, "{}", summary(&quiet));
        // An error line is printed even with no rows behind it.
        let mut broken = snapshot(&[4940], &[]);
        broken
            .errors
            .insert("one_piece".to_string(), "psql exited 1: down".to_string());
        let text = summary(&build_report(
            &[],
            &two_games(),
            &broken,
            None,
            &BTreeSet::new(),
            NOW,
        ));
        assert!(
            text.contains("one_piece") && text.contains("error=psql exited 1: down"),
            "{text}"
        );
        // A long list is capped in the summary and named in full by --json.
        let mut big = Vec::new();
        for id in 4900..4940 {
            big.push(live(id, 5, "x", "Set"));
        }
        let prior = State {
            seen_expansion_ids: vec![1],
            first_seen: BTreeMap::new(),
        };
        let many = build_report(
            &big,
            &[GAMES[0]],
            &DbState::default(),
            Some(&prior),
            &BTreeSet::new(),
            NOW,
        );
        assert_eq!(many.new_since_last_check.len(), 40);
        let text = summary(&many);
        assert_eq!(
            text.matches(" x \"Set\" (pokemon)").count(),
            SUMMARY_ROWS,
            "the named rows are capped: {text}"
        );
        assert!(text.contains("… and 20 more"), "{text}");
        let parsed: Value = serde_json::from_str(&report_json(&many)).expect("valid json");
        assert_eq!(
            parsed["new_since_last_check"].as_array().map(Vec::len),
            Some(40),
            "and --json is not"
        );
    }

    #[test]
    fn a_whole_offline_run_reports_and_files_its_state() {
        let dir = Scratch::new("run");
        let live_file = dir.path.join("live.json");
        std::fs::write(
            &live_file,
            serde_json::to_string(&json!({
                "games": [{"id": 5, "name": "Pokemon"}],
                "expansions": [
                    {"id": 4946, "game_id": 5, "code": "old", "name": "An Old Promo Set"},
                    {"id": 4962, "game_id": 5, "code": "cm1d", "name": "Mega Sky Streak"}
                ]
            }))
            .unwrap(),
        )
        .unwrap();
        let snapshot_file = dir.path.join("snapshot.json");
        std::fs::write(
            &snapshot_file,
            r#"{"known_by_game": {"pokemon": [4940, 4946]},
                "unprojected_pokemon": [4946],
                "recent_pokemon": [{"expansion_id": 4946, "code": "old",
                                    "name": "An Old Promo Set", "created_at": "2026-12-01T00:00:00Z"}]}"#,
        )
        .unwrap();
        let state_file = dir.path.join("state/upstream.json");
        let options = Options {
            json: true,
            state: Some(state_file.clone()),
            write_state: true,
            from_file: Some(live_file),
            db_snapshot: Some(snapshot_file),
            repo: dir.path.clone(),
            // The snapshot covers Pokémon alone, so the run must read one game.
            pokemon_only: true,
            ..Options::default()
        };
        assert_eq!(run(&options).expect("the run finished"), 0);
        let written = read_state(&state_file).expect("readable").expect("written");
        assert_eq!(written.seen_expansion_ids, vec![4946, 4962]);
        assert_eq!(
            written.first_seen.len(),
            1,
            "only the highlighted set is dated"
        );
        assert_eq!(written.first_seen["4962"].len(), 20, "an RFC 3339 stamp");
        // The second run reads its own state: 4962 was reported once and is not news
        // again, which is the whole reason the file exists.
        assert_eq!(run(&options).expect("a second run"), 0);
        let again = read_state(&state_file).expect("readable").expect("written");
        assert_eq!(again, written, "a quiet run files the same state");
        // A snapshot that cannot be read is a failure, not an empty database.
        let mut dead = options;
        dead.db_snapshot = Some(dir.path.join("nowhere.json"));
        assert!(run(&dead).is_err());
    }

    #[test]
    fn the_state_path_is_the_user_s_own_not_a_surprise_in_the_checkout() {
        let path = default_state_path();
        assert_eq!(path.is_ok(), std::env::var("HOME").is_ok());
        if let Ok(path) = path {
            assert!(path.is_absolute(), "{}", path.display());
            assert_eq!(
                path.file_name().unwrap().to_string_lossy(),
                "upstream-state.json"
            );
            assert!(
                path.starts_with(Path::new(&std::env::var("HOME").unwrap())),
                "{}",
                path.display()
            );
        }
    }

    #[test]
    fn the_defaults_are_the_hosts_the_documents_name() {
        assert_eq!(DEFAULT_BRIDGE_HOST, "pokoin-marketplace");
        assert_eq!(DEFAULT_BRIDGE_SCRIPT, "scripts/cardtrader-fetch-bridge.py");
        assert_eq!(DEFAULT_DB_CONTAINER, "pokoin-marketplace-postgres-15t");
        assert_eq!(DEFAULT_RECENT_DAYS, 14);
        assert_eq!(RECENT_ID_WINDOW, 150);
        assert_eq!(SCHEMA_VERSION, 1);
        let options = Options::default();
        assert_eq!(options.bridge_host, DEFAULT_BRIDGE_HOST);
        assert_eq!(options.bridge_script, PathBuf::from(DEFAULT_BRIDGE_SCRIPT));
        assert_eq!(options.db_container, DEFAULT_DB_CONTAINER);
        assert_eq!(options.recent_days, DEFAULT_RECENT_DAYS);
        assert_eq!(options.repo, PathBuf::from("."));
        assert!(!options.json && !options.write_state && !options.pokemon_only);
        assert_eq!(options.state, None);
        assert_eq!(options.from_file, None);
        assert_eq!(options.db_snapshot, None);
    }

    /// A folder under TMPDIR that goes back the way it came, so a failing assertion
    /// leaves nothing behind.
    struct Scratch {
        path: PathBuf,
    }

    impl Scratch {
        fn new(kind: &str) -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_nanos());
            let path = std::env::temp_dir().join(format!(
                "newset-upstream-{kind}-{}-{stamp}",
                std::process::id()
            ));
            std::fs::remove_dir_all(&path).ok();
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}
