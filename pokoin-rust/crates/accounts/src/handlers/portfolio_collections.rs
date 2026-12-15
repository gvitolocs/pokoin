//! `GET|POST /api/marketplace-portfolio-collections` — the seller's own named card
//! lists, and the value series of each one.
//!
//! The lists are stored in Firestore and the maths happens in
//! [`crate::domain::portfolio_collections`]; this module is the HTTP hop, the
//! catalog resolution that turns a stored `card_id` into a priceable blueprint,
//! and the one sold price book every list is valued out of.
//!
//! A card's blueprint is resolved **here**, never taken from the client: the price
//! of a slice is found by blueprint alone, so a caller that named one could price
//! its graph from a card it does not hold. A Pokémon card is resolved by the Pokémon
//! catalog; every other game by its *own* database, through the same
//! [`price_other_games`] the main series uses, with its caps and its timeouts.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::Value as Json;

use crate::domain::portfolio_collections::{
    answer_body, apply_save, collection_days, delete_body_id, delete_collection, last_day,
    list_collections, set_blueprint, valued_collections, Book, Collection, Rows, Save,
};
use crate::domain::portfolio_history::{sold_price_book, utc_day_key_ms, SOLD_BY_BLUEPRINT_SQL};
use crate::domain::portfolio_segments::{game_of, POKEMON};
use crate::error::ApiError;
use crate::sql::{row_text, SqlParam};
use crate::state::DomainState;

use super::portfolio::{
    claim_uid, numeric_id, price_other_games, BoxFuture, GamesReport, KeepAlive, RefreshClaim,
};
use super::{json_cached, method_not_allowed, parse_body, require_claims};

/// `ApiError` is wide, so the refusals of this route travel boxed, as
/// [`crate::domain::portfolio_collections`]'s do, and [`collections_error`] answers
/// from the unboxed error.
type Result<T> = std::result::Result<T, Box<ApiError>>;

/// The CardTrader blueprint of each Pokémon public card id — the one table that
/// says which printing a `card_id` is, and the reason a client's card id is never
/// trusted as a blueprint. `marketplace_card_versions.card_id` is unique, so a card
/// answers at most one row, and a card the catalog does not know answers none.
pub const POKEMON_BLUEPRINTS_SQL: &str = "\
  select card_id::text as card_id, coalesce(blueprint_id::text, '') as blueprint_id \
  from public.marketplace_card_versions \
  where card_id = any($1::bigint[])";

/// How long both Pokémon reads of one request may take **together** — the catalog that
/// names each printing and the sold book that prices it. The other games are bounded by
/// their own window inside [`price_other_games`] and are asked *beside* these two, never
/// between them, so the whole market read of a request costs at most these eight seconds
/// plus a Firestore round trip, whatever any card server is doing. A read that runs out
/// leaves its cards held and unpriced and the answer saying so, never a request that
/// waits forever.
const POKEMON_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);

/// How many collections valuations run at a time, **process-wide**. Nothing else bounds
/// them: the windows above stop a *read* from costing the request, and no SQL timeout
/// says anything about the arithmetic after them, which is every valued list against
/// every day of its window out of a sold book read in full — a cost one seller's reload
/// can ask for as often as they like. A slot is therefore taken **before the first read
/// of the market**, not after it: a request that finds none free answers unpriced in
/// that same moment, without having asked the market anything, instead of spending a
/// valuation's whole read on a result it was never going to use.
const MAX_CONCURRENT_VALUATIONS: usize = 4;

/// What one valuation has from the slot it took to the body it answered with — its
/// market reads **and** the arithmetic after them, on one clock rather than a window
/// each. Reads of both Pokémon halves plus the other games already cost up to eight
/// seconds, so twelve seconds measured from the arithmetic alone would still put nearly
/// twenty in front of one seller's request.
const VALUATION_DEADLINE: std::time::Duration = std::time::Duration::from_secs(12);

/// The pool those permits come from, shared by every request of the process.
static VALUATIONS: tokio::sync::Semaphore =
    tokio::sync::Semaphore::const_new(MAX_CONCURRENT_VALUATIONS);

/// How many valuations **one seller** has running. One, because the process-wide pool
/// is no defence against a single client: four overlapping requests of one seller take
/// all four slots and hold them for the full, unbounded length of their arithmetic, and
/// every other seller's prices are the prices-unavailable answer for as long as that
/// lasts. A seller who reloads, or whose dashboard fires a read beside a write, is
/// refused the second valuation in the same moment and keeps the slot of the first.
const MAX_CONCURRENT_VALUATIONS_PER_SELLER: usize = 1;

/// Sellers with a valuation running in this process. The history route keeps the same
/// kind of set for its own detached refresh and for the same reason — one client's
/// reload pattern is not a budget — but the two sets are separate, because what they
/// hold back is different work: a refresh nobody is waiting for, and a valuation a
/// request is standing in. A `OnceLock` rather than a `static` because a `HashSet` is
/// not built in a `static`; [`super::portfolio::refresh_claims`] is the same shape for
/// the same reason.
fn valuation_claims() -> &'static Mutex<HashSet<String>> {
    static CLAIMS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    CLAIMS.get_or_init(Default::default)
}

/// The bounds above as one value, so that the code which enforces them and the test
/// that proves they are enforced are the same code. Every request uses
/// [`PROCESS_BOUNDS`]; a test hands its own pool and its own set, because what every
/// request shares belongs to the other tests answering in this process as well, and none
/// of them may empty it.
struct Bounds {
    permits: &'static tokio::sync::Semaphore,
    claims: &'static Mutex<HashSet<String>>,
    deadline: std::time::Duration,
}

/// The bounds of every real request of this process: the pool and the set the process
/// shares, and the deadline it was given.
fn process_bounds() -> Bounds {
    Bounds {
        permits: &VALUATIONS,
        claims: valuation_claims(),
        deadline: VALUATION_DEADLINE,
    }
}

/// A valuation admission of one state's own: the pool its requests take a slot from and
/// the set that records which sellers are already being valued. Both are `&'static`
/// because the admission outlives the request that bought it — a game read a valuation
/// spawned keeps a clone through [`KeepAlive`] — so a state that wants its own owns it for
/// as long as the process lives, which is exactly as long as any state that holds it.
///
/// A state that installs one asks nothing of the two the whole process shares. That is the
/// seam a test of the answered body uses: the shared pool is what every other request of
/// the same binary is contending for, and a seller two requests name is admitted by one of
/// them and refused by the other, so whether a body carries prices comes down to which test
/// is running beside it. Production installs nothing and keeps the shared admission.
pub struct ValuationBudget {
    permits: &'static tokio::sync::Semaphore,
    claims: &'static Mutex<HashSet<String>>,
}

impl ValuationBudget {
    /// A pool of `slots` valuation slots and a seller set of its own.
    fn new(slots: usize) -> Self {
        ValuationBudget {
            permits: Box::leak(Box::new(tokio::sync::Semaphore::const_new(slots))),
            claims: Box::leak(Box::new(Mutex::new(HashSet::new()))),
        }
    }

    /// The bounds a request of this budget answers under: its own pool and set, with the
    /// deadline every valuation of this crate is given.
    fn bounds(&'static self) -> Bounds {
        Bounds {
            permits: self.permits,
            claims: self.claims,
            deadline: VALUATION_DEADLINE,
        }
    }
}

/// A valuation admission sized like the process one, owned by whoever asks: kept for as
/// long as the process lives, because the admission outlives the request that bought it.
pub fn private_valuations() -> &'static ValuationBudget {
    Box::leak(Box::new(ValuationBudget::new(MAX_CONCURRENT_VALUATIONS)))
}

/// The bounds this request answers under: the admission the state was given, or the one the
/// process shares when the state was given none.
fn bounds_for(state: &DomainState) -> Bounds {
    state
        .valuation_budget()
        .map_or_else(process_bounds, ValuationBudget::bounds)
}

/// What admission to a valuation buys, and what it holds for as long as the valuation is
/// work rather than waiting: one permit of the process-wide pool, and this seller's claim
/// on running one at all. Neither is read by anything — they are here to be dropped,
/// together, when the arithmetic the task was handed ends, and on every other way out of
/// [`priced`]: the answer, the deadline, and a panic unwinding through either.
///
/// It is owned through an `Arc`, because the valuation is not the only thing that owes
/// this: every game read it spawned holds a clone through [`KeepAlive`] until the runtime
/// destroys that read, so the guards return when the owner *and* its readers are gone
/// rather than when the owner stopped waiting.
///
/// The order of the two fields is the order they are given back, and the claim goes
/// first: fields drop in declaration order, so the seller that is no longer claimed is
/// decided before the slot a waiting request is watching for becomes free. The other way
/// round, a request that woke on the returning permit could look up a claim of the
/// valuation that had just ended and answer prices-unavailable for one poll too many.
struct Admission<'a> {
    _claim: RefreshClaim<'a>,
    _permit: tokio::sync::SemaphorePermit<'a>,
}

/// A `?action=` that is not one of the two writes, or a write attempted with the
/// wrong method: the contract has no third verb.
fn unknown_action_error() -> Box<ApiError> {
    Box::new(
        ApiError::bad_request(
            "Collections are written by POST with ?action=save or ?action=delete.",
        )
        .with_code("unknown_action"),
    )
}

/// The body of a write, read strictly. [`super::parse_body`] is the lenient
/// `req.body || {}` of the Node handlers, which turns a body that cannot be read into
/// an empty one — so `{"name":` answered `collection_name_required` and a delete
/// answered 404, both claiming to have understood a request that said nothing. The
/// rest of this API refuses that input with the runtime's own words before a route
/// ever runs, and a path that is not body-validated refuses it here.
///
/// An absent body — blank bytes, or the whitespace the runtime trims to nothing — is
/// not malformed input: it is the empty object, which each write refuses for what it
/// then is, a save with no name and a delete that names no list.
fn write_body(body: &Bytes) -> Result<Json> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(parse_body(body));
    }
    let parsed: Json = serde_json::from_slice(body).map_err(|_| Box::new(invalid_body_error()))?;
    if !parsed.is_object() {
        return Err(Box::new(invalid_body_error()));
    }
    Ok(parsed)
}

/// The 400 every other hop of this API answers an unreadable body with, in the same
/// body: no `code`, because the request died before this route had an opinion about
/// collections.
fn invalid_body_error() -> ApiError {
    ApiError::bad_request("Invalid JSON request body.")
}

/// The identity a list belongs to. A verified token without a `uid` addresses no
/// seller, and storing a list under the empty string would hand it to the next such
/// token to find.
fn owner_uid(uid: &str) -> Result<&str> {
    if uid.is_empty() {
        return Err(Box::new(ApiError::unauthorized("Your account has no id.")));
    }
    Ok(uid)
}

/// `card_id → blueprint_id` as the Pokémon catalog answered [`POKEMON_BLUEPRINTS_SQL`].
fn pokemon_blueprints(found: &[Json]) -> HashMap<String, String> {
    found
        .iter()
        .map(|row| (row_text(row, "card_id"), row_text(row, "blueprint_id")))
        .collect()
}

/// Write each Pokémon row's resolved blueprint onto it. A card the catalog does not
/// know — or a lookup that failed, which leaves an empty map — keeps an empty
/// blueprint, and a row with no blueprint is held and unpriced rather than priced
/// off another card's sales.
///
/// Only Pokémon rows are touched: a card of another game keeps the empty blueprint
/// it was built with until its own database confirms one, so it can never borrow a
/// Pokémon price through a colliding public id.
fn apply_pokemon_blueprints(rows: &mut [Json], by_card: &HashMap<String, String>) {
    for row in rows.iter_mut() {
        if game_of(row) != POKEMON {
            continue;
        }
        let blueprint = by_card
            .get(&row_text(row, "card_id"))
            .map(String::as_str)
            .unwrap_or("");
        set_blueprint(row, blueprint);
    }
}

/// The public card ids to ask the Pokémon catalog about: one pass for every row of
/// that game, whether or not several collections hold the same card.
fn pokemon_card_ids(rows: &[Json]) -> Vec<i64> {
    rows.iter()
        .filter(|row| game_of(row) == POKEMON)
        .filter_map(|row| numeric_id(&row_text(row, "card_id")))
        .collect::<BTreeSet<i64>>()
        .into_iter()
        .collect()
}

/// The market this route prices from: the two Pokémon reads, and beside them every
/// other game's own database.
///
/// The seam exists for the same reason [`super::portfolio::GamePriceSource`] does —
/// see [`price_other_games`] — but it buys something here that no socket could:
/// whether one game's slowness spends the Pokémon window is a fact about *this*
/// schedule, and a test that waits on real seconds cannot tell it apart from a loaded
/// machine. The market of a test spends virtual seconds on a paused clock and the
/// window is measured exactly.
pub(crate) trait Market: Send + Sync {
    /// Is there a marketplace database to price Pokémon from at all? A deployment
    /// without one has no price read to attempt, which the answer reports as
    /// [`SERIES_ERROR`] rather than as a graph of nothing.
    fn is_configured(&self) -> bool;

    /// `card_id → blueprint_id` for these Pokémon public ids.
    fn pokemon_blueprints(
        &self,
        card_ids: Vec<i64>,
    ) -> BoxFuture<'_, std::result::Result<HashMap<String, String>, String>>;

    /// The sold rows of these Pokémon blueprints.
    fn pokemon_sold(
        &self,
        blueprints: Vec<i64>,
    ) -> BoxFuture<'_, std::result::Result<Vec<Json>, String>>;

    /// Every game but Pokémon, out of its own database: its catalog corrects its
    /// rows' blueprints in place and its sold medians are added to `sold`. What it
    /// answers with is the report [`price_other_games`] gives the main series — how
    /// each game ended, not an error — because "held and unpriced" covers two very
    /// different facts: a game this platform never prices, and a read that failed
    /// this time. Only the second makes this answer the prices-unavailable one.
    ///
    /// `keep_alive` is what every read this hop starts holds until that read's own future
    /// is destroyed: the valuation hands down its admission, so its slot and its seller's
    /// claim are given back when the last reader is gone rather than when the call was
    /// dropped and an abort merely requested.
    fn other_games<'a>(
        &'a self,
        rows: &'a mut Vec<Json>,
        sold: &'a mut Vec<Json>,
        keep_alive: KeepAlive,
    ) -> BoxFuture<'a, GamesReport>;
}

/// The real market: the marketplace pool of this state for Pokémon, the per-game
/// pools for the rest.
struct DatabaseMarket<'a> {
    state: &'a DomainState,
}

impl DatabaseMarket<'_> {
    /// The pool, or the reason this deployment has none, as the market's own error.
    fn pool(&self) -> std::result::Result<crate::sql::MarketplaceDb, String> {
        self.state
            .marketplace_db()
            .map_err(|error| error.message().to_string())
    }
}

impl Market for DatabaseMarket<'_> {
    fn is_configured(&self) -> bool {
        self.state.marketplace_db().is_ok()
    }

    fn pokemon_blueprints(
        &self,
        card_ids: Vec<i64>,
    ) -> BoxFuture<'_, std::result::Result<HashMap<String, String>, String>> {
        Box::pin(async move {
            let found = self
                .pool()?
                .query_json(POKEMON_BLUEPRINTS_SQL, &[SqlParam::IntArray(card_ids)])
                .await
                .map_err(|error| error.to_string())?;
            Ok(pokemon_blueprints(&found))
        })
    }

    fn pokemon_sold(
        &self,
        blueprints: Vec<i64>,
    ) -> BoxFuture<'_, std::result::Result<Vec<Json>, String>> {
        Box::pin(async move {
            self.pool()?
                .query_json(SOLD_BY_BLUEPRINT_SQL, &[SqlParam::IntArray(blueprints)])
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn other_games<'a>(
        &'a self,
        rows: &'a mut Vec<Json>,
        sold: &'a mut Vec<Json>,
        keep_alive: KeepAlive,
    ) -> BoxFuture<'a, GamesReport> {
        Box::pin(async move { price_other_games(self.state, rows, sold, keep_alive).await })
    }
}

/// The sold rows of this seller's cards, and the blueprints its rows are now priced
/// by.
///
/// This is the whole market read of a request: the Pokémon catalog pass and the sold
/// book that prices it, with every other game's own database through
/// [`price_other_games`] beside both — the same three steps as the main series, run
/// against each other. [`pokemon_card_ids`] is what decides whether the Pokémon half
/// happens at all: a list of another game's cards asks neither of its queries. [`POKEMON_READ_TIMEOUT`] bounds the two Pokémon queries
/// together and the other games share their own window, so the wait this route can
/// add to a request is eight seconds whatever the market is doing. The rows are
/// returned as they were read: dropping the outliers and keying them into a book is
/// arithmetic over everything the seller sold, and the answer does it on the blocking
/// pool with the series.
///
/// A read that fails leaves its cards **held and unpriced** rather than failing the
/// request: the lists themselves are Firestore data, and a graph that cannot price a
/// card still shows the card. What it cannot do is pretend the series it then draws
/// is the seller's worth, so a failed read is reported to the answer as well as the
/// log.
///
/// The other games report themselves the way the main series reads them, through
/// [`price_other_games`], and their report is what decides whether their half of that
/// rule applies: a game whose read **failed** this time is a missing piece of the
/// valuation, so the answer is the prices-unavailable one, while a game this platform
/// never prices — no database configured for it, no sold table in the one it has, or
/// one of the games past the cap that keeps one request from opening a hundred pools —
/// is a card with no price on Pokoin and nothing wrong with this request. The lists
/// then answer with their items held and unpriced, exactly as a Pokémon card the
/// catalog does not name a blueprint for.
async fn read_collection_book(
    market: &impl Market,
    rows: &mut Rows,
    keep_alive: KeepAlive,
) -> PriceRead {
    if rows.rows().is_empty() {
        return PriceRead::complete(Vec::new());
    }
    let ids = pokemon_card_ids(rows.rows());
    // No Pokémon card among them means no Pokémon query of any kind, and that is not
    // merely the empty round trip saved: a deployment whose Pokémon pool is down or
    // unconfigured has nothing to fail here, and a Riftbound seller must not be told
    // their series is missing because a database they never use was unwell.
    if ids.is_empty() {
        let mut sold = Vec::new();
        let games = market
            .other_games(rows.rows_mut(), &mut sold, keep_alive)
            .await;
        return PriceRead {
            sold,
            unavailable: !games.complete(),
        };
    }
    if !market.is_configured() {
        tracing::warn!("portfolio collections have no marketplace database to price from");
        return PriceRead::unavailable();
    }
    let deadline = tokio::time::Instant::now() + POKEMON_READ_TIMEOUT;
    let mut sold: Vec<Json> = Vec::new();

    // The two Pokémon reads back to back on one window, and the other games beside
    // them on their own. The halves share nothing to write: the sold query is asked
    // for the blueprints this window's own catalog named, and a game corrects only the
    // rows of its own game. Asked in sequence instead — or with the second Pokémon
    // read waiting on the games the way a join that finishes both does — a game that
    // spent its whole window took part of the Pokémon one with it and expired a market
    // that had answered in time.
    let pokemon = async {
        let by_card = match tokio::time::timeout_at(deadline, market.pokemon_blueprints(ids)).await
        {
            Ok(Ok(found)) => found,
            Ok(Err(error)) => {
                tracing::warn!(
                    %error,
                    "collection blueprints are unavailable; those cards stay unpriced"
                );
                return (HashMap::new(), Vec::new(), true);
            }
            Err(_elapsed) => {
                tracing::warn!("collection blueprints timed out; those cards stay unpriced");
                return (HashMap::new(), Vec::new(), true);
            }
        };
        // The blueprints the catalog named, not the ones the rows will carry once the
        // games have had them: a Riftbound blueprint id has no business in a Pokémon
        // sold query.
        let blueprints = by_card
            .values()
            .filter_map(|blueprint| numeric_id(blueprint))
            .collect::<BTreeSet<i64>>();
        let read = if blueprints.is_empty() {
            Ok(Ok(Vec::new()))
        } else {
            tokio::time::timeout_at(
                deadline,
                market.pokemon_sold(blueprints.into_iter().collect()),
            )
            .await
        };
        match read {
            Ok(Ok(found)) => (by_card, found, false),
            Ok(Err(error)) => {
                tracing::warn!(
                    %error,
                    "collection sold prices are unavailable; those cards stay unpriced"
                );
                (by_card, Vec::new(), true)
            }
            Err(_elapsed) => {
                tracing::warn!("collection sold prices timed out; those cards stay unpriced");
                (by_card, Vec::new(), true)
            }
        }
    };
    let ((by_card, pokemon_sold, unavailable), games) = tokio::join!(
        pokemon,
        market.other_games(rows.rows_mut(), &mut sold, keep_alive)
    );
    apply_pokemon_blueprints(rows.rows_mut(), &by_card);
    sold.extend(pokemon_sold);
    PriceRead {
        sold,
        unavailable: unavailable || !games.complete(),
    }
}

/// The sold rows this answer is priced out of, and whether all of the market read
/// arrived. The rows are handed over unfiltered on purpose: the outlier filter and
/// the book are the first thing the blocking hop does with them, so a seller with
/// hundreds of sales is not the reason an I/O thread is busy.
pub struct PriceRead {
    pub sold: Vec<Json>,
    /// A read this answer needed did not happen — no market database, a query that
    /// failed, or one that ran out its window. There is then no series to draw *and*
    /// no price to show, whatever part of the market did answer: [`price_body`] is
    /// what makes that true, and the answer carries [`SERIES_ERROR`] beside the lists.
    pub unavailable: bool,
}

impl PriceRead {
    fn complete(sold: Vec<Json>) -> Self {
        Self {
            sold,
            unavailable: false,
        }
    }

    fn unavailable() -> Self {
        Self {
            sold: Vec::new(),
            unavailable: true,
        }
    }
}

/// The `seriesError` value of an answer whose price reads did not happen. The request
/// is still a 200: the seller's lists are Firestore data, and a market outage is not a
/// reason to tell them their collection is gone.
pub const SERIES_ERROR: &str = "prices_unavailable";

/// The body of an answer, from the rows the read left behind and what it brought back.
///
/// A market that did not answer prices **nothing**, not the part of it that did. The
/// other games fill their own sold rows beside a Pokémon read that failed, and a book
/// out of those would give a Riftbound card its `pricePkn` while the answer says there
/// is no series to draw: a number beside `seriesError` is a number the client is
/// simultaneously told not to trust. So the book is empty too, every item comes back
/// unpriced, and the one thing the answer is confident about is the seller's own lists.
fn price_body(
    rows: &Rows,
    sold: &[Json],
    collections: &[Collection],
    today: &str,
    unavailable: bool,
    saved: Option<&str>,
) -> Json {
    let book = if unavailable {
        Book::new()
    } else {
        sold_price_book(sold)
    };
    let days = if unavailable {
        Vec::new()
    } else {
        collection_days(rows, &book, today)
    };
    let day = last_day(&days, today);
    let mut body = answer_body(collections, rows, &book, &days, &day, saved);
    if unavailable {
        body["seriesError"] = Json::from(SERIES_ERROR);
    }
    body
}

/// Everything the answer's maths needs, shared rather than moved: the blocking task
/// and the request that handed the work over both need to read it, and a seller's sold
/// rows are the largest thing in this body — neither of them copies them.
#[derive(Clone)]
struct Priced {
    rows: Arc<Rows>,
    sold: Arc<Vec<Json>>,
    collections: Arc<Vec<Collection>>,
    saved: Arc<Option<String>>,
    today: Arc<String>,
    unavailable: bool,
}

impl Priced {
    fn body(&self) -> Json {
        price_body(
            &self.rows,
            &self.sold,
            &self.collections,
            &self.today,
            self.unavailable,
            self.saved.as_deref(),
        )
    }

    /// The same answer with no market behind it: the seller's lists, nothing priced.
    /// This is what a read that did not happen answers with, and what an answer whose
    /// own arithmetic died falls back to, because those two are the same failure as
    /// far as the seller is concerned.
    fn without_prices(&self) -> Self {
        Self {
            sold: Arc::new(Vec::new()),
            unavailable: true,
            ..self.clone()
        }
    }
}

/// The arithmetic of one answer on the blocking pool, with what admitted the valuation
/// travelling into the task as the shared owner of it. The guards come back when this
/// ends — or, if a game read of the same valuation was still being destroyed, when that
/// reader's future was.
///
/// A valuation that ran past its deadline stopped *waiting*, not *working*: [priced]
/// hands this permit over and lets the task run on beside the request it was made for,
/// because a pool that gave its permit back at the deadline would let every timed-out
/// request start that same computation again, and the limit would be a limit on the
/// waiting rather than on the work.
///
/// A panic here is arithmetic dying over data this request already holds, and the
/// seller's lists *are* that data: what is lost is the series, which is exactly what a
/// market that did not answer loses. So the answer is the same one — 200, the lists, no
/// series, the reason beside them — and never a 500 that would tell a seller their save
/// had failed after it had already committed. The `JoinError` is still logged as an
/// error: this is a bug in this crate, not an outage, and it has to be findable.
async fn compute(
    admission: Arc<Admission<'static>>,
    maths: impl FnOnce() -> Json + Send + 'static,
    fallback: impl FnOnce() -> Json,
) -> Json {
    let computation = tokio::task::spawn_blocking(move || {
        let _admission = admission;
        maths()
    });
    match computation.await {
        Ok(body) => body,
        // The task died of a panic, or of its thread pool shutting down.
        Err(error) => {
            tracing::error!(
                %error,
                "the portfolio collections series could not be computed; the lists answer without it"
            );
            fallback()
        }
    }
}

/// The answer of a valuation that did not run: the seller's lists, every card unpriced,
/// no series, the reason beside them, and the id of a write that committed. It is the
/// body of [`Priced::without_prices`] out of the data the request already had in hand
/// and **nothing else** — which is what lets a request that found no slot answer it
/// without having read a market, and a save that committed still be a 200 with its own
/// id after the market it asked for prices refused to admit it.
fn unpriced_answer(today: &str, collections: &[Collection], saved: Option<&str>) -> Response {
    let valued = valued_collections(collections);
    let priced = Priced {
        rows: Arc::new(Rows::new(valued)),
        sold: Arc::new(Vec::new()),
        collections: Arc::new(valued.to_vec()),
        saved: Arc::new(saved.map(str::to_string)),
        today: Arc::new(today.to_string()),
        unavailable: true,
    };
    json_cached(StatusCode::OK, priced.body(), "private, no-store")
}

/// The admitted half of [`priced`]: the whole market read, then the arithmetic the
/// caller hands in over what that read brought back.
///
/// That arithmetic is a parameter rather than a call to [`Priced::body`] because the
/// second half of a valuation is the half nothing else in this file can lengthen on
/// purpose: a paused clock has no effect on computation, and a test that wants to be
/// inside the arithmetic when its twelve seconds are up has to be given the arithmetic
/// to be inside. Production passes [`Priced::body`] and gets exactly what it got before.
async fn valuation(
    market: &impl Market,
    today: &str,
    admission: Arc<Admission<'static>>,
    collections: &[Collection],
    saved: Option<&str>,
    arithmetic: impl FnOnce(Priced) -> Json + Send + 'static,
) -> Response {
    let valued = valued_collections(collections);
    let mut rows = Rows::new(valued);
    // The slot and the seller's claim are held across these reads and handed into the
    // arithmetic with them: they pay for the valuation as a whole. A deadline that fires
    // in here drops this future — and it hands the same guard to every game read it
    // started, so the guards come back only when those futures are destroyed as well
    // (`the_slot_and_the_claim_come_back_when_the_last_reader_is_gone`), not when the
    // abort was merely requested (`the_deadline_ends_the_game_reads_before_it_gives_the_slot_back`).
    let read = read_collection_book(market, &mut rows, KeepAlive::of(&admission)).await;
    let priced = Priced {
        rows: Arc::new(rows),
        sold: Arc::new(read.sold),
        collections: Arc::new(valued.to_vec()),
        saved: Arc::new(saved.map(str::to_string)),
        today: Arc::new(today.to_string()),
        unavailable: read.unavailable,
    };
    let task = priced.clone();
    let body = compute(
        admission,
        move || arithmetic(task),
        move || priced.without_prices().body(),
    )
    .await;
    json_cached(StatusCode::OK, body, "private, no-store")
}

/// One valuation, bounded: admission first, then [`valuation`] under a deadline that
/// runs from the moment of that admission over the reads and the arithmetic together.
///
/// The order is the point, and it is the same for both bounds. A market read costs the
/// market the same whoever asks for it, and it is the arithmetic that costs this process;
/// a request that read the market first and only then looked for a free slot had already
/// spent somebody else's database time on a valuation it was not going to run, and still
/// queued its arithmetic behind the four it was told not to start. So a request that finds
/// its seller already valuing, or finds no slot, answers [`unpriced_answer`] in the same
/// poll it was called in, having asked the market nothing — and a request that gets both
/// cannot cost more than `deadline` for its two halves together.
///
/// Neither bound, and no failure inside either, changes what the seller is told about a
/// write: `saved` is carried into the fallback body because a list that committed is a
/// list the seller has, whatever the prices of the market that refused to value it
/// happen to say.
async fn priced(
    market: &impl Market,
    bounds: &Bounds,
    today: &str,
    uid: &str,
    collections: &[Collection],
    saved: Option<&str>,
) -> Response {
    priced_arithmetic(market, bounds, today, uid, collections, saved, |task| {
        task.body()
    })
    .await
}

/// [`priced`] with the arithmetic of the valuation handed to it rather than taken from
/// the seller's book. What production hands is [`Priced::body`], and what a test hands is
/// a computation it can watch: the deadline is one budget over the reads and this half
/// together, and the only way to be inside the second of them when it fires is to be
/// given the second of them to be inside.
async fn priced_arithmetic(
    market: &impl Market,
    bounds: &Bounds,
    today: &str,
    uid: &str,
    collections: &[Collection],
    saved: Option<&str>,
    arithmetic: impl FnOnce(Priced) -> Json + Send + 'static,
) -> Response {
    // One valuation per seller, asked for before the slot and before the first read:
    // whoever is already valuing for this uid is holding a slot for the length of their
    // own work, and a second valuation beside it is that work again. `Drop` is what
    // gives the claim back — the answer, the deadline, and a panic on the way to either
    // — and this is the shared owner of it: the arithmetic on the blocking pool and every
    // game read the valuation started each hold a clone, so a valuation that ran past its
    // deadline keeps its seller out of a second one beside it until that arithmetic ends
    // and until the runtime has destroyed the readers it aborted.
    let Some(claim) = claim_uid(bounds.claims, uid) else {
        tracing::warn!(
            per_seller = MAX_CONCURRENT_VALUATIONS_PER_SELLER,
            "this seller already has a portfolio collections valuation running; this one answers unpriced"
        );
        return unpriced_answer(today, collections, saved);
    };
    let Ok(permit) = bounds.permits.try_acquire() else {
        tracing::warn!(
            slots = MAX_CONCURRENT_VALUATIONS,
            "every portfolio collections valuation slot is busy; this one answers unpriced"
        );
        return unpriced_answer(today, collections, saved);
    };
    let admission = Arc::new(Admission {
        _claim: claim,
        _permit: permit,
    });
    match tokio::time::timeout(
        bounds.deadline,
        valuation(market, today, admission, collections, saved, arithmetic),
    )
    .await
    {
        Ok(response) => response,
        Err(_elapsed) => {
            tracing::error!(
                seconds = bounds.deadline.as_secs(),
                "the portfolio collections valuation ran past its deadline; the lists answer without prices"
            );
            unpriced_answer(today, collections, saved)
        }
    }
}

/// The answer of every method of this route: the seller's lists, each card priced
/// as of the last day of its series, and the series of every list. The lists are the
/// ones the caller read — or, after a write, the ones its own transaction read with
/// the write applied — because a store that fails after a committed write must not
/// turn a 200 into an error. At most
/// [`MAX_COLLECTIONS`](crate::domain::portfolio_collections::MAX_COLLECTIONS) of
/// them are valued and named: a read hands over more so the write check can count
/// everything, and the newest past that ceiling are dropped rather than priced.
///
/// The maths — the price book out of the sold rows, then every list against every day
/// of the window — is parked on the blocking pool: it is pure arithmetic over data
/// already in hand, and a seller with the full allowance of lists and cards would
/// otherwise hold an I/O thread through it. That hop cannot fail the request either,
/// which is why this returns a response rather than a [`Result`]: everything it needs
/// to answer is already in hand, and the only thing left to lose is the series.
async fn answer(
    state: &DomainState,
    uid: &str,
    collections: &[Collection],
    saved: Option<&str>,
) -> Response {
    let today = utc_day_key_ms(state.clock().now().timestamp_millis());
    let bounds = bounds_for(state);
    priced(
        &DatabaseMarket { state },
        &bounds,
        &today,
        uid,
        collections,
        saved,
    )
    .await
}

async fn collections_inner(
    state: &DomainState,
    method: &Method,
    query: &HashMap<String, String>,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Response> {
    let claims = require_claims(state, headers).await?;
    let uid = owner_uid(&claims.uid)?;
    let firestore = state.firestore()?;
    let action = query.get("action").map(String::as_str).unwrap_or("");
    // Only a POST writes, and only these two actions do; a read — HEAD included,
    // which axum routes to the GET handler as the history route does — carries no
    // action at all. A write answers from the state its transaction read, so the
    // list the seller just stored is in the answer without a second read of the
    // store after the commit.
    let (collections, saved) = match (method.as_str(), action) {
        ("GET" | "HEAD", "") => (list_collections(&firestore, uid).await?, None),
        ("POST", "save") => {
            let save = Save::from_body(&write_body(body)?)?;
            let (collections, id) = apply_save(
                &firestore,
                uid,
                &save,
                state.clock().now().timestamp_millis(),
            )
            .await?;
            (collections, Some(id))
        }
        ("POST", "delete") => {
            let id = delete_body_id(&write_body(body)?)?;
            (delete_collection(&firestore, uid, &id).await?, None)
        }
        _ => return Err(unknown_action_error()),
    };
    Ok(answer(state, uid, &collections, saved.as_deref()).await)
}

/// `GET /api/marketplace-portfolio-collections` reads; `POST ?action=save` and
/// `POST ?action=delete` write. All three answer the same body.
pub async fn marketplace_portfolio_collections(
    State(state): State<DomainState>,
    method: Method,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    body: Bytes,
) -> Response {
    match collections_inner(&state, &method, &query, &headers, &body).await {
        Ok(response) => response,
        Err(error) => collections_error(*error),
    }
}

/// The `{ error, code }` body of the crate, `private, no-store` like every other
/// answer of this route: these are the seller's own lists and their worth.
fn collections_error(error: ApiError) -> Response {
    let reported = error.status();
    if reported.is_server_error() {
        tracing::error!(%error, "marketplace-portfolio-collections failed");
    }
    let status = if reported.is_client_error() || reported.is_server_error() {
        reported
    } else {
        StatusCode::INTERNAL_SERVER_ERROR
    };
    json_cached(status, error.body(), "private, no-store")
}

/// `Allow: GET, POST` — what every other method of this path gets, `OPTIONS`
/// included, the way the history route answers its own fallback.
pub async fn portfolio_collections_other() -> Response {
    let mut response = method_not_allowed("GET, POST");
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}
