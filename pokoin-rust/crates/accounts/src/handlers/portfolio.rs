//! Portfolio routes.
//!
//! * `marketplace-portfolio-history` — the stored daily collection-value series.
//!   Card values come from CardTrader sold medians only, so the pricing rules
//!   live in [`crate::domain::portfolio_history`]. A stored series that is on
//!   the current basis answers the request at once and is recomputed behind it.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Map, Value as Json};
use tracing::Instrument;

use crate::domain::portfolio_catalog::{
    catalog_select_sql, is_undefined_table, listing_grouped_join_sql, react_image_urls,
    urls_grouped_join_sql, urls_join_sql,
};
use crate::domain::portfolio_history::{
    add_utc_days, backdate_unfreeze_day, build_daily_series_with_segments, clean_days, field_i64,
    frozen_card_days, frozen_segment_days, holding_slices, sold_price_book, stored_is_current,
    stored_is_fresh, top_movers, unfreeze_from, utc_day_key_ms, wallet_series, Holding, Mover,
    PricePoint, CARDS_BY_BLUEPRINT_SQL, HISTORY_DAYS, HOLDINGS_SQL, PRICE_BASIS, SERIES_REVISION,
    SOLD_BY_BLUEPRINT_SQL,
};
use crate::domain::portfolio_segments::{
    apply_catalog_rows, fit_segments_budget, game_of, merge_segment_labels, segment_defs,
    segment_holdings, set_labels, POKEMON, SEGMENTS_REVISION, UNKNOWN_GAME,
};
use crate::error::{ApiError, Result};
use crate::firestore::{Direction, DocData, Firestore, Query as FirestoreQuery, Value};
use crate::sql::{row_text, MarketplaceDb, SqlParam};
use crate::state::DomainState;

use super::{apply_cors, json_with_cors, method_not_allowed, require_claims};

const HISTORY: &str = "portfolio_history";
const LEDGER: &str = "ledger_entries";
const BALANCES: &str = "balances";
const LEDGER_PAGE: i64 = 200;

/// What the market read model answers with: the held slices, their sold price
/// book, the same rows grouped per dashboard segment, the set names those
/// segments are labelled by, and the raw held rows for backdate unfreeze detection.
type CardBook = (
    Vec<Holding>,
    HashMap<String, Vec<PricePoint>>,
    BTreeMap<String, Vec<Holding>>,
    BTreeMap<String, String>,
    Vec<Json>,
);

/// The most games one seller's collection prices out of their own databases.
/// Past this, the games with the fewest cards are held and left unpriced; no
/// collection opens an unbounded number of pools for one request.
const OTHER_GAME_MAX: usize = 8;

/// What the stored `segments` may cost the history document. Firestore refuses a
/// document past 1 MiB, and a document that cannot be written makes every later
/// request recompute and fail again, so the series is trimmed well inside it.
const SEGMENT_BUDGET_BYTES: usize = 600_000;

/// What one game's own catalog knows about its held cards, looked up by public
/// card id. `ct_id` is the CardTrader blueprint its sold prices are filed under,
/// and those ids are unique across games, so one price book holds them all.
/// `set_name` is the display name and `expansion_name` the normalised one
/// (`Vendetta` and `vendetta`), so the label reads the way the game's own pages
/// title it and the normalised name is only the fallback.
const GAME_CATALOG_SQL: &str = "\
  select card_id::text as card_id, ct_id::text as blueprint_id, \
         coalesce(nullif(set_name, ''), expansion_name, '') as set_name, \
         coalesce(product_type, 'card') as product_type \
  from public.marketplace_search_candidates \
  where card_id = any($1::bigint[])";

/// A `bigint` column that arrived as text, or nothing when it is not an id.
pub(crate) fn numeric_id(text: &str) -> Option<i64> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<i64>().ok()
}

/// Every game but Pokémon that the collection holds cards of, each with the card
/// ids to look up in its own database. The games with the most cards held come
/// first, ties in id order.
fn other_game_cards(rows: &[Json]) -> Vec<(String, Vec<i64>)> {
    let mut per_game: BTreeMap<String, (i64, BTreeSet<i64>)> = BTreeMap::new();
    for row in rows {
        let game = game_of(row);
        if game == POKEMON {
            continue;
        }
        let entry = per_game.entry(game).or_default();
        entry.0 += field_i64(row, "quantity").max(0);
        if let Some(id) = numeric_id(&row_text(row, "card_id")) {
            entry.1.insert(id);
        }
    }
    let mut games: Vec<(String, (i64, BTreeSet<i64>))> = per_game.into_iter().collect();
    games.sort_by_key(|entry| std::cmp::Reverse(entry.1 .0));
    games
        .into_iter()
        .map(|(game, (_, ids))| (game, ids.into_iter().collect()))
        .collect()
}

/// Which games this request asks a database for, and which it leaves alone:
/// `([game → its card ids], [games with no lookup at all])`.
///
/// A nameless game is always in the second list, because there is no database to
/// ask: [`crate::domain::marketplace_game::normalize_game`] reports any id the game table does not know as Pokémon,
/// so asking for `unknown` would read the Pokémon catalog. So is every game past
/// [`OTHER_GAME_MAX`]: its rows keep whatever the Pokémon catalog join matched on
/// their public card id, which is a foreign card's blueprint, until they are
/// cleared.
fn games_to_price(rows: &[Json]) -> (Vec<(String, Vec<i64>)>, Vec<String>) {
    let mut priced = Vec::new();
    let mut cleared = Vec::new();
    for (game, ids) in other_game_cards(rows) {
        if game == UNKNOWN_GAME || priced.len() >= OTHER_GAME_MAX {
            cleared.push(game);
        } else {
            priced.push((game, ids));
        }
    }
    (priced, cleared)
}

/// One game's catalog rows and the sold prices of the blueprints they named.
pub(crate) struct GamePrices {
    pub(crate) catalog: Vec<Json>,
    pub(crate) sold: Vec<Json>,
}

/// The table every sold median lives in, per game database. Its absence is what
/// says a game's sales are not on this platform at all.
const SOLD_TABLE: &str = "public.cardtrader_sold_daily";

/// The table that names a held card of a game — the CardTrader blueprint it is, its set
/// and its product type. Its absence says none of that game is on the platform, which is
/// as final a fact as having no sold prices and nothing like a read that failed.
const CATALOG_TABLE: &str = "public.marketplace_search_candidates";

/// One of the two tables a game's own database is read out of, which is what a failed
/// query of it probes before deciding why the game did not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GameTable {
    Catalog,
    Sold,
}

impl GameTable {
    /// The qualified table name the probe asks the database for.
    fn name(self) -> &'static str {
        match self {
            Self::Catalog => CATALOG_TABLE,
            Self::Sold => SOLD_TABLE,
        }
    }

    /// What it means for this table to be gone: nothing about this game is on the
    /// platform, and no later read changes that.
    fn absent_miss(self) -> GameMiss {
        match self {
            Self::Catalog => GameMiss::NoCatalog,
            Self::Sold => GameMiss::NoSoldTable,
        }
    }
}

/// Why a query of one game's own database failed, from what the probe of that table
/// answered (`None` when the probe itself could not be asked). Only a probe that found the
/// table actually gone is a verdict that the game is unpriceable; a probe that failed to
/// answer leaves the table in place, because a question nobody could ask says nothing
/// about what this game is worth.
fn miss_of_query(table: GameTable, probe: Option<bool>, error: String) -> GameMiss {
    if probe.unwrap_or(true) {
        return GameMiss::Transient(error);
    }
    table.absent_miss()
}

/// Whether this database has `table`, or why the probe could not say.
async fn probe_table(db: &MarketplaceDb, table: GameTable) -> Option<bool> {
    relation_exists(db, table.name())
        .await
        .map_err(
            |error| tracing::debug!(table = table.name(), %error, "portfolio table probe failed"),
        )
        .ok()
}

/// Why a game's own database did not answer, or that it did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GameMiss {
    /// Nothing resolves a database for this game: its cards are held and unpriced,
    /// and no read could have changed that.
    NoDatabase,
    /// The game's own database has no catalog to name its held cards from: none of this
    /// game is on the platform, so its cards are held and unpriced for good.
    NoCatalog,
    /// The database answered for its catalog but has no sold table: what this game
    /// sold for is not on the platform either.
    NoSoldTable,
    /// A read that could have answered and did not — it timed out, or its
    /// connection or its query failed. Nothing about the collection follows from it.
    Transient(String),
}

impl GameMiss {
    /// Whether this miss leaves the answer *incomplete* rather than merely
    /// unanswered: only a read that could have answered and did not is a fact about
    /// this request. It is what stops a valuation from drawing a total over a game
    /// that did not answer, and what stops a stored document from being marked as
    /// covering its games. A game this platform never prices is not half a market;
    /// it is a game with no prices.
    fn blocks_backfill(&self) -> bool {
        !matches!(self, Self::NoDatabase | Self::NoCatalog | Self::NoSoldTable)
    }

    /// The miss as one line of log text.
    fn reason(&self) -> &str {
        match self {
            Self::NoDatabase => "no database is configured for this game",
            Self::NoCatalog => "its database has no card catalog",
            Self::NoSoldTable => "its database has no sold prices",
            Self::Transient(error) => error,
        }
    }
}

/// How the price read of one game ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GamePricing {
    /// Its catalog and its sold medians answered — including when nothing sold.
    Priced,
    /// This platform never prices it, and never will.
    NotPriceable,
    /// It should have answered, and did not.
    Failed,
}

/// One game's read as [`price_other_games`] saw it: the read itself, or the fact
/// that it never came back. The timeout is the caller's, so the verdict is a
/// function of something a test can hand it directly.
#[derive(Debug)]
enum GameLookup {
    Answered(std::result::Result<(), GameMiss>),
    TimedOut,
}

/// The verdict of one lookup.
fn pricing_of(lookup: GameLookup) -> GamePricing {
    match lookup {
        GameLookup::Answered(Ok(())) => GamePricing::Priced,
        GameLookup::Answered(Err(miss)) => {
            if miss.blocks_backfill() {
                GamePricing::Failed
            } else {
                GamePricing::NotPriceable
            }
        }
        GameLookup::TimedOut => GamePricing::Failed,
    }
}

/// What the death of one game's pricing task says about that read.
///
/// A task that died of a panic is a bug in this crate rather than a condition of the
/// market, and the panic is raised again in the caller: the read used to be awaited
/// where it is now spawned, and an unwinding request is what kept a recompute from
/// storing a day that is missing a game. A task that was cancelled is the other case —
/// it answered nothing of what it was asked, which is precisely what [`GamePricing`]
/// records, and it is logged once with the name this side kept, because there is no
/// second pass over the games that never answered and a death must not also be reported
/// as a timeout.
///
/// Only a task that died while its owner was still waiting is ever seen here: an owner
/// that went away takes its [`GameReads`] — and with it every read of that call — with
/// it, and there is nobody left to report a failure to.
fn verdict_of_task_death(game: &str, error: tokio::task::JoinError) -> GamePricing {
    match error.try_into_panic() {
        Ok(payload) => std::panic::resume_unwind(payload),
        Err(error) => {
            tracing::error!(
                %error,
                game = %game,
                "a portfolio game pricing task did not answer; its cards stay unpriced"
            );
            GamePricing::Failed
        }
    }
}

/// The game reads of one [`price_other_games_from`] call, so that they end with it.
///
/// Dropping a `JoinHandle` does not stop the task: it detaches it, and the read goes on
/// asking that game's database for the whole of its own [`OTHER_GAME_TIMEOUT`] while
/// nobody waits for the answer. That is not a small thing to leave behind — a valuation
/// pays for its reads with the process's slot and its seller's claim, and a request that
/// stopped waiting (the twelve-second deadline, a browser that gave up, a panic in a
/// sibling read) would otherwise hand both back and let the abandoned reads keep running
/// beside whoever was admitted next. So this holds each task's abort handle rather than
/// its result: dropping the call's future aborts every read of that call, the one being
/// awaited included, which is what the history route did for itself while it awaited
/// each game in place of spawning it.
///
/// An abort is a request and not yet the fact: the runtime destroys each child future the
/// next time it polls it, so for a moment the call has stopped waiting and its readers
/// still exist. What a caller usually needs to bound is not the task but what the task was
/// paid for, which is [`KeepAlive`]'s job and not this one.
#[derive(Default)]
struct GameReads(Vec<tokio::task::AbortHandle>);

impl GameReads {
    fn keep(&mut self, task: &tokio::task::JoinHandle<GameAnswer>) {
        self.0.push(task.abort_handle());
    }
}

impl Drop for GameReads {
    fn drop(&mut self) {
        for task in &self.0 {
            task.abort();
        }
    }
}

/// What a caller hands to [`price_other_games_from`] so that its guard outlives the reads
/// rather than only the call.
///
/// Asking for an abort is not the abort having happened: [`GameReads`] marks every child
/// as cancelled and the runtime destroys each future whenever it next gets the chance, so
/// a call that was dropped has, for that moment, left its readers alive. A caller whose
/// reads are paid for by something another request wants — the collections valuation's
/// process slot and its seller's claim — cannot hand those back at that moment without
/// letting the next valuation of the same seller read the same card servers beside readers
/// that were never cancelled yet. So each spawned read owns a clone of this token and
/// drops it only when its own future is destroyed, and the guard ends when the last clone
/// does: the owner **and** every read of that call.
///
/// The child checks nothing and waits for nothing here. It holds a value, which is the
/// only way to tie a lifetime to a future the caller does not own.
#[derive(Clone, Default)]
pub(crate) struct KeepAlive {
    /// The guard, if the caller has one. Like every other field that exists to be
    /// dropped, this is never read.
    _guard: Option<Arc<dyn Send + Sync>>,
}

impl KeepAlive {
    /// A token whose clones are the caller's guard: every read of this call keeps one, so
    /// the guard is dropped when the owner and every read of the call have been destroyed.
    pub(crate) fn of<T: Send + Sync + 'static>(guard: &Arc<T>) -> Self {
        Self {
            _guard: Some(guard.clone() as Arc<dyn Send + Sync>),
        }
    }

    /// A caller with no guard to protect: the history route holds nothing another request
    /// is waiting for, so its reads are tied to nothing.
    pub(crate) fn none() -> Self {
        Self::default()
    }
}

/// How every game of one collection answered, and so whether a recompute may
/// record that its stored days now cover them all, or whether a valuation may
/// draw a total at all.
#[derive(Debug, Default)]
pub(crate) struct GamesReport {
    pricing: BTreeMap<String, GamePricing>,
}

impl GamesReport {
    pub(crate) fn record(&mut self, game: &str, pricing: GamePricing) {
        self.pricing.insert(game.to_string(), pricing);
    }

    /// Whether nothing was left unanswered: every game either priced or was one this
    /// platform never prices. A seller who holds no other game at all is in here,
    /// because there was no game to ask.
    pub(crate) fn complete(&self) -> bool {
        !self
            .pricing
            .values()
            .any(|pricing| *pricing == GamePricing::Failed)
    }
}

/// How long one game's own database may take. A seller with a Riftbound collection
/// must not watch their history wait on a Riftbound server: past this the game's
/// cards are held and unpriced, the way they are when its database errors.
const OTHER_GAME_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(4);

/// Which games a read of the card book asks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GameScope {
    /// Every game the collection holds, each priced out of its own database.
    AllGames,
    /// Pokémon rows only: no other game's database is contacted, and a card of
    /// another game is not in the answer at all.
    PokemonOnly,
}

/// A read that runs on a task another thread polls: the boxed future every market
/// seam in this file hands back, so the same call works for a database and for a
/// test's paused clock.
pub(crate) type BoxFuture<'a, T> =
    std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// What one game's database answered, or the reason it did not.
///
/// The failure is the reason alone, not an [`ApiError`]: the callers hold that game's
/// cards unpriced and one of them decides whether that leaves the answer incomplete
/// (see [`GamesReport`]), so which of the reasons it was matters more than any
/// message.
pub(crate) type GameOutcome = std::result::Result<GamePrices, GameMiss>;

/// What the task that asked one game answers with: the game, whether it answered
/// inside [`OTHER_GAME_TIMEOUT`], and what its database said.
type GameAnswer = (
    String,
    std::result::Result<GameOutcome, tokio::time::error::Elapsed>,
);

/// One game's own database, which is where its catalog and its sold medians live
/// (see [docs/GAMES.md](docs/GAMES.md)). A card id is only unique inside it.
///
/// This is the only part of [`price_other_games_from`] that reaches the network, so
/// it is the part a test replaces: the window of a market read is then proven on a
/// paused tokio clock rather than on a socket and a wall clock. A unit-test binary
/// runs its tests on parallel threads over one shared process environment and one
/// shared host, so neither the configuration of a game's database nor the time a
/// request spent waiting is something it may assert on.
///
/// What an implementation decides for itself is *which* games it can answer for.
/// [`read_game_prices`] asks the deployment's own configuration, and a test's source
/// answers for every game it is handed: the verdict of a report is about the reads
/// that were asked for, so replacing the configuration with a stub would turn "this
/// platform never prices that game" into a fact a test could claim to have proven.
pub(crate) trait GamePriceSource: Send + Sync + 'static {
    fn read<'a>(&'a self, game: String, card_ids: Vec<i64>) -> BoxFuture<'a, GameOutcome>;
}

/// The real source: the per-game pool [`game_db`] resolves for the game's own URL.
///
/// It owns its `DomainState` handle because a read is spawned onto the shared runtime
/// and so must outlive the request that asked for it; `DomainState` is a handful of
/// `Arc`s, which is what the old per-task `state.clone()` cost as well.
struct DatabaseGames {
    state: DomainState,
}

impl GamePriceSource for DatabaseGames {
    fn read<'a>(&'a self, game: String, card_ids: Vec<i64>) -> BoxFuture<'a, GameOutcome> {
        let state = &self.state;
        Box::pin(async move { read_game_prices(state, &game, &card_ids).await })
    }
}

async fn read_game_prices(
    state: &DomainState,
    game: &str,
    card_ids: &[i64],
) -> std::result::Result<GamePrices, GameMiss> {
    if card_ids.is_empty() {
        return Ok(GamePrices {
            catalog: Vec::new(),
            sold: Vec::new(),
        });
    }
    // Asked with nothing to ask is the platform's answer, not this request's, and it
    // is decided before the pool: `game_db` would report the same fact as an
    // [`ApiError`] whose message a caller is not allowed to read as a verdict.
    if !state.game_has_database(game) {
        return Err(GameMiss::NoDatabase);
    }
    let db =
        game_db(state, game).map_err(|error| GameMiss::Transient(error.message().to_string()))?;
    let catalog = match db
        .query_json(GAME_CATALOG_SQL, &[SqlParam::IntArray(card_ids.to_vec())])
        .await
    {
        Ok(rows) => rows,
        Err(error) => {
            // Ask the database whether it has the catalog table at all, the same way its
            // sold table is asked: a game whose cards are not on the platform is never
            // priceable, and that must not be mistaken for a read that could have
            // answered and did not.
            return Err(miss_of_query(
                GameTable::Catalog,
                probe_table(&db, GameTable::Catalog).await,
                error.to_string(),
            ));
        }
    };
    let blueprints: BTreeSet<i64> = catalog
        .iter()
        .filter_map(|row| numeric_id(&row_text(row, "blueprint_id")))
        .collect();
    let sold = if blueprints.is_empty() {
        Vec::new()
    } else {
        match db
            .query_json(
                SOLD_BY_BLUEPRINT_SQL,
                &[SqlParam::IntArray(blueprints.into_iter().collect())],
            )
            .await
        {
            Ok(rows) => rows,
            Err(error) => {
                return Err(miss_of_query(
                    GameTable::Sold,
                    probe_table(&db, GameTable::Sold).await,
                    error.to_string(),
                ));
            }
        }
    };
    Ok(GamePrices { catalog, sold })
}

/// Every game but Pokémon, priced out of its own database: its catalog says which
/// CardTrader blueprint, set and product type a held card is, and its
/// `cardtrader_sold_daily` says what that blueprint sold for.
///
/// A game whose database is not configured, has no catalog or no sold table, answers
/// with an error, or answers later than [`OTHER_GAME_TIMEOUT`] keeps its cards **held
/// and unpriced**: it is logged once with its id, its rows lose the blueprint id the
/// Pokémon join matched on their card id, and neither the series nor any other game
/// is affected. [`games_to_price`] lists the games that never get asked at all, and
/// they are cleared the same way.
///
/// The games that are asked are asked **at the same time**: one slow card server
/// costs this request its own timeout, never the sum of every game the seller
/// collects, which is what one read after another would have cost. The window that
/// bounds it is proven by `three_slow_games_are_asked_at_the_same_time` below with a
/// source that spends virtual time, so the assertion is about this scheduling and
/// not about a machine's speed. Each read runs in the **request's own span**, so what
/// a game's database logs lands in the trace the edge prints for that request rather
/// than in a detached one; and the games are awaited by name, so a task that dies is
/// the one line above and not also the timeout line. A task that died of a panic is not
/// answered at all — the panic is raised again in the caller, exactly as it unwound the
/// request when the read was awaited in place of being spawned (see
/// [`verdict_of_task_death`]).
///
/// Spawning costs the other half of that, and two guards pay for it: **the reads of one
/// call end with the call**. A request that stops waiting — the collections valuation's
/// deadline, a browser that gave up, a sibling read that panicked — unwinds this future
/// after having spawned reads it will never await, and a dropped `JoinHandle` leaves its
/// task running: abandoned reads would go on asking three, five, thirteen card servers for
/// up to [`OTHER_GAME_TIMEOUT`] each. [`GameReads`] asks the runtime to stop them, and
/// [`KeepAlive`] makes the stop *count*: the caller hands its guard down and every read
/// that was started holds it, so whatever the guard pays for — a valuation's slot and its
/// seller's claim — is given back only once the owner and every one of those read futures
/// are gone. A history request that awaited each read inline never had the hole and holds
/// nothing here.
///
/// What the caller gets back is the same story per game as a verdict, because "held
/// and unpriced" covers two very different facts: a game this platform never prices,
/// and a read that failed *this time*. Only the second leaves the answer incomplete
/// (see [`GamesReport`]).
///
/// [`price_other_games`] is this with the real, database-backed source.
pub(crate) async fn price_other_games(
    state: &DomainState,
    rows: &mut [Json],
    sold: &mut Vec<Json>,
    keep_alive: KeepAlive,
) -> GamesReport {
    price_other_games_from(
        &Arc::new(DatabaseGames {
            state: state.clone(),
        }),
        rows,
        sold,
        keep_alive,
    )
    .await
}

pub(crate) async fn price_other_games_from<S: GamePriceSource>(
    source: &Arc<S>,
    rows: &mut [Json],
    sold: &mut Vec<Json>,
    keep_alive: KeepAlive,
) -> GamesReport {
    let (priced, cleared) = games_to_price(rows);
    let mut report = GamesReport::default();
    for game in cleared {
        // This game's database was never asked, so the blueprint, set and product
        // type the Pokémon catalog join matched on its card ids describe another
        // game's card. Without them the cards are held and unpriced.
        apply_catalog_rows(&game, rows, &[]);
        // Not asked is not a failed read: this platform is choosing not to price it.
        report.record(&game, GamePricing::NotPriceable);
    }
    // What one spawned game read, kept beside the game's own name: a task that dies
    // cannot hand its name back, and the name is what its rows are cleared by.
    let mut joins: Vec<(String, tokio::task::JoinHandle<GameAnswer>)> = Vec::new();
    // Every task started below is registered here as it is started, so that this
    // future ending — by an answer, a deadline, an abandoned request or a panic in one
    // of these tasks — ends the reads with it rather than leaving them detached.
    let mut in_flight = GameReads::default();
    for (game, ids) in priced {
        let source = source.clone();
        let name = game.clone();
        // The caller's guard, owned here as well as by the call: it goes back only when
        // this future is destroyed, which the runtime does on its own schedule after
        // [`GameReads`] asked for the abort.
        let keep_alive = keep_alive.clone();
        let answer = async move {
            let _keep_alive = keep_alive;
            let outcome =
                tokio::time::timeout(OTHER_GAME_TIMEOUT, source.read(game.clone(), ids)).await;
            (game, outcome)
        }
        // The request's own span, not a detached one: the line a game's read writes
        // belongs to the trace the edge prints for the request that asked for it.
        .instrument(tracing::Span::current());
        let task = tokio::spawn(answer);
        in_flight.keep(&task);
        joins.push((name, task));
    }
    for (game, answer) in joins {
        // The task names its own game too; the name kept here is the one that is
        // still known when the task has nothing to say.
        let (_, outcome) = match answer.await {
            Ok(done) => done,
            // A game read that died of a panic is a bug in this crate, not a condition
            // of the market, and it is raised again rather than answered: a read that
            // is awaited directly unwinds the whole request, and only that stops a
            // history recompute from storing — and the collections route from
            // answering — a book that is silently missing a game.
            Err(error) => {
                let pricing = verdict_of_task_death(&game, error);
                apply_catalog_rows(&game, rows, &[]);
                report.record(&game, pricing);
                continue;
            }
        };
        let lookup = match outcome {
            Ok(Ok(prices)) => {
                apply_catalog_rows(&game, rows, &prices.catalog);
                sold.extend(prices.sold);
                GameLookup::Answered(Ok(()))
            }
            Ok(Err(miss)) => {
                tracing::warn!(
                    reason = %miss.reason(),
                    game = %game,
                    "portfolio game prices are unavailable; its cards stay unpriced"
                );
                apply_catalog_rows(&game, rows, &[]);
                GameLookup::Answered(Err(miss))
            }
            Err(_elapsed) => {
                tracing::warn!(
                    game = %game,
                    "portfolio game prices timed out; its cards stay unpriced"
                );
                apply_catalog_rows(&game, rows, &[]);
                GameLookup::TimedOut
            }
        };
        report.record(&game, pricing_of(lookup));
    }
    report
}

/// A card of another game has no Pokémon blueprint to move and no Pokémon picture
/// to show, so a [`GameScope::PokemonOnly`] read answers without it — and never
/// asks that game's database.
fn keep_pokemon_rows(rows: &mut Vec<Json>) {
    rows.retain(|row| game_of(row) == POKEMON);
}

/// The held slices and their sold price book plus the same holdings grouped per
/// segment, or `None` when the market read model is unavailable (the caller then
/// serves the last good series).
///
/// [`GameScope::PokemonOnly`] leaves the other games out of the answer entirely and
/// never asks one of their databases; it is for the callers that rank Pokémon
/// printings alone.
async fn read_card_book(
    state: &DomainState,
    db: &MarketplaceDb,
    uid: &str,
    scope: GameScope,
) -> Option<CardBook> {
    let mut held = match db
        .query_json(HOLDINGS_SQL, &[SqlParam::Text(uid.to_string())])
        .await
    {
        Ok(rows) => rows,
        Err(error) => {
            tracing::error!(%error, "portfolio card book failed");
            return None;
        }
    };
    // The other games first: their rows only carry a priceable blueprint id once
    // their own catalog has confirmed one, and the sold query below reads them.
    let mut other_sold: Vec<Json> = Vec::new();
    if scope == GameScope::AllGames {
        // How the games answered is reported here and not acted on: the stored series
        // is a daily graph whose line for today is drawn from what answered, and it
        // has priced partial books since before this report existed. The collections
        // valuation is the read that refuses to draw over a game that failed
        // (see [`GamesReport`] and `read_collection_book`).
        // No guard to keep alive: this route holds no valuation slot and no refresh
        // claim while it reads, so its reads are tied to nothing but this request.
        let _games = price_other_games(state, &mut held, &mut other_sold, KeepAlive::none()).await;
    } else {
        keep_pokemon_rows(&mut held);
    }
    let ids: BTreeSet<i64> = held
        .iter()
        .filter(|row| game_of(row) == POKEMON)
        .filter_map(|row| numeric_id(&row_text(row, "blueprint_id")))
        .collect();
    let mut sold = if ids.is_empty() {
        Vec::new()
    } else {
        match db
            .query_json(
                SOLD_BY_BLUEPRINT_SQL,
                &[SqlParam::IntArray(ids.into_iter().collect())],
            )
            .await
        {
            Ok(rows) => rows,
            Err(error) => {
                tracing::error!(%error, "portfolio sold book failed");
                return None;
            }
        }
    };
    sold.append(&mut other_sold);
    let segments = segment_holdings(&held);
    let labels = set_labels(&held);
    let slices = holding_slices(&held);
    Some((slices, sold_price_book(&sold), segments, labels, held))
}

/// The stored series read, or `None` when there is nothing saved yet.
///
/// The error is boxed because an unboxed `ApiError` makes this signature result
/// large enough for clippy's `result_large_err`; every call site unboxes it.
async fn read_stored(
    firestore: &Firestore,
    uid: &str,
) -> std::result::Result<Option<Json>, Box<ApiError>> {
    Ok(firestore
        .doc(format!("{HISTORY}/{uid}"))
        .get()
        .await
        .map_err(Box::new)?
        .map(|document| document.to_plain_json()))
}

/// `readLedger(firestore, uid)` — newest first, best effort on the ordering.
async fn read_ledger(firestore: &Firestore, uid: &str) -> Vec<Json> {
    let ordered = FirestoreQuery::collection(LEDGER)
        .where_eq("uid", uid.to_string())
        .order_by("createdAt", Direction::Descending)
        .limit(LEDGER_PAGE);
    let documents = match firestore.run_query(&ordered).await {
        Ok(documents) => documents,
        // Node retried without the ordering when the index was missing.
        Err(_) => firestore
            .run_query(
                &FirestoreQuery::collection(LEDGER)
                    .where_eq("uid", uid.to_string())
                    .limit(LEDGER_PAGE),
            )
            .await
            .unwrap_or_default(),
    };
    documents
        .iter()
        .map(|document| document.to_plain_json())
        .collect()
}

/// `readBalance(firestore, uid)`.
async fn read_balance(firestore: &Firestore, uid: &str) -> f64 {
    firestore
        .doc(format!("{BALANCES}/{uid}"))
        .get()
        .await
        .ok()
        .flatten()
        .and_then(|document| document.get_i64("availablePkn"))
        .unwrap_or(0)
        .max(0) as f64
}

/// `GET /api/marketplace-portfolio-history`.
///
/// `?refresh=1` bypasses the 15-minute freshness window and recomputes right
/// away (used after a seller adds or backdates a collection item).
pub async fn marketplace_portfolio_history(
    State(state): State<DomainState>,
    method: axum::http::Method,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if method != axum::http::Method::GET {
        let mut response = method_not_allowed("GET");
        response.headers_mut().insert(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        );
        return response;
    }
    let force_refresh = matches!(query.get("refresh").map(String::as_str), Some("1" | "true"));
    match portfolio_history_inner(&state, &headers, force_refresh).await {
        Ok(response) => response,
        Err(error) => history_error(error),
    }
}

#[allow(clippy::result_large_err)]
async fn portfolio_history_inner(
    state: &DomainState,
    headers: &HeaderMap,
    force_refresh: bool,
) -> Result<Response> {
    let claims = require_claims(state, headers).await?;
    let uid = claims.uid.clone();
    let firestore = state.firestore()?;
    let now_ms = state.clock().now().timestamp_millis();

    let stored = read_stored(&firestore, &uid)
        .await
        .map_err(|error| *error)?;
    let plan = if force_refresh {
        Plan::ComputeNow
    } else {
        history_plan(stored.as_ref(), now_ms)
    };
    match plan {
        Plan::ServeFresh => Ok(history_body(
            stored_days(stored.as_ref()),
            stored_labels(stored.as_ref()).as_ref(),
        )),
        Plan::ServeStaleAndRefresh => {
            let days = stored_days(stored.as_ref());
            let labels = stored_labels(stored.as_ref());
            spawn_history_refresh(state, &uid, stored);
            Ok(history_body(days, labels.as_ref()))
        }
        Plan::ComputeNow => {
            // There was no stored series to answer with, so a read model that
            // cannot report one leaves the empty series the Node `readCardBook`
            // catch produced.
            let (days, labels) = recompute_series(state, &uid, stored.as_ref())
                .await?
                .unwrap_or_default();
            Ok(history_body(days, Some(&labels)))
        }
    }
}

/// What a history request does with the series it just read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Plan {
    /// Answer with the stored days: recomputed less than `FRESH_MS` ago.
    ServeFresh,
    /// Answer with the stored days at once and recompute behind the response.
    ServeStaleAndRefresh,
    /// Nothing to answer with: recompute and wait for it.
    ComputeNow,
}

/// Past days are frozen and sold prices arrive once a day, so a stored series
/// on the current basis is good enough to show immediately even when the last
/// recompute is hours old. Waiting for one made every visit pay for it.
fn history_plan(stored: Option<&Json>, now_ms: i64) -> Plan {
    if stored_is_fresh(stored, now_ms) {
        return Plan::ServeFresh;
    }
    if stored_is_current(stored) && !stored_days(stored).is_empty() {
        return Plan::ServeStaleAndRefresh;
    }
    Plan::ComputeNow
}

/// The days of a stored series, in the shape the client reads.
fn stored_days(stored: Option<&Json>) -> Vec<Json> {
    clean_days(stored.and_then(|doc| doc.get("days")))
}

/// The set names a stored series was cut under, or nothing when the document
/// carries no map of them.
fn stored_labels(stored: Option<&Json>) -> Option<Json> {
    stored
        .and_then(|doc| doc.get("segmentLabels"))
        .filter(|labels| labels.is_object())
        .cloned()
}

/// The response body: the series, and the ordered list of the segments its days
/// actually carry. A series without segments keeps the old body exactly.
fn history_body(days: Vec<Json>, labels: Option<&Json>) -> Response {
    let defs = segment_defs(&days, labels);
    let body = if defs.is_empty() {
        json!({ "ok": true, "days": days })
    } else {
        json!({ "ok": true, "days": days, "segmentDefs": defs })
    };
    ok_no_store(body)
}

/// The recompute and its stored write: card book, ledger, balance, series.
/// `None` when the market read model is unavailable, which writes nothing so
/// the stored series survives.
#[allow(clippy::result_large_err)]
async fn recompute_series(
    state: &DomainState,
    uid: &str,
    stored: Option<&Json>,
) -> Result<Option<(Vec<Json>, Json)>> {
    let now_ms = state.clock().now().timestamp_millis();
    let today_key = utc_day_key_ms(now_ms);
    let firestore = state.firestore()?;

    let card_book = match state.marketplace_db() {
        Ok(db) => read_card_book(state, &db, uid, GameScope::AllGames).await,
        Err(error) => {
            tracing::debug!(%error, "portfolio read model is not configured");
            None
        }
    };
    let Some((holdings, book, held_segments, own_labels, held_rows)) = card_book else {
        return Ok(None);
    };

    let movements = read_ledger(&firestore, uid).await;
    let balance = read_balance(&firestore, uid).await;
    let wallet = wallet_series(&movements, balance, &today_key);
    let mut frozen = frozen_card_days(stored, &today_key);
    let mut frozen_segments = frozen_segment_days(stored, &today_key);
    let unfreeze_cutoff = backdate_unfreeze_day(&held_rows, stored, &today_key);
    unfreeze_from(&mut frozen, unfreeze_cutoff.as_deref());
    unfreeze_from(&mut frozen_segments, unfreeze_cutoff.as_deref());
    let days = build_daily_series_with_segments(
        &wallet,
        &holdings,
        &book,
        &frozen,
        &held_segments,
        &frozen_segments,
        &today_key,
    );
    // The same trimmed days are stored and answered with, so what the seller sees
    // is what the document holds.
    let days = fit_segments_budget(&days, SEGMENT_BUDGET_BYTES);

    // The set names a key was drawn with stay stored: a day frozen two weeks
    // ago still describes its line with the set it held then.
    let labels = merge_segment_labels(stored.and_then(|doc| doc.get("segmentLabels")), &own_labels);

    let stored = firestore
        .doc(format!("{HISTORY}/{uid}"))
        .set(
            DocData::new()
                .set(
                    "days",
                    Value::Array(days.iter().map(Value::from_plain_json).collect()),
                )
                .set("segmentLabels", Value::from_plain_json(&labels))
                .string("priceBasis", PRICE_BASIS)
                .int("seriesRevision", SERIES_REVISION)
                .int("segmentsRevision", SEGMENTS_REVISION)
                .string("updatedAt", utc_iso(now_ms)),
            false,
        )
        .await;
    if let Err(error) = stored {
        // A series that cannot be written is still the series this collection
        // holds right now. Answering with it costs a recompute per visit; a 500
        // would leave the seller without a graph, on every visit, forever.
        tracing::warn!(%error, "portfolio history was computed but not stored");
    }

    Ok(Some((days, labels)))
}

/// Uids with a history refresh running in this process.
fn refresh_claims() -> &'static Mutex<HashSet<String>> {
    static CLAIMS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    CLAIMS.get_or_init(Default::default)
}

/// One uid held in the in-flight set while its refresh runs. Releasing happens
/// in `Drop`, so an error return and a panic both free the uid.
pub(super) struct RefreshClaim<'a>(&'a Mutex<HashSet<String>>, String);

impl Drop for RefreshClaim<'_> {
    fn drop(&mut self) {
        lock_claims(self.0).remove(&self.1);
    }
}

/// The in-flight set. A holder that panics already released its uid in `Drop`,
/// so a poisoned lock is no reason to stop refreshing: take it anyway.
fn lock_claims(claims: &Mutex<HashSet<String>>) -> MutexGuard<'_, HashSet<String>> {
    claims
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The uid, when no refresh for it is already running.
pub(super) fn claim_uid<'a>(
    claims: &'a Mutex<HashSet<String>>,
    uid: &str,
) -> Option<RefreshClaim<'a>> {
    if !lock_claims(claims).insert(uid.to_string()) {
        return None;
    }
    Some(RefreshClaim(claims, uid.to_string()))
}

/// Recompute behind the response, at most once per uid at a time. A request
/// that finds the uid already refreshing just serves its stored series.
fn spawn_history_refresh(state: &DomainState, uid: &str, stored: Option<Json>) {
    let Some(claim) = claim_uid(refresh_claims(), uid) else {
        return;
    };
    let state = state.clone();
    let uid = uid.to_string();
    tokio::spawn(async move {
        let outcome = recompute_series(&state, &uid, stored.as_ref()).await;
        drop(claim);
        if let Err(error) = outcome {
            tracing::warn!(%error, "portfolio history background refresh failed");
        }
    });
}

fn utc_iso(millis: i64) -> String {
    chrono::DateTime::from_timestamp_millis(millis)
        .map(|value| value.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
        .unwrap_or_default()
}

/// Every history response carries `Cache-Control: no-store`, including errors,
/// because the Node handler set it before doing any work.
fn ok_no_store(body: Json) -> Response {
    let mut response = json_with_cors(StatusCode::OK, body);
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

fn history_error(error: ApiError) -> Response {
    let status = error.status();
    if status.is_server_error() {
        tracing::error!(%error, "marketplace-portfolio-history failed");
    }
    let status = if status.is_client_error() || status.is_server_error() {
        status
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    let mut body = Map::new();
    body.insert(
        "error".into(),
        json!(if error.message().is_empty() {
            "Portfolio history failed."
        } else {
            error.message()
        }),
    );
    if let Some(code) = error.code() {
        body.insert("code".into(), json!(code));
    }
    let mut response = json_with_cors(status, Json::Object(body));
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

/// `Allow: GET`.
pub async fn portfolio_history_other() -> Response {
    let mut response = method_not_allowed("GET");
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("no-store"),
    );
    response
}

// ---------------------------------------------------------------------------
// marketplace-portfolio-movers
// ---------------------------------------------------------------------------

/// The chart opens on a month, so the movers window does too.
const MOVER_DEFAULT_DAYS: i64 = 30;
const MOVER_DEFAULT_LIMIT: usize = 6;
const MOVER_MAX_LIMIT: usize = 12;

/// `?days=30|90|180|max` — the window is counted back from today; `max` (or no
/// parameter) prices the whole stored history. The chart's own 1M/3M/6M day
/// counts are accepted, so a tile always moves over the window it sits under.
fn movers_window(raw: Option<&str>, today_key: &str) -> (Json, String) {
    let text = raw.unwrap_or("").trim();
    if text.eq_ignore_ascii_case("max") {
        return (json!("max"), String::new());
    }
    let days = text
        .parse::<i64>()
        .ok()
        .filter(|value| *value > 0)
        .unwrap_or(MOVER_DEFAULT_DAYS)
        .clamp(1, HISTORY_DAYS);
    (json!(days), add_utc_days(today_key, -days))
}

/// `?limit=6`, bounded so one request cannot ask for the whole collection.
fn movers_limit(raw: Option<&str>) -> usize {
    raw.and_then(|value| value.trim().parse::<usize>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(MOVER_DEFAULT_LIMIT)
        .min(MOVER_MAX_LIMIT)
}

/// Blueprint id → the catalog fields a tile needs. A failed join is logged and
/// answers with nothing, so the movers still carry their own numbers.
async fn read_mover_cards(
    db: &MarketplaceDb,
    ids: &[i64],
) -> std::collections::HashMap<String, Json> {
    let rows = match db
        .query_json(CARDS_BY_BLUEPRINT_SQL, &[SqlParam::IntArray(ids.to_vec())])
        .await
    {
        Ok(rows) => rows,
        Err(error) => {
            tracing::error!(%error, "portfolio mover cards failed");
            return Default::default();
        }
    };
    rows.iter()
        .filter_map(|row| {
            let blueprint_id = row_text(row, "blueprint_id");
            if blueprint_id.is_empty() {
                return None;
            }
            let images = react_image_urls(row);
            Some((
                blueprint_id,
                json!({
                    "cardId": row_text(row, "card_id"),
                    "name": row_text(row, "name"),
                    "setName": row_text(row, "expansion_name"),
                    "collectorNumber": row_text(row, "expansion_number"),
                    "imageUrl": images.get("imageUrl").and_then(Json::as_str).unwrap_or(""),
                }),
            ))
        })
        .collect()
}

/// A mover plus the card it is a picture of. A printing the catalog lost still
/// keeps its own numbers; the tile then shows no art rather than a wrong one.
fn mover_item(mover: &Mover, cards: &std::collections::HashMap<String, Json>) -> Json {
    let mut row = mover.to_json();
    if let Some(card) = cards.get(&mover.blueprint_id).and_then(Json::as_object) {
        if let Some(object) = row.as_object_mut() {
            for (key, value) in card {
                object.insert(key.clone(), value.clone());
            }
        }
    }
    if let Some(object) = row.as_object_mut() {
        for key in ["cardId", "name", "setName", "collectorNumber", "imageUrl"] {
            object
                .entry(key.to_string())
                .or_insert_with(|| Json::String(String::new()));
        }
    }
    row
}

/// `GET /api/marketplace-portfolio-movers`.
pub async fn marketplace_portfolio_movers(
    State(state): State<DomainState>,
    method: axum::http::Method,
    headers: HeaderMap,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Response {
    if method != axum::http::Method::GET {
        return portfolio_history_other().await;
    }
    portfolio_movers_inner(&state, &headers, &query).await
}

async fn portfolio_movers_inner(
    state: &DomainState,
    headers: &HeaderMap,
    query: &std::collections::HashMap<String, String>,
) -> Response {
    let claims = match require_claims(state, headers).await {
        Ok(claims) => claims,
        Err(error) => return history_error(error),
    };
    let today_key = utc_day_key_ms(state.clock().now().timestamp_millis());
    let (days, from_day) = movers_window(query.get("days").map(String::as_str), &today_key);
    let limit = movers_limit(query.get("limit").map(String::as_str));
    // The same read model the history series uses; without it there is no
    // sold book to rank, which is an empty dashboard and not a failure.
    let no_movers = || {
        ok_no_store(json!({
            "ok": true, "days": days, "gainers": [], "losers": [],
        }))
    };
    let db = match state.marketplace_db() {
        Ok(db) => db,
        Err(error) => {
            tracing::debug!(%error, "portfolio movers read model is not configured");
            return no_movers();
        }
    };
    // The movers rank Pokémon printings, which no segment grouping changes. They
    // are a Pokémon leaderboard: another game's database is never asked here, so
    // a slow or broken Riftbound server cannot hold up this endpoint.
    let Some((holdings, book, _, _, _)) =
        read_card_book(state, &db, &claims.uid, GameScope::PokemonOnly).await
    else {
        return no_movers();
    };
    let movers = top_movers(&holdings, &book, &from_day, &today_key, limit);

    let ids: BTreeSet<i64> = movers
        .gainers
        .iter()
        .chain(movers.losers.iter())
        .filter_map(|mover| mover.blueprint_id.parse::<i64>().ok())
        .collect();
    let ids: Vec<i64> = ids.into_iter().collect();
    // The move is the substance; the picture is one join away.
    let cards = if ids.is_empty() {
        Default::default()
    } else {
        read_mover_cards(&db, &ids).await
    };

    ok_no_store(json!({
        "ok": true,
        "days": days,
        "gainers": movers.gainers.iter().map(|mover| mover_item(mover, &cards)).collect::<Vec<_>>(),
        "losers": movers.losers.iter().map(|mover| mover_item(mover, &cards)).collect::<Vec<_>>(),
    }))
}

// ---------------------------------------------------------------------------
// marketplace-portfolio (React Portfolio / Explore BFF)
// ---------------------------------------------------------------------------

const PORTFOLIO_SHORT_CACHE: &str = "public, max-age=15, s-maxage=30";
const PORTFOLIO_CACHE: &str = "public, max-age=15, s-maxage=30, stale-while-revalidate=60";

/// How long one origin worker reuses a public Explore portfolio list. The list is not
/// user-specific — every visitor to `/marketplace/explore` sees the same market snapshot —
/// so a single shared entry absorbs the cold re-computes that the edge `s-maxage=30` cannot
/// (a fresh edge miss after expiry, or a burst that races the edge to origin). Kept under
/// `s-maxage` so the origin never answers staler than the cache in front of it.
const PORTFOLIO_ORIGIN_TTL: std::time::Duration = std::time::Duration::from_secs(20);

/// Keys are `(game, limit)` — only the card-id-less list view is cached, so the key space
/// is the set of games times the small handful of limits the clients use, never per-card.
type PortfolioCacheKey = (String, i64);

/// Entries older than `ttl` are treated as absent (and pruned on write). `Mutex` is never
/// held across an `await`; the pattern mirrors the referral name cache in this crate.
fn portfolio_cache() -> &'static Mutex<HashMap<PortfolioCacheKey, (std::time::Instant, Json)>> {
    static CACHE: OnceLock<Mutex<HashMap<PortfolioCacheKey, (std::time::Instant, Json)>>> =
        OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The bounded cache read: a live entry for `(game, limit)`, else `None`.
fn portfolio_cache_get(game: &str, limit: i64, ttl: std::time::Duration) -> Option<Json> {
    let entries = portfolio_cache().lock().ok()?;
    let (stored, payload) = entries.get(&(game.to_string(), limit))?;
    if stored.elapsed() < ttl {
        Some(payload.clone())
    } else {
        None
    }
}

/// Stores a payload for `(game, limit)`, dropping any expired entry first and clearing the
/// whole table if it somehow outgrows a generous cap — games × limits never approach it.
fn portfolio_cache_put(game: &str, limit: i64, payload: Json, ttl: std::time::Duration) {
    let Ok(mut entries) = portfolio_cache().lock() else {
        return;
    };
    entries.retain(|_, (stored, _)| stored.elapsed() < ttl);
    if entries.len() > 128 {
        entries.clear();
    }
    entries.insert(
        (game.to_string(), limit),
        (std::time::Instant::now(), payload),
    );
}

/// Per-game catalog pools. The Pokemon catalog is the configured default; every
/// other game resolves its own URL (the state's environment when it was given one,
/// else the process environment: explicit env, else derived from the base URL's
/// host) and uses the process-wide satellite pool (`pokoin_db` budget).
fn game_db(state: &DomainState, game: &str) -> Result<MarketplaceDb> {
    use crate::domain::marketplace_game::is_pokemon_game;
    if is_pokemon_game(game) {
        return state.marketplace_db();
    }
    let url = state.game_database_url(game);
    if url.is_empty() {
        return Err(ApiError::internal(
            "Marketplace database is not configured.",
        ));
    }
    let pool = pokoin_db::satellite_pool(&url).map_err(|error| {
        ApiError::internal(format!("Marketplace database pool failed: {error}"))
    })?;
    Ok(MarketplaceDb::from_pool(pool))
}

/// `relationExists(qualified)`.
async fn relation_exists(db: &MarketplaceDb, qualified: &str) -> Result<bool> {
    let rows = db
        .query_json(
            "select to_regclass($1)::text as rel",
            &[SqlParam::Text(qualified.to_string())],
        )
        .await?;
    Ok(rows
        .first()
        .map(|row| !row_text(row, "rel").is_empty())
        .unwrap_or(false))
}

/// `queryById({cardId, hasListings, hasCheap})`.
async fn query_by_id(
    db: &MarketplaceDb,
    card_id: i64,
    has_listings: bool,
    has_cheap: bool,
) -> Result<Vec<Json>> {
    let parts = catalog_select_sql(has_listings, has_cheap, false);
    let sql = format!(
        "select {} from public.marketplace_search_candidates c {}{}{} \
         where c.card_id = $1::bigint or c.ct_id = $1::bigint \
         order by case when c.card_id = $1::bigint then 0 else 1 end, c.card_id limit 1",
        parts.select,
        parts.listing_join,
        parts.cheap_join,
        urls_join_sql(),
    );
    db.query_json(&sql, &[SqlParam::Int(card_id)])
        .await
        .map_err(ApiError::from)
}

/// `queryPokemonPriced({limit, hasListings})`.
async fn query_pokemon_priced(
    db: &MarketplaceDb,
    limit: i64,
    has_listings: bool,
) -> Result<Vec<Json>> {
    // The Explore list scans the whole cheap catalog: aggregate the (small) listing book
    // and the URL table once and join them back by `card_id`, instead of re-running a
    // correlated `left join lateral` aggregate for every candidate row (see the helpers).
    let listing_join = if has_listings {
        listing_grouped_join_sql()
    } else {
        ""
    };
    let listing_floor = if has_listings {
        "listings.floor_pkn"
    } else {
        "null::float8"
    };
    let listing_total = if has_listings {
        "listings.total_pkn"
    } else {
        "null::float8"
    };
    let listing_qty = if has_listings {
        "listings.qty"
    } else {
        "null::int"
    };
    let listing_count = if has_listings {
        "coalesce(listings.listing_count, 0)"
    } else {
        "0"
    };
    let sealed = if has_listings {
        "coalesce(listings.sealed, c.item_kind = 'product')"
    } else {
        "c.item_kind = 'product'"
    };
    let card_name = if has_listings {
        "listings.card_name"
    } else {
        "null::text"
    };
    let collector = if has_listings {
        "listings.collector_number"
    } else {
        "null::text"
    };
    let condition = if has_listings {
        "listings.condition"
    } else {
        "null"
    };
    let language = if has_listings {
        "listings.language"
    } else {
        "null"
    };
    let sql = format!(
        "select card_id, ct_id, floor_pkn, \
                coalesce(listing_total, floor_pkn * qty)::float8 as total_pkn, \
                qty, listing_count, sealed, card_name, catalog_name, set_name, \
                expansion_name, card_number, collector_number, condition, language, \
                cdn_image_url, image_url, canonical_path \
           from ( \
             select distinct on (c.card_id) \
               c.card_id::text as card_id, c.ct_id, \
               coalesce({listing_floor}, cheap.cheapest_price_pkn, 0)::float8 as floor_pkn, \
               {listing_total} as listing_total, \
               coalesce({listing_qty}, cheap.eligible_quantity, 1)::int as qty, \
               ({listing_count})::int as listing_count, \
               ({sealed}) as sealed, \
               {card_name} as card_name, c.name as catalog_name, c.set_name, \
               c.expansion_name, c.card_number, \
               {collector} as collector_number, {condition} as condition, \
               {language} as language, c.cdn_image_url, c.image_url, urls.canonical_path \
             from public.cheapest_homepage_cache_blueprint cheap \
             join public.marketplace_search_candidates c \
               on c.card_id = cheap.pokoin_card_id::bigint \
             {listing_join} {urls} \
             where cheap.cheapest_price_pkn is not null \
               and cheap.cheapest_price_pkn > 0 \
               and coalesce(cheap.eligible_listing_count, 0) > 0 \
               and cheap.provider in ('pokoin_native', 'cardtrader') \
               and coalesce(c.cdn_image_url, c.image_url) is not null \
             order by c.card_id, \
               case when cheap.provider = 'pokoin_native' then 0 else 1 end, \
               cheap.cheapest_price_pkn asc \
           ) ranked \
          order by floor_pkn desc, qty desc, card_id limit $1",
        urls = urls_grouped_join_sql(),
    );
    db.query_json(&sql, &[SqlParam::Int(limit)])
        .await
        .map_err(ApiError::from)
}

/// `queryCatalogList({limit, hasListings, pokemon})`.
async fn query_catalog_list(
    db: &MarketplaceDb,
    limit: i64,
    has_listings: bool,
    pokemon: bool,
) -> Result<Vec<Json>> {
    let parts = catalog_select_sql(has_listings, false, true);
    let from_sql = if pokemon {
        "(select * from public.marketplace_search_candidates \
           where item_kind = 'single' and product_type = 'card' \
             and coalesce(cdn_image_url, image_url) is not null \
           order by search_weight desc, card_id desc limit $1) c"
            .to_string()
    } else {
        "public.marketplace_search_candidates c".to_string()
    };
    let sql = format!(
        "select {} from {} {} {} \
         where coalesce(c.cdn_image_url, c.image_url) is not null \
         order by floor_pkn desc, qty desc, c.card_id limit $1",
        parts.select,
        from_sql,
        parts.listing_join,
        urls_grouped_join_sql(),
    );
    db.query_json(&sql, &[SqlParam::Int(limit)])
        .await
        .map_err(ApiError::from)
}

/// `defaultLoadPortfolio({limit, cardId})`.
async fn load_portfolio(
    db: &MarketplaceDb,
    limit: i64,
    card_id: &str,
    game: &str,
) -> Result<Vec<Json>> {
    use crate::domain::marketplace_game::is_pokemon_game;
    let pokemon = is_pokemon_game(game);
    let mut has_listings = false;
    let mut has_cheap = false;
    match (
        relation_exists(db, "public.marketplace_user_listings").await,
        relation_exists(db, "public.cheapest_homepage_cache_blueprint").await,
    ) {
        (Ok(listings), Ok(cheap)) => {
            has_listings = listings;
            has_cheap = cheap;
        }
        (listings, cheap) => {
            // A missing relation is an empty catalog; anything else propagates.
            for error in [listings.err(), cheap.err()].into_iter().flatten() {
                if !is_undefined_table(&error) {
                    return Err(error);
                }
            }
        }
    }
    let id = if card_id.is_empty() {
        None
    } else {
        card_id.parse::<i64>().ok()
    };
    let first = match id {
        Some(id) => query_by_id(db, id, has_listings, has_cheap).await,
        None if pokemon && has_cheap => query_pokemon_priced(db, limit, has_listings).await,
        None => query_catalog_list(db, limit, has_listings, pokemon).await,
    };
    match first {
        Ok(rows) => Ok(rows),
        Err(error) if is_undefined_table(&error) => {
            // A gate table is missing entirely: fall back to a pure catalog read.
            let id = if card_id.is_empty() {
                None
            } else {
                card_id.parse::<i64>().ok()
            };
            match id {
                Some(id) => query_by_id(db, id, false, false).await,
                None => query_catalog_list(db, limit, false, false).await,
            }
        }
        Err(error) => Err(error),
    }
}

fn header_pairs(headers: &HeaderMap) -> Vec<(String, String)> {
    headers
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|value| (name.as_str().to_string(), value.to_string()))
        })
        .collect()
}

/// The portfolio CORS set: `GET, OPTIONS` plus a day-long preflight cache.
fn portfolio_cors(mut response: Response) -> Response {
    response.headers_mut().insert(
        axum::http::header::ACCESS_CONTROL_ALLOW_METHODS,
        axum::http::HeaderValue::from_static("GET, OPTIONS"),
    );
    response.headers_mut().insert(
        axum::http::header::ACCESS_CONTROL_ALLOW_HEADERS,
        axum::http::HeaderValue::from_static("Content-Type, Authorization"),
    );
    response.headers_mut().insert(
        axum::http::header::ACCESS_CONTROL_MAX_AGE,
        axum::http::HeaderValue::from_static("86400"),
    );
    response
}

fn portfolio_ok(body: Json, cache: &'static str) -> Response {
    let mut response = portfolio_cors(json_with_cors(StatusCode::OK, body));
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static(cache),
    );
    response
}

/// `GET,OPTIONS /api/marketplace-portfolio`.
pub async fn marketplace_portfolio(
    State(state): State<DomainState>,
    method: axum::http::Method,
    headers: HeaderMap,
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Response {
    use crate::domain::marketplace_game::{is_pokemon_game, parse_game_from_request};
    use crate::domain::portfolio_catalog::{
        empty_payload, game_label, limit_for_game, parse_public_card_id, payload_from_rows,
    };

    if method == axum::http::Method::OPTIONS {
        let mut response = StatusCode::NO_CONTENT.into_response();
        apply_cors(response.headers_mut());
        return portfolio_cors(response);
    }
    if method != axum::http::Method::GET {
        let mut response = portfolio_cors(json_with_cors(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({ "error": "Method not allowed." }),
        ));
        response.headers_mut().insert(
            axum::http::header::ALLOW,
            axum::http::HeaderValue::from_static("GET, OPTIONS"),
        );
        return response;
    }

    let pairs = header_pairs(&headers);
    let game = parse_game_from_request(
        &pairs,
        query.get("game").map(String::as_str),
        query.get("marketplaceGame").map(String::as_str),
    );
    let _ = is_pokemon_game(&game);
    let _ = game_label(&game);
    let id_json = query.get("id").map(|value| json!(value));
    let card_id_json = query.get("cardId").map(|value| json!(value));
    let card_id = {
        let from_id = parse_public_card_id(id_json.as_ref());
        if from_id.is_empty() {
            parse_public_card_id(card_id_json.as_ref())
        } else {
            from_id
        }
    };
    let limit_json = query.get("limit").map(|value| json!(value));
    let limit = limit_for_game(limit_json.as_ref(), &game);
    let generated = utc_iso(state.clock().now().timestamp_millis());

    let db = match game_db(&state, &game) {
        Ok(db) => db,
        Err(error) => return portfolio_failure(&state, error, &game, &generated),
    };
    // The public Explore list is the same for every visitor; serve it from the shared
    // origin cache while it is fresh, so a cold edge miss does not re-run the catalog scan.
    let cacheable = card_id.is_empty();
    if cacheable {
        if let Some(payload) = portfolio_cache_get(&game, limit, PORTFOLIO_ORIGIN_TTL) {
            return portfolio_ok(payload, PORTFOLIO_CACHE);
        }
    }
    match load_portfolio(&db, limit, &card_id, &game).await {
        Ok(rows) => {
            let payload = payload_from_rows(&rows, &game, &generated);
            let empty = payload
                .get("items")
                .and_then(Json::as_array)
                .map(Vec::is_empty)
                .unwrap_or(true);
            if empty && !card_id.is_empty() {
                let mut body = empty_payload(&game, &generated);
                body["id"] = json!(card_id);
                return portfolio_ok(body, PORTFOLIO_SHORT_CACHE);
            }
            if cacheable && !empty {
                portfolio_cache_put(&game, limit, payload.clone(), PORTFOLIO_ORIGIN_TTL);
            }
            portfolio_ok(payload, PORTFOLIO_CACHE)
        }
        Err(error) => portfolio_failure(&state, error, &game, &generated),
    }
}

/// A missing relation is an empty catalog, not a 500.
fn portfolio_failure(
    state: &DomainState,
    error: ApiError,
    game: &str,
    generated: &str,
) -> Response {
    use crate::domain::portfolio_catalog::{empty_payload, is_undefined_table};
    if is_undefined_table(&error) {
        return portfolio_ok(empty_payload(game, generated), PORTFOLIO_SHORT_CACHE);
    }
    let status = error.status();
    if status.is_server_error() {
        tracing::error!(%error, "marketplace-portfolio failed");
    }
    let _ = state;
    let status = if status.is_client_error() || status.is_server_error() {
        status
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    portfolio_cors(json_with_cors(
        status,
        json!({
            "error": if error.message().is_empty() { "Marketplace portfolio failed." } else { error.message() }
        }),
    ))
}

/// `Allow: GET, OPTIONS`.
pub async fn portfolio_other() -> Response {
    let mut response = portfolio_cors(json_with_cors(
        StatusCode::METHOD_NOT_ALLOWED,
        json!({ "error": "Method not allowed." }),
    ));
    response.headers_mut().insert(
        axum::http::header::ALLOW,
        axum::http::HeaderValue::from_static("GET, OPTIONS"),
    );
    response
}

/// A game source that reports what became of each of its reads: polled, answered, or
/// dropped without answering.
///
/// A read that outlived the call it was started by is invisible in every return value
/// of [`price_other_games_from`] — it answers nobody, so it leaves nothing in a report,
/// a body or a row. The only way to test that a call takes its reads with it is to watch
/// the reads, which is what this does: each one marks itself down as polled, as answered
/// if it got that far, and as dropped when its future goes away for any other reason, and
/// counts how many of them are alive at any moment. A paused clock makes the *when* of
/// those events exact rather than a matter of machine speed.
#[cfg(test)]
pub(crate) struct WatchedGames {
    /// How long each read spends before it answers. A test parks its reads on a value no
    /// paused clock is advanced past, so that only a cancellation ever ends one.
    spent: std::time::Duration,
    /// How long a read of a game in [`WatchedGames::panicking`] spends before it dies,
    /// which is how a test puts a panic behind the reads it wants still in flight.
    panic_after: std::time::Duration,
    /// The games whose read panics rather than answers, so that a sibling's death is a
    /// thing a test can arrange at a moment of its choosing.
    panicking: BTreeSet<String>,
    /// Every event of every read of this source, in the order they happened.
    events: Arc<Mutex<Vec<String>>>,
    /// How many reads of this source are alive: polled, and not yet answered, failed or
    /// dropped. Another valuation asks this before it starts reading, which is how a test
    /// sees whether the reads of an earlier call had ended by then.
    live: Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(test)]
impl WatchedGames {
    /// Three card servers that never answer: no paused clock is advanced past a year.
    pub(crate) const NEVER: std::time::Duration =
        std::time::Duration::from_secs(365 * 24 * 60 * 60);

    /// A source whose every read spends `spent` answering one blueprint, and in which no
    /// game dies.
    pub(crate) fn new(spent: std::time::Duration, panicking: &[&str]) -> Arc<Self> {
        Self::dying_after(spent, std::time::Duration::ZERO, panicking)
    }

    /// The same, with the reads of `panicking` dying after `panic_after` rather than
    /// immediately — which is how a test puts a panic behind reads it wants still in
    /// flight, instead of in front of them.
    pub(crate) fn dying_after(
        spent: std::time::Duration,
        panic_after: std::time::Duration,
        panicking: &[&str],
    ) -> Arc<Self> {
        Arc::new(Self {
            spent,
            panic_after,
            panicking: panicking.iter().map(|game| (*game).to_string()).collect(),
            events: Arc::new(Mutex::new(Vec::new())),
            live: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        })
    }

    /// Every event of every read so far, in order.
    pub(crate) fn events(&self) -> Vec<String> {
        self.events.lock().unwrap().clone()
    }

    /// The events of one game's read, in order: `["riftbound polled"]` is a read that
    /// started and is still running, and one that ends in `dropped` without ever
    /// `answering` is a read that its call took with it.
    pub(crate) fn of(&self, game: &str) -> Vec<String> {
        let prefix = format!("{game} ");
        self.events()
            .into_iter()
            .filter(|event| event.starts_with(&prefix))
            .collect()
    }

    /// How many reads of this source are alive at the moment of the call.
    pub(crate) fn alive(&self) -> usize {
        self.live.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// One read of a [`WatchedGames`], counted alive from its first poll until it goes away.
#[cfg(test)]
struct ReadWatch {
    events: Arc<Mutex<Vec<String>>>,
    live: Arc<std::sync::atomic::AtomicUsize>,
    game: String,
}

#[cfg(test)]
impl Drop for ReadWatch {
    fn drop(&mut self) {
        self.live.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        self.events
            .lock()
            .unwrap()
            .push(format!("{} dropped", self.game));
    }
}

#[cfg(test)]
impl GamePriceSource for WatchedGames {
    fn read<'a>(&'a self, game: String, card_ids: Vec<i64>) -> BoxFuture<'a, GameOutcome> {
        let events = self.events.clone();
        let live = self.live.clone();
        let spent = self.spent;
        let dies = self.panicking.contains(&game);
        let dies_after = self.panic_after;
        Box::pin(async move {
            live.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let _watch = ReadWatch {
                events: events.clone(),
                live,
                game: game.clone(),
            };
            events.lock().unwrap().push(format!("{game} polled"));
            tokio::time::sleep(if dies { dies_after } else { spent }).await;
            if dies {
                panic!("the {game} read died on the way out");
            }
            events.lock().unwrap().push(format!("{game} answered"));
            let catalog: Vec<Json> = card_ids
                .iter()
                .map(|id| {
                    json!({
                        "card_id": id.to_string(),
                        "blueprint_id": "1777",
                        "set_name": format!("{game} — first set"),
                        "product_type": "card",
                    })
                })
                .collect();
            let sold = catalog
                .iter()
                .map(|row| {
                    json!({
                        "game": game.clone(),
                        "blueprint_id": row_text(row, "blueprint_id"),
                        "day": "2026-10-07",
                        "median_cents": 900,
                    })
                })
                .collect();
            Ok(GamePrices { catalog, sold })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The cache is a process-global static, so each case uses its own game name and never
    // asserts on the whole table — only on its own keys — to stay isolated under `--test`
    // parallelism.
    #[test]
    fn portfolio_cache_round_trips_a_fresh_list() {
        let game = "test-cache-hit";
        let payload = json!({ "items": [{ "id": "12", "totalPkn": 5 }] });
        // Nothing stored yet: a miss.
        assert!(portfolio_cache_get(game, 400, PORTFOLIO_ORIGIN_TTL).is_none());
        portfolio_cache_put(game, 400, payload.clone(), PORTFOLIO_ORIGIN_TTL);
        // A zero TTL treats even a just-written entry as expired.
        assert!(portfolio_cache_get(game, 400, std::time::Duration::ZERO).is_none());
        // The live TTL returns exactly what was stored.
        let hit = portfolio_cache_get(game, 400, PORTFOLIO_ORIGIN_TTL);
        assert_eq!(hit, Some(payload));
        // A different limit is a different key.
        assert!(portfolio_cache_get(game, 48, PORTFOLIO_ORIGIN_TTL).is_none());
    }

    #[test]
    fn portfolio_cache_key_is_per_game() {
        portfolio_cache_put(
            "test-cache-a",
            400,
            json!({"items": []}),
            PORTFOLIO_ORIGIN_TTL,
        );
        assert!(portfolio_cache_get("test-cache-b", 400, PORTFOLIO_ORIGIN_TTL).is_none());
    }
}
