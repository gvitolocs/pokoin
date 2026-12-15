//! Site journey steps (`POST /api/marketplace-ux-event`).
//!
//! One row per step of a visitor's journey — a page seen, an account created, a
//! first listing published, a phone paired, a checkout finished — in
//! `public.marketplace_ux_events` (scripts/sql/148_marketplace_ux_events.sql).
//! The card-event route cannot hold these: it needs a card id and its table is
//! keyed on one, while most of these steps have no card at all.
//!
//! Nothing here identifies an account. A token is checked for whether it
//! verifies, never for what it says, and the browser's two ids are random values
//! the client minted for itself. A `path` is a route pattern, not a URL: every
//! segment that follows a name, code or place is a placeholder. The metadata keys
//! are allowlisted so none of them is free text except a search query, which is
//! cut to 80 characters, never sent from the users tab and never sent when it
//! holds an `@`. The client ip and user agent are not read.
//!
//! Three bounds sit in front of the table, in this order: `POKOIN_UX_EVENTS`
//! (default off — the route validates and answers 204 and stores nothing),
//! `POKOIN_UX_EVENTS_PER_MINUTE` for this process, and the same minute's ceiling
//! doubled as a condition on the insert itself, which holds however many API
//! processes are running. `job ux-events-retention` prunes what gets in.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::State;
use axum::response::Response;
use serde_json::{json, Value};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::{empty_no_content, parse_json_body};
use crate::error::ApiError;
use crate::state::{DomainState, OptionalUser};

/// A journey event is a name, two ids, a path and a handful of short fields.
/// Anything bigger is not an event, and 8 KiB is far above the largest one the
/// site sends. The API's global limit is 10 MiB, so this route sets its own.
pub const UX_EVENT_BODY_LIMIT_BYTES: usize = 8 * 1024;

/// Both ids are 128-bit hex the browser generated, so a real one is 32
/// characters of `[A-Za-z0-9_-]`. The range leaves room for a different
/// generator without admitting a value that is not an id.
const ID_MIN_CHARS: usize = 16;
const ID_MAX_CHARS: usize = 64;

const PATH_MAX_CHARS: usize = 200;
const PATH_SEGMENT_MAX_CHARS: usize = 40;
const TYPE_MAX_CHARS: usize = 40;
const QUERY_MAX_CHARS: usize = 80;
const CODE_MAX_CHARS: usize = 64;
const TAB_MAX_CHARS: usize = 16;

/// A path segment after one of these names is a username, an invite code, a
/// seller id or free text — never a route. Such a path is dropped whole.
/// `players` joins the list with the underscore allowed in a slug: a handle is
/// the one thing that reaches a path through that route.
const PATH_PERSON_SEGMENTS: &[&str] = &[
    "users", "messages", "join", "location", "seller", "sellers", "profile", "u", "players",
];

/// Search tabs whose result rows are accounts, where a query is a name or an
/// email. The count is kept; the text is not.
const UX_USERS_TABS: &[&str] = &["users", "user", "sellers", "seller", "account", "profile"];

/// Every parameter name in the site's route tables (`solid/src/routes/*.js`), so a
/// `:name` segment says this site has that route. A client inventing `:alice_smith`
/// stores no path. `ROUTE_PARAMS` in `market/src/ux-journey.js` is the same list,
/// and `solid/src/ux-journey-steps.test.js` reads the route files and fails if a
/// new parameter is missing from either copy.
const UX_ROUTE_PARAMS: &[&str] = &[
    "artistSlug",
    "cardId",
    "categoryId",
    "code",
    "deckId",
    "decklistId",
    "eraId",
    "id",
    "kind",
    "lang",
    "listingId",
    "location",
    "playerId",
    "slug",
    "topicId",
    "username",
];

/// Insert tasks allowed in flight at once. Each one holds a connection from the
/// shared commerce writer pool, whose acquire timeout is 200 ms, so an unbounded
/// flood of telemetry would starve the writes that actually matter.
const UX_INSERT_PERMITS: usize = 16;

/// Every step the site records. A step that is not here is a bug in the client
/// or someone inventing an event type at request time; either way it is refused,
/// because an unbounded name space in a column the reports group on is how a
/// junk table starts.
pub const UX_EVENT_TYPES: &[&str] = &[
    "page_view",
    "signup_started",
    "signup_completed",
    "signin_completed",
    "listing_started",
    "listing_published",
    "scan_started",
    "scan_phone_connected",
    "scan_first_item",
    "cart_add",
    "checkout_started",
    "checkout_completed",
    "buy_order_placed",
    "buy_order_cancelled",
    "search_submitted",
    "error_shown",
];

/// The only keys `metadata` may carry, and what each one is for: where in the
/// step (`type`, `tab`), what the search was and what it answered (`query`,
/// `resultCount`, `zeroResults`), which failure (`code`). A key the client invents
/// is dropped rather than stored, so nothing here becomes a place to put text.
const UX_METADATA_KEYS: &[&str] = &["type", "tab", "query", "resultCount", "zeroResults", "code"];

/// The id shape every event route accepts: `^[A-Za-z0-9_-]{16,64}$`.
///
/// Shared with the card-event route, which carries the same two ids in its
/// metadata. A value that does not match is dropped, never truncated into
/// shape: a near-miss id is somebody else's id, and a journey read that joined
/// on it would merge two strangers.
pub fn clean_id(value: &str) -> Option<String> {
    let text = value.trim();
    let chars = text.chars().count();
    if !(ID_MIN_CHARS..=ID_MAX_CHARS).contains(&chars) {
        return None;
    }
    if !text
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    Some(text.to_string())
}

fn capped_text(value: &Value, max: usize) -> Option<String> {
    let text = value.as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    Some(text.chars().take(max).collect())
}

/// A step code is a stable identifier — an API error code or a component name —
/// so it keeps only the characters one of those can contain. Free text, a message
/// and anything that looks like a stack frame are dropped to nothing.
fn capped_code(value: &Value, max: usize) -> Option<String> {
    let text = capped_text(value, max)?;
    let safe: String = text
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
        .take(max)
        .collect();
    (!safe.is_empty()).then_some(safe)
}

/// The second line of the rule the client applies first: a stored path is a
/// ROUTE, so every segment is either a placeholder for a parameter this site's
/// route tables have (`UX_ROUTE_PARAMS`) or a slug in the class the client fills
/// with, and a slug that sits where a person, an invite code or a free-text name
/// lives is a value. Anything else stores NULL — an id, a dotted host, a
/// capitalised name, a path long enough to be data. The cut at `?` and `#` also
/// drops a trailing optional-parameter marker, which is the one thing about a
/// pattern that changes nothing about which route it is.
pub(crate) fn clean_path(value: Option<&Value>) -> Option<String> {
    let text = value
        .and_then(Value::as_str)
        .map(|raw| raw.split(['?', '#']).next().unwrap_or_default().trim())
        .filter(|text| text.starts_with('/'))?;
    if text == "/" {
        return Some("/".to_owned());
    }
    let mut previous = "";
    let mut out = String::with_capacity(text.len().min(PATH_MAX_CHARS));
    for segment in text.split('/') {
        if segment.is_empty() {
            // A double slash is a malformed URL, not a route.
            if !out.is_empty() {
                return None;
            }
            continue;
        }
        let name = segment.trim_end_matches('?');
        // A placeholder is a route parameter only if the site's route tables have
        // that parameter: `:cardId` is a pattern, `:alice_smith` is a name someone
        // put behind a colon. The list is `ROUTE_PARAMS` in the client's mirror.
        let placeholder = name
            .strip_prefix(':')
            .is_some_and(|param| UX_ROUTE_PARAMS.contains(&param));
        // The same class the client fills a parameter with (`FILLABLE_VALUE` in
        // market/src/ux-journey.js), so a value one side can produce is never
        // refused by the other and the path is never lost to the disagreement.
        let slug = segment.len() <= PATH_SEGMENT_MAX_CHARS
            && segment
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_'));
        if !(placeholder || slug) {
            return None;
        }
        // The client sends a placeholder after one of these names. A real value
        // there is a username, a handle, an invite code or a location label.
        if slug && PATH_PERSON_SEGMENTS.contains(&previous) {
            return None;
        }
        out.push('/');
        out.push_str(segment);
        previous = name;
        if out.chars().count() > PATH_MAX_CHARS {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

fn counted(value: &Value) -> Option<i64> {
    let number = value.as_f64()?;
    if !number.is_finite() {
        return None;
    }
    let count = number.trunc() as i64;
    (0..=1_000_000).contains(&count).then_some(count)
}

pub fn clean_ux_metadata(value: &Value) -> Value {
    let Some(object) = value.as_object() else {
        return json!({});
    };
    // A query on an accounts tab is a name or an email, and an email is an
    // account identifier on any tab. The tab, the count and the zero-result flag
    // say everything worth knowing about that search, so the text is dropped
    // rather than cut: `OWNER RULE`, no account identifier.
    let tab = object
        .get("tab")
        .and_then(|raw| capped_text(raw, TAB_MAX_CHARS))
        .unwrap_or_default()
        .to_lowercase();
    let users_tab = UX_USERS_TABS.contains(&tab.as_str());
    let mut out = serde_json::Map::new();
    for key in UX_METADATA_KEYS {
        let Some(raw) = object.get(*key) else {
            continue;
        };
        match *key {
            "resultCount" => {
                if let Some(count) = counted(raw) {
                    out.insert((*key).to_string(), json!(count));
                }
            }
            "zeroResults" => {
                if let Some(flag) = raw.as_bool() {
                    out.insert((*key).to_string(), json!(flag));
                }
            }
            "code" => {
                if let Some(code) = capped_code(raw, CODE_MAX_CHARS) {
                    out.insert((*key).to_string(), json!(code));
                }
            }
            "query" if users_tab => {}
            "query" => {
                if let Some(query) =
                    capped_text(raw, QUERY_MAX_CHARS).filter(|text| !text.contains('@'))
                {
                    out.insert((*key).to_string(), json!(query));
                }
            }
            "tab" => {
                if let Some(tab) = capped_text(raw, TAB_MAX_CHARS) {
                    out.insert((*key).to_string(), json!(tab));
                }
            }
            _ => {
                if let Some(kind) = capped_text(raw, TYPE_MAX_CHARS) {
                    out.insert((*key).to_string(), json!(kind));
                }
            }
        }
    }
    Value::Object(out)
}

/// One accepted step, ready to insert. It has no field for an account: the
/// signed-in leg of a journey is a boolean, so nothing here can hold a uid, an
/// email or a name even if a client sent one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UxEvent {
    pub event_type: &'static str,
    pub session_id: Option<String>,
    pub visitor_id: Option<String>,
    pub signed_in: bool,
    /// The route pattern, or NULL for anything that was not one.
    pub path: Option<String>,
    pub card_id: Option<i64>,
    pub metadata: Value,
}

impl UxEvent {
    /// The row as JSON, for the tests and for anything that needs to say what
    /// this event stores without reading the insert.
    pub fn to_json(&self) -> Value {
        json!({
            "eventType": self.event_type,
            "sessionId": self.session_id,
            "visitorId": self.visitor_id,
            "signedIn": self.signed_in,
            "path": self.path,
            "cardId": self.card_id,
            "metadata": self.metadata,
        })
    }
}

/// The route's whole validation pass: name, ids, path, card hint, metadata.
///
/// An unusable event name is the client's mistake and answers 400. A malformed
/// id or an over-long string is not: the step still happened, so it is stored
/// with that key dropped rather than losing the journey to a bad session id.
#[allow(clippy::result_large_err)]
pub fn parse_ux_event(body: &Value, signed_in: bool) -> Result<UxEvent, ApiError> {
    let raw_type = body
        .get("eventType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    let Some(&event_type) = UX_EVENT_TYPES.iter().find(|name| **name == raw_type) else {
        return Err(ApiError::bad_request("Unknown journey event.").with_code("unknown_ux_event"));
    };
    Ok(UxEvent {
        event_type,
        session_id: body
            .get("sessionId")
            .and_then(Value::as_str)
            .and_then(clean_id),
        visitor_id: body
            .get("visitorId")
            .and_then(Value::as_str)
            .and_then(clean_id),
        signed_in,
        // A path is a route or nothing: a query a client was told not to send is
        // cut, and a value that never named a route at all is dropped rather than
        // stored as one.
        path: clean_path(body.get("path")),
        card_id: body
            .get("cardId")
            .and_then(Value::as_i64)
            .filter(|id| *id > 0),
        metadata: clean_ux_metadata(body.get("metadata").unwrap_or(&Value::Null)),
    })
}

/// The one statement the route writes with, and the reason the ceiling does not
/// depend on the process count: the row goes in only while the trailing minute
/// holds fewer than `$8` of them, and `$8` is the doubled rate the whole cluster
/// shares. A step the guard refuses is one statement that wrote nothing, so the
/// ceiling holds even when every API process believes it is the only one running.
///
/// The `limit` inside the count is what keeps the guard cheap: the read stops at
/// `$8` entries of `marketplace_ux_events_occurred_idx` rather than counting the
/// window, so the refusal of a flood costs an index scan of at most `$8` rows.
const GUARDED_UX_INSERT_SQL: &str = r#"
insert into public.marketplace_ux_events
  (event_type, session_id, visitor_id, signed_in, path, card_id, metadata)
select $1::text, $2::text, $3::text, $4::boolean, $5::text, $6::bigint, $7::jsonb
where (
    select count(*) from (
        select 1 from public.marketplace_ux_events
        where occurred_at > now() - interval '1 minute'
        limit $8::bigint
    ) held
) < $8::bigint
"#;

/// Stores one step, and says whether the database took it: `false` is the ceiling,
/// not a failure.
async fn record_ux_event(
    state: &DomainState,
    event: &UxEvent,
    ceiling: u64,
) -> Result<bool, sqlx::Error> {
    let stored = sqlx::query(GUARDED_UX_INSERT_SQL)
        .bind(event.event_type)
        .bind(&event.session_id)
        .bind(&event.visitor_id)
        .bind(event.signed_in)
        .bind(&event.path)
        .bind(event.card_id)
        .bind(&event.metadata)
        .bind(i64::try_from(ceiling).unwrap_or(i64::MAX))
        .execute(state.write_db())
        .await?;
    Ok(stored.rows_affected() > 0)
}

/// `POKOIN_UX_EVENTS`, read once when the process starts: `on` stores journey
/// rows. Unset, empty or anything else stores none — and the route still validates
/// and answers 204, because whether the table is being filled is never something a
/// visitor can act on. Default off: the web client that sends these steps is
/// published against a table nobody has agreed to grow yet.
const UX_EVENTS_SWITCH_ENV: &str = "POKOIN_UX_EVENTS";

/// `POKOIN_UX_EVENTS_PER_MINUTE`, read once at the same time: the most rows this
/// process stores in a minute.
const UX_EVENTS_RATE_ENV: &str = "POKOIN_UX_EVENTS_PER_MINUTE";

pub const UX_EVENTS_PER_MINUTE_DEFAULT: u64 = 600;

/// The rate is a reporting decision and not a tuning dial. Under one, a minute's
/// worth of steps is not a rate at all; over 6,000 the row count is a disk problem
/// on the host that already has one. Outside the range is clamped into it, and
/// something unparsable is the default rather than a surprise.
pub const UX_EVENTS_PER_MINUTE_MAX: u64 = 6_000;
const UX_EVENTS_PER_MINUTE_MIN: u64 = 1;

/// The database-side ceiling, in minutes of the process rate. Because it is one
/// condition on the insert rather than a counter in each process, N processes
/// store at most this many rows in a trailing minute between them.
pub const UX_EVENTS_DB_CEILING_MINUTES: u64 = 2;

const MINUTE_MS: u128 = 60_000;

/// The three keys the card-event route borrows from this route. They ride the same
/// switch: on a card event they exist only so a gesture can be read in journey
/// order next to the stored steps.
pub const UX_JOURNEY_FIELDS: &[&str] = &["sessionId", "visitorId", "path"];

fn env_setting(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
}

/// `POKOIN_UX_EVENTS=on`, and only that: unset is off, so is `1`, so is a typo.
fn switch_on(raw: Option<&str>) -> bool {
    raw == Some("on")
}

/// Where the minute's rate came from, which the boot log says so that a site
/// reading 600 knows whether anyone asked for 600.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UxRateSource {
    /// the value in the environment, used as asked
    Env,
    /// the environment held a number outside `1..=6000`, and the range cut it
    Clamped,
    /// unset, empty, or not a number: the default is what this process runs on
    Default,
}

impl UxRateSource {
    fn as_str(self) -> &'static str {
        match self {
            UxRateSource::Env => "env",
            UxRateSource::Clamped => "clamped",
            UxRateSource::Default => "default",
        }
    }
}

/// `POKOIN_UX_EVENTS_PER_MINUTE` and how much of it this process could honour: a
/// value that does not parse — negative, overflowing, text — is no rate at all, so
/// the default stands rather than a number the file might not have meant.
pub fn ux_events_rate(raw: Option<&str>) -> (u64, UxRateSource) {
    let Some(requested) = raw.and_then(|value| value.trim().parse::<u64>().ok()) else {
        return (UX_EVENTS_PER_MINUTE_DEFAULT, UxRateSource::Default);
    };
    let used = requested.clamp(UX_EVENTS_PER_MINUTE_MIN, UX_EVENTS_PER_MINUTE_MAX);
    let source = if used == requested {
        UxRateSource::Env
    } else {
        UxRateSource::Clamped
    };
    (used, source)
}

/// `POKOIN_UX_EVENTS_PER_MINUTE` inside `1..=6000`.
pub fn ux_events_per_minute(raw: Option<&str>) -> u64 {
    ux_events_rate(raw).0
}

/// A minute's worth of stored steps, spent one at a time and refilled evenly: 600
/// a minute is one every 100 ms. It never holds more than a minute, so a quiet
/// hour cannot be spent as a burst the moment traffic returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UxRateBucket {
    per_minute: u64,
    /// What it can hold, which is one minute's worth.
    ceiling: u64,
    filled: u64,
    /// Elapsed time not yet turned into a whole step, so calls that arrive closer
    /// than 100 ms apart still add up to a minute's worth over a minute.
    carry: u128,
    at_ms: i64,
}

impl UxRateBucket {
    fn new(per_minute: u64, at_ms: i64) -> Self {
        Self {
            per_minute,
            ceiling: per_minute,
            filled: per_minute,
            carry: 0,
            at_ms,
        }
    }

    /// Takes one step's worth, or refuses it when the minute is spent. A clock that
    /// moves backwards spends what it has and never mints anything.
    fn take(&mut self, at_ms: i64) -> bool {
        let elapsed = at_ms.saturating_sub(self.at_ms).max(0) as u64;
        self.at_ms = self.at_ms.max(at_ms);
        let accrued = u128::from(elapsed) * u128::from(self.per_minute) + self.carry;
        let minted = accrued / MINUTE_MS;
        self.carry = accrued % MINUTE_MS;
        // Whatever the gap measured, a refill cannot lift the bucket above a
        // minute's worth.
        let gained = u64::try_from(minted).unwrap_or(u64::MAX).min(self.ceiling);
        self.filled = self.filled.saturating_add(gained).min(self.ceiling);
        if self.filled == 0 {
            return false;
        }
        self.filled -= 1;
        true
    }
}

/// Every bound in front of the insert, decided once at start and shared by the
/// route and the card-event route.
pub(crate) struct UxGate {
    /// `POKOIN_UX_EVENTS=on`
    enabled: bool,
    /// `POKOIN_UX_EVENTS_PER_MINUTE`, clamped
    per_minute: u64,
    /// Whether that number was the one the environment asked for
    rate_source: UxRateSource,
    /// What one trailing minute may hold across every process: `per_minute` × 2.
    db_ceiling: u64,
    bucket: Mutex<UxRateBucket>,
    /// The pool insert slots come from. `None` is the process-wide one, which is
    /// what production runs on; a gate with a pool of its own is a test, so that
    /// asserting on the bound cannot spend another test's slots.
    pool: Option<Arc<Semaphore>>,
}

impl UxGate {
    fn from_env() -> Self {
        let (per_minute, rate_source) = ux_events_rate(env_setting(UX_EVENTS_RATE_ENV).as_deref());
        Self {
            enabled: switch_on(env_setting(UX_EVENTS_SWITCH_ENV).as_deref()),
            per_minute,
            rate_source,
            db_ceiling: per_minute.saturating_mul(UX_EVENTS_DB_CEILING_MINUTES),
            bucket: Mutex::new(UxRateBucket::new(per_minute, wall_ms())),
            pool: None,
        }
    }

    /// A gate built from arguments rather than the environment: the tests drive
    /// both halves of the switch and a minute of their own choosing, out of a pool
    /// of their own. The number is the one the caller asked for, which is all a
    /// test gate's `rate_source` can mean.
    #[cfg(test)]
    fn new(enabled: bool, per_minute: u64, at_ms: i64) -> Self {
        Self {
            enabled,
            per_minute,
            rate_source: UxRateSource::Env,
            db_ceiling: per_minute.saturating_mul(UX_EVENTS_DB_CEILING_MINUTES),
            bucket: Mutex::new(UxRateBucket::new(per_minute, at_ms)),
            pool: Some(Arc::new(Semaphore::new(UX_INSERT_PERMITS))),
        }
    }

    /// One step's worth of this minute.
    fn allow(&self, at_ms: i64) -> bool {
        let mut bucket = self
            .bucket
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        bucket.take(at_ms)
    }

    /// One in-flight slot, from the process-wide pool unless this gate has one of
    /// its own.
    fn try_insert_permit(&self) -> Option<OwnedSemaphorePermit> {
        match self.pool.as_ref() {
            Some(pool) => pool.clone().try_acquire_owned().ok(),
            None => take_insert_permit(),
        }
    }
}

/// The gate, built once per process from the environment: the boot line and every
/// request read the same answer, so a running API cannot change its own ceiling.
fn ux_gate() -> &'static UxGate {
    static GATE: OnceLock<UxGate> = OnceLock::new();
    GATE.get_or_init(UxGate::from_env)
}

/// The switch, as this process read it at start.
pub fn ux_events_enabled() -> bool {
    ux_gate().enabled
}

/// Says at start which way the switch is, once, before the first request — so the
/// boot log of a process records what it stores and at what rate. Counts only, and
/// the rate it is about to use rather than whatever the environment held.
pub fn log_ux_events_switch() {
    let gate = ux_gate();
    tracing::info!(
        stored = gate.enabled,
        per_minute = gate.per_minute,
        rate_source = gate.rate_source.as_str(),
        db_ceiling_per_minute = gate.db_ceiling,
        in_flight = UX_INSERT_PERMITS as u64,
        "marketplace-ux-event journey storage"
    );
}

/// Where a validated step went. Every answer but `Stored` is still a 204.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum UxAdmission {
    /// handed to an insert task
    Stored,
    /// `POKOIN_UX_EVENTS` is not `on`
    SwitchedOff,
    /// this process's minute is spent
    RateLimited,
    /// every in-flight insert slot is taken
    InFlightFull,
}

/// The bounds in front of the insert, cheapest first: the switch, this process's
/// minute, the in-flight bound. `at_ms` is the caller's clock, so the rate and its
/// refill are decided by code and not by the wall.
///
/// A step that passes all three can still be refused by the database ceiling; that
/// refusal is counted where it happens, in the insert task.
pub(crate) fn admit_ux_event(
    state: &DomainState,
    event: &UxEvent,
    gate: &UxGate,
    at_ms: i64,
) -> UxAdmission {
    if !gate.enabled {
        ux_event_dropped(UxAdmission::SwitchedOff);
        return UxAdmission::SwitchedOff;
    }
    if !gate.allow(at_ms) {
        ux_event_dropped(UxAdmission::RateLimited);
        return UxAdmission::RateLimited;
    }
    let Some(permit) = gate.try_insert_permit() else {
        ux_event_dropped(UxAdmission::InFlightFull);
        return UxAdmission::InFlightFull;
    };
    UX_QUEUED.fetch_add(1, Ordering::Relaxed);
    let state = state.clone();
    let ceiling = gate.db_ceiling;
    let event = event.clone();
    tokio::spawn(async move {
        let _permit = permit;
        match record_ux_event(&state, &event, ceiling).await {
            Ok(true) => {}
            // The trailing minute already holds its rows: another process or pod
            // stored what this one was about to.
            Ok(false) => ux_event_dropped(UxAdmission::RateLimited),
            Err(error) => tracing::warn!(%error, "marketplace-ux-event write failed"),
        }
        UX_QUEUED.fetch_sub(1, Ordering::Relaxed);
    });
    UxAdmission::Stored
}

/// The card-event route's three journey keys, taken back out while the journey
/// switch is off. They sit on a card event only so it can be read in journey order
/// next to a stored step; while no steps are stored they key a row to nothing, and
/// the event keeps its own keys.
pub fn drop_journey_keys(metadata: &mut Value, journey_stored: bool) {
    if journey_stored {
        return;
    }
    let Some(object) = metadata.as_object_mut() else {
        return;
    };
    for field in UX_JOURNEY_FIELDS {
        object.remove(*field);
    }
}

/// Insert tasks allowed in flight: the bound itself, and the two counters that
/// let one log line a minute say what it cost.
fn ux_insert_permits() -> &'static Arc<Semaphore> {
    static SEMAPHORE: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SEMAPHORE.get_or_init(|| Arc::new(Semaphore::new(UX_INSERT_PERMITS)))
}

/// One slot of that pool, or none when all `UX_INSERT_PERMITS` inserts are already
/// running: each holds a connection from the shared commerce writer pool, and a
/// step that finds none free is dropped rather than queued. Losing a row from a
/// reporting table is the lesser failure; starving the writes that move money is
/// not.
fn take_insert_permit() -> Option<OwnedSemaphorePermit> {
    let Ok(permit) = ux_insert_permits().clone().try_acquire_owned() else {
        return None;
    };
    Some(permit)
}

static UX_QUEUED: AtomicU64 = AtomicU64::new(0);
static UX_DROPPED: AtomicU64 = AtomicU64::new(0);

/// Inserts queued right now, and inserts dropped so far. The route's own test
/// stands at this seam: with every permit taken, a step must answer 204 and leave
/// both numbers where the previous request left them.
#[cfg(test)]
fn ux_insert_counts() -> (u64, u64) {
    (
        UX_QUEUED.load(Ordering::Relaxed),
        UX_DROPPED.load(Ordering::Relaxed),
    )
}

/// One line a minute at most, carrying only the two counts. A flood of dropped
/// telemetry is exactly the moment the log must not become a second flood, and no
/// request data belongs in it: the visitor's path and ids stay out.
fn note_ux_insert_dropped(dropped: u64, queued: u64) {
    static LAST: OnceLock<Mutex<(i64, u64)>> = OnceLock::new();
    let state = LAST.get_or_init(|| Mutex::new((0, 0)));
    let mut guard = match state.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    guard.1 += 1;
    let now = wall_ms();
    if now - guard.0 < 60_000 {
        return;
    }
    guard.0 = now;
    guard.1 = 0;
    tracing::warn!(dropped, queued, "marketplace-ux-event inserts dropped");
}

/// Wall clock in milliseconds, the only clock the gate reads. A journey step is
/// stamped by the database (`occurred_at default now()`), never by this value.
fn wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis() as i64)
        .unwrap_or(0)
}

/// Counts a step that was validated and not stored, whichever bound refused it.
/// The once-a-minute line is for the bounds that mean the site is outrunning the
/// table; a switch that is off by decision stores nothing and says nothing.
fn ux_event_dropped(reason: UxAdmission) {
    let dropped = UX_DROPPED.fetch_add(1, Ordering::Relaxed) + 1;
    if reason == UxAdmission::SwitchedOff {
        return;
    }
    note_ux_insert_dropped(dropped, UX_QUEUED.load(Ordering::Relaxed));
}

/// `POST /api/marketplace-ux-event`.
///
/// The 8 KiB cap is the router's own body limit, so an oversized request never
/// reaches this function.
///
/// Answers 204 before writing, as the card-event route does: a journey step is
/// never worth waiting on, and the table only exists once
/// `scripts/sql/148_marketplace_ux_events.sql` has been applied by hand, so the
/// write failure it produces until then is a log line and nothing the visitor
/// feels.
///
/// What happens after the 204 is the gate's answer and nothing else: a step is
/// stored while `POKOIN_UX_EVENTS` is `on`, within this process's minute, within
/// `UX_INSERT_PERMITS` in-flight inserts, and within the ceiling the insert
/// statement carries for the whole cluster. Losing a row from a reporting table is
/// the lesser failure; starving the writes that move money, or filling the disk, is
/// not. A step any bound refused is counted and answered the same as one it took.
#[allow(clippy::result_large_err)]
pub async fn ux_event_post(
    State(state): State<DomainState>,
    OptionalUser(claims): OptionalUser,
    body: Bytes,
) -> Result<Response, ApiError> {
    let parsed = parse_json_body(&body)?;
    // The claims are read for one bit and then dropped.
    let event = parse_ux_event(&parsed, claims.is_some())?;
    // The gate counts what it refuses, so the route has nothing to tally: every
    // answer below is the same 204.
    admit_ux_event(&state, &event, ux_gate(), wall_ms());
    Ok(empty_no_content())
}
