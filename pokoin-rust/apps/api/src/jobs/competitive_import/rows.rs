//! Pure mapping from Limitless API JSON to database row structs.
use super::Game;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const DAY_MS: i64 = 86_400_000;
pub(super) const MIN_PLAYERS: i64 = 4;
pub(super) const BIG_MIN_PLAYERS: i64 = 16;
pub(super) const FIRST_DAY: &str = "2015-01-01";
const YEAR_MS: i64 = 365 * DAY_MS;
const FRESH: i64 = 7 * DAY_MS;
const PLAY: &str = "https://play.limitlesstcg.com";

fn word(value: Option<&Value>) -> String {
    super::super::text(value).trim().to_string()
}

fn count(value: Option<&Value>) -> i64 {
    value
        .and_then(Value::as_i64)
        .or_else(|| value.and_then(Value::as_f64).map(|value| value as i64))
        .unwrap_or(0)
}

/// `<game>:<id>`, the way every non-Pokémon row of these tables is keyed, so a row
/// the scraper made is updated instead of doubled.
pub(super) fn ns(game: &Game, raw: &str) -> String {
    format!("{}:{}", game.id, raw.trim())
}

/// The page of one player's list of one event.
pub(super) fn player_url(api: &str, handle: &str) -> String {
    format!("{PLAY}/tournament/{api}/player/{handle}/decklist")
}

/// The day of an ISO date as `YYYY-MM-DD`, and nothing before 2015.
pub(super) fn day(value: Option<&Value>) -> Option<String> {
    let text = word(value);
    let day = text.get(..10)?;
    let shaped = day.len() == 10
        && day.bytes().enumerate().all(|(at, byte)| match at {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    shaped
        .then(|| day.to_string())
        .filter(|day| day.as_str() >= FIRST_DAY)
}

/// The middle of an ISO date as the day, so age is a comparison and not a calendar.
fn as_ms(day: Option<&String>) -> Option<i64> {
    let day = day?;
    pokoin_external::time_util::ms_from_iso(&format!("{day}T12:00:00.000Z"))
}

/// The words a cookie banner leaves on a page: never an event's name.
pub(super) fn is_banner(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "cookie",
        "consent",
        "gdpr",
        "accept all",
        "i agree",
        "got it",
    ]
    .iter()
    .any(|banner| lower.contains(banner))
}

/// An event's name, or nothing when it is empty or a banner.
pub(super) fn clean_name(value: Option<&Value>) -> Option<String> {
    let text = word(value);
    (!text.is_empty() && !is_banner(&text)).then(|| super::super::clipped(&text, 200))
}

/// `Select Options` is a menu's placeholder, not a format.
pub(super) fn is_placeholder(text: &str) -> bool {
    text.trim().eq_ignore_ascii_case("select options")
}

/// `STANDARD` is written `Standard`; labels with digits or dashes stay as-is.
pub(super) fn label(text: &str) -> String {
    let plain = text.trim();
    let caps = plain.len() >= 4 && plain.bytes().all(|b| b.is_ascii_uppercase());
    if !caps {
        return plain.to_string();
    }
    let mut chars = plain.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    format!("{}{}", first, chars.as_str().to_ascii_lowercase())
}

fn real_format(text: Option<&str>) -> Option<String> {
    text.map(str::trim)
        .filter(|text| !text.is_empty() && !is_placeholder(text))
        .map(label)
}

/// Event format: its own when meaningful; for `one_piece`, an API event without a
/// format of its own gets `None`; other games fall back to `newest` then default.
pub(super) fn format_label(game: &Game, own: Option<&str>, newest: Option<&str>) -> Option<String> {
    if game.id == "one_piece" {
        return real_format(own);
    }
    real_format(own)
        .or_else(|| real_format(newest))
        .or_else(|| Some(game.format.to_string()))
}

/// Game-level format (for replacing `Select Options` etc.). For `one_piece`, API
/// event formats (`EXTRA`) are ignored; only the newest site event's format counts.
pub(super) fn game_format(game: &Game, api: Option<&str>, stored: Option<&str>) -> String {
    if game.id == "one_piece" {
        return real_format(stored).unwrap_or_else(|| game.format.to_string());
    }
    real_format(api)
        .or_else(|| real_format(stored))
        .unwrap_or_else(|| game.format.to_string())
}

fn clean_key(text: &str, sep: char, keep: impl Fn(char) -> bool, max: usize) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in text.trim().chars() {
        if keep(c) {
            if gap && !out.is_empty() {
                out.push(sep);
            }
            out.push(c.to_ascii_lowercase());
            gap = false;
        } else {
            gap = true;
        }
    }
    out.trim_matches(sep).chars().take(max).collect()
}

/// An archetype id the way the tables hold them: lower case, one dash between the
/// words and nothing else (`Green-Rafflesimon` -> `green-rafflesimon`).
pub(super) fn slug(text: &str) -> String {
    clean_key(text, '-', |c| c.is_ascii_alphanumeric(), 64)
}

/// A player's handle as the scraper cut it, so a list keeps the id it has: runs of
/// anything outside letters, digits, `-` and `_` become one `_`, 32 characters, and
/// a handle that leaves nothing is the placing.
pub(super) fn handle(text: &str, placing: i64) -> String {
    let out = clean_key(
        text,
        '_',
        |c| c.is_ascii_alphanumeric() || c == '-' || c == '_',
        32,
    );
    if out.is_empty() {
        placing.to_string()
    } else {
        out
    }
}

/// A two-letter country, and only when the API says one.
fn country(value: Option<&Value>) -> Option<String> {
    let text = word(value).to_uppercase();
    (text.len() == 2 && text.chars().all(|c| c.is_ascii_alphabetic())).then_some(text)
}

/// What the tournament list says about one event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Seen {
    /// The API's own id: 24 hex characters, never an One Piece list number.
    pub api: String,
    pub id: String,
    pub name: Option<String>,
    /// The day as `YYYY-MM-DD`, `None` when there is no date worth writing.
    pub day: Option<String>,
    pub country: Option<String>,
    pub players: i64,
    pub format: Option<String>,
}

/// What a row says about the run that wrote it: when, and how many lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Stamp {
    pub at: i64,
    pub lists: i64,
}

/// A card of a decklist. `key` is `SET-NUMBER`, the way these rows name a card.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Card {
    pub section: String,
    pub key: String,
    pub name: String,
    pub count: f64,
    pub set: Option<String>,
    pub number: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) struct Standing {
    pub placing: i64,
    pub player: Option<String>,
    pub name: String,
    pub handle: String,
    pub country: Option<String>,
    pub deck: Option<String>,
    pub deck_name: Option<String>,
    pub list: Option<String>,
    pub wins: i64,
    pub losses: i64,
    pub ties: i64,
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug)]
pub(super) struct List {
    pub id: String,
    pub deck: Option<String>,
    pub deck_name: Option<String>,
    pub player: Option<String>,
    pub player_name: String,
    pub country: Option<String>,
    pub placing: i64,
    pub url: String,
    pub cards: Vec<Card>,
}

/// One event as the tables should hold it, with its standings and its lists.
#[derive(Clone, Debug)]
pub(super) struct Event {
    pub seen: Seen,
    pub format: Option<String>,
    pub country: Option<String>,
    pub winner: Option<String>,
    pub winner_id: Option<String>,
    pub standings: Vec<Standing>,
    pub lists: Vec<List>,
    pub raw: Value,
    pub url: String,
}

/// Row count written for one event across all tables.
pub(super) fn written(event: &Event) -> u64 {
    let cards: usize = event.lists.iter().map(|l| l.cards.len()).sum();
    let decks = event.standings.iter().filter(|r| r.deck.is_some()).count();
    let players = event
        .standings
        .iter()
        .filter(|r| r.player.is_some())
        .count();
    (1 + event.standings.len() + decks * 2 + players + event.lists.len() + cards) as u64
}

/// The list line of one event. An id that is not a plain word is not an event.
pub(super) fn seen(game: &Game, row: &Value) -> Option<Seen> {
    let api = word(row.get("id"));
    if api.is_empty() || !api.bytes().all(|byte| byte.is_ascii_alphanumeric()) || api.len() > 32 {
        return None;
    }
    let format = word(row.get("format"));
    Some(Seen {
        id: ns(game, &api),
        name: clean_name(row.get("name")),
        api,
        day: day(row.get("date")),
        country: country(row.get("country")),
        players: count(row.get("players")),
        format: (!format.is_empty() && !is_placeholder(&format)).then_some(format),
    })
}

/// Whether this event should be fetched:
/// - `one_piece`: at least 16 players and dated within the last 365 days.
/// - other games: at least 4 players and dated within the last 365 days; older or
///   undated events only with at least 16 players, or when the table already has a
///   row for that id (`in_table`).
///
/// Already-completed (`stamp.is_some()`) events are fetched again only when under
/// 7 days old.
pub(super) fn wanted(
    game: &Game,
    seen: &Seen,
    in_table: bool,
    stamp: Option<Stamp>,
    now: i64,
) -> bool {
    let event_ms = as_ms(seen.day.as_ref());
    let within_year = event_ms.is_some_and(|at| at + YEAR_MS >= now);
    let eligible = if game.id == "one_piece" {
        seen.players >= BIG_MIN_PLAYERS && within_year
    } else {
        seen.players >= MIN_PLAYERS && (within_year || seen.players >= BIG_MIN_PLAYERS || in_table)
    };
    if !eligible {
        return false;
    }
    match stamp {
        None => true,
        Some(_) => event_ms.is_some_and(|at| at + FRESH > now),
    }
}

/// The `deck` of a standings row: an id and a name, or nothing — it is `{}` when
/// the player did not submit one, and a deck filed under "Other" names no archetype.
/// For `one_piece`, API events carry only a leader code and no lists, so `deck_name`
/// is kept without `deck_id` (leaving One Piece archetypes to the One Piece site).
fn deck_of(game: &Game, value: Option<&Value>) -> (Option<String>, Option<String>) {
    let id = word(value.and_then(|deck| deck.get("id")));
    let name = word(value.and_then(|deck| deck.get("name")));
    if name.is_empty() || name.eq_ignore_ascii_case("other") || id.eq_ignore_ascii_case("other") {
        return (None, None);
    }
    let clean = super::super::clipped(&name, 160);
    if game.id == "one_piece" {
        return (None, Some(clean));
    }
    let key = if id.is_empty() { &name } else { &id };
    let slug = slug(key);
    ((!slug.is_empty()).then(|| ns(game, &slug)), Some(clean))
}

/// A card of a decklist, or nothing when it is a menu link read as a card
/// (`OP18-THE`, `EB05-ONE`): a set with a number that holds no digit is no card.
fn card(section: &str, item: &Value) -> Option<Card> {
    let name = word(item.get("name"));
    let set = word(item.get("set")).to_uppercase();
    let number = word(item.get("number")).to_uppercase();
    if name.is_empty() && set.is_empty() && number.is_empty() {
        return None;
    }
    if !set.is_empty() && !number.is_empty() && !number.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let key = match (set.as_str(), number.as_str()) {
        ("", "") => name.to_uppercase(),
        (_, "") => set.clone(),
        ("", _) => number.clone(),
        (set, number) => format!("{set}-{number}"),
    };
    if key.is_empty() {
        return None;
    }
    Some(Card {
        section: section.to_string(),
        name: super::super::clipped(if name.is_empty() { &key } else { &name }, 200),
        // A `leader` or a `base` is one card, so it carries no count of its own.
        count: item
            .get("count")
            .and_then(Value::as_f64)
            .filter(|count| *count > 0.0)
            .unwrap_or(1.0),
        set: (!set.is_empty()).then_some(set),
        number: (!number.is_empty()).then_some(number),
        key,
    })
}

/// The sections of one decklist: `{ "digimon": [...], "leader": {...} }`. `leader`
/// and `base` are a single object where every other section is a list. Duplicate
/// `(section, key)` entries in the same list have their counts summed.
pub(super) fn cards_of(decklist: Option<&Value>) -> Vec<Card> {
    let Some(Value::Object(sections)) = decklist else {
        return Vec::new();
    };
    let mut out: Vec<Card> = Vec::new();
    let mut index: HashMap<(String, String), usize> = HashMap::new();
    let mut push = |item: Card| {
        let pair = (item.section.clone(), item.key.clone());
        if let Some(&at) = index.get(&pair) {
            out[at].count += item.count;
        } else {
            index.insert(pair, out.len());
            out.push(item);
        }
    };
    for (section, part) in sections {
        let named = slug(section);
        let section = if named.is_empty() { "cards" } else { &named };
        match part {
            Value::Array(items) => {
                for item in items.iter().filter_map(|item| card(section, item)) {
                    push(item);
                }
            }
            Value::Object(_) => {
                if let Some(item) = card(section, part) {
                    push(item);
                }
            }
            _ => {}
        }
    }
    out
}

/// One row of `/standings`. A row nobody is placed on is not a result, and two rows
/// of one placing and one name are one row: the key holds no pair twice.
fn standing(game: &Game, api: &str, row: &Value) -> Option<Standing> {
    let placing = count(row.get("placing"));
    let raw = word(row.get("player"));
    let shown = word(row.get("name"));
    let name = if shown.is_empty() { raw.clone() } else { shown };
    if placing <= 0 || name.is_empty() {
        return None;
    }
    let handle = handle(&raw, placing);
    let (deck, deck_name) = deck_of(game, row.get("deck"));
    let cards = cards_of(row.get("decklist"));
    let record = row.get("record");
    Some(Standing {
        wins: count(record.and_then(|record| record.get("wins"))),
        losses: count(record.and_then(|record| record.get("losses"))),
        ties: count(record.and_then(|record| record.get("ties"))),
        player: (!raw.is_empty()).then(|| ns(game, &handle)),
        list: (!cards.is_empty()).then(|| ns(game, &format!("{api}_{handle}"))),
        placing,
        name: super::super::clipped(&name, 80),
        handle,
        country: country(row.get("country")),
        deck,
        deck_name,
        cards,
    })
}

/// The standings of an event, from `/standings`.
pub(super) fn standings_of(game: &Game, api: &str, rows: &[Value]) -> Vec<Standing> {
    let mut keys: HashSet<(i64, String)> = HashSet::new();
    let mut out: Vec<Standing> = rows
        .iter()
        .filter_map(|row| standing(game, api, row))
        .filter(|row| keys.insert((row.placing, row.name.clone())))
        .collect();
    out.sort_by(|a, b| a.placing.cmp(&b.placing).then_with(|| a.name.cmp(&b.name)));
    out
}

/// One event from the tournament list entry and `/standings`. `newest` is the
/// format of the newest event of the game that has one, and `now` is when this run
/// fetched it.
pub(super) fn event(
    game: &Game,
    list: &Seen,
    standings: &[Value],
    newest: Option<&str>,
    now: i64,
) -> Event {
    let standings = standings_of(game, &list.api, standings);
    let lists: Vec<List> = standings
        .iter()
        .filter_map(|row| {
            let id = row.list.clone()?;
            Some(List {
                id,
                deck: row.deck.clone(),
                deck_name: row.deck_name.clone(),
                player: row.player.clone(),
                player_name: row.name.clone(),
                country: row.country.clone(),
                placing: row.placing,
                url: player_url(&list.api, &row.handle),
                cards: row.cards.clone(),
            })
        })
        .collect();
    let list_count = lists.len();
    let first = standings.iter().find(|row| row.placing == 1);
    let date_label = list.day.clone().unwrap_or_default();
    let status = if as_ms(list.day.as_ref()).is_some_and(|at| at > now) {
        "upcoming"
    } else {
        "completed"
    };
    Event {
        seen: list.clone(),
        format: format_label(game, list.format.as_deref(), newest),
        country: list.country.clone(),
        winner: first.map(|row| row.name.clone()),
        winner_id: first.and_then(|row| row.player.clone()),
        url: format!("{PLAY}/tournament/{}/standings", list.api),
        lists,
        raw: json!({
            "status": status,
            "type": "online",
            "region": "OT",
            "dateLabel": date_label,
            "organizer": "",
            "api": { "at": now, "lists": list_count },
        }),
        standings,
    }
}
