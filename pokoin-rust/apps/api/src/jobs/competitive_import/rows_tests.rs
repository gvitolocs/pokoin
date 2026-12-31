//! Unit tests for pure API-to-row mapping (`rows.rs`).
use super::rows::{event, format_label, game_format, handle, seen, wanted, written, Stamp};
use super::Game;
use serde_json::json;

const OP: Game = Game {
    id: "one_piece",
    apis: &["OP"],
    format: "OP16",
};
const SWU: Game = Game {
    id: "star_wars",
    apis: &["SWU"],
    format: "Standard",
};
/// 2026-07-14T10:13:20Z
const NOW: i64 = 1_784_024_000_000;

fn mk(game: &Game, id: &str, date: Option<&str>, players: i64) -> super::rows::Seen {
    let mut row = json!({ "id": id, "name": "Cup", "players": players });
    if let Some(d) = date {
        row["date"] = json!(d);
    }
    seen(game, &row).unwrap()
}

#[test]
fn leader_and_base_objects_map_to_single_cards() {
    let list = seen(
        &SWU,
        &json!({
            "id": "aaa111", "name": "Sector Cup", "date": "2026-07-01T12:00:00.000Z",
            "players": 16, "format": "STANDARD"
        }),
    )
    .unwrap();
    let standings = json!([
        {
            "placing": 1, "name": "Player One", "player": "player_one", "country": "US",
            "deck": { "id": "Blue-Control", "name": "Blue Control" },
            "record": { "wins": 5, "losses": 0, "ties": 0 },
            "decklist": {
                "leader": { "name": "Hero Leader", "set": "SOR", "number": "001" },
                "base": { "name": "Home Base", "set": "SOR", "number": "022" },
                "units": [
                    { "name": "Unit Alpha", "set": "SOR", "number": "040", "count": 2 },
                    { "name": "Unit Alpha", "set": "SOR", "number": "040", "count": 1 },
                    { "name": "Menu Junk", "set": "OP18", "number": "THE", "count": 1 }
                ]
            }
        }
    ]);
    let ev = event(&SWU, &list, standings.as_array().unwrap(), None, NOW);
    assert_eq!(ev.country, None, "event country is not copied from winner");
    assert_eq!(ev.format.as_deref(), Some("Standard"));
    assert_eq!(ev.raw["type"], "online");
    assert_eq!(ev.lists.len(), 1);
    assert_eq!(ev.lists[0].id, "star_wars:aaa111_player_one");
    let cards = &ev.lists[0].cards;
    assert_eq!(
        cards.len(),
        3,
        "leader, base, merged unit — menu junk dropped"
    );
    assert_eq!(
        (
            cards[0].section.as_str(),
            cards[0].key.as_str(),
            cards[0].count
        ),
        ("leader", "SOR-001", 1.0)
    );
    assert_eq!(
        (
            cards[1].section.as_str(),
            cards[1].key.as_str(),
            cards[1].count
        ),
        ("base", "SOR-022", 1.0)
    );
    assert_eq!(
        (
            cards[2].section.as_str(),
            cards[2].key.as_str(),
            cards[2].count
        ),
        ("units", "SOR-040", 3.0)
    );
    assert_eq!(ev.raw["api"]["lists"], 1);
}

#[test]
fn wanted_enforces_size_age_and_table_membership_for_other_games() {
    let stamp = Some(Stamp { at: NOW, lists: 1 });
    let check = |d, n, tbl, st| wanted(&SWU, &mk(&SWU, "x", d, n), tbl, st, NOW);
    // Recent (< 365 d): >= 4 players wanted, < 4 left out.
    assert!(!check(Some("2026-07-01"), 3, false, None));
    assert!(!check(Some("2026-07-01"), 3, true, None));
    assert!(check(Some("2026-07-01"), 4, false, None));
    // Older than 365 d: only >= 16 players or already in table.
    assert!(!check(Some("2025-01-01"), 8, false, None));
    assert!(check(Some("2025-01-01"), 16, false, None));
    assert!(check(Some("2025-01-01"), 8, true, None));
    // Undated (or pre-2015): only >= 16 players or already in table.
    assert!(!check(None, 8, false, None));
    assert!(check(None, 16, false, None));
    assert!(check(None, 8, true, None));
    assert!(check(Some("1970-01-01"), 8, true, None));
    // Stamped events: only under 7 days old are fetched again.
    assert!(!check(Some("2026-07-01"), 16, true, stamp));
    assert!(check(Some("2026-07-12"), 4, true, stamp));
    assert!(!check(None, 16, true, stamp));
}

#[test]
fn wanted_enforces_one_piece_size_and_year_rules() {
    let stamp = Some(Stamp { at: NOW, lists: 1 });
    let check = |d, n, tbl, st| wanted(&OP, &mk(&OP, "x", d, n), tbl, st, NOW);
    assert!(!check(Some("2026-07-01"), 15, false, None));
    assert!(!check(Some("2026-07-01"), 15, true, None));
    assert!(check(Some("2026-07-01"), 16, false, None));
    assert!(!check(Some("2025-01-01"), 64, false, None));
    assert!(!check(Some("2025-01-01"), 64, true, None));
    assert!(!check(None, 64, true, None));
    assert!(check(Some("2026-07-12"), 16, true, stamp));
    assert!(!check(Some("2026-07-01"), 16, true, stamp));
}

#[test]
fn event_without_lists_and_missing_or_pre2015_date() {
    let old = mk(&SWU, "bbb222", Some("1970-01-01T00:00:00.000Z"), 8);
    assert_eq!(old.day, None, "pre-2015 date is no date");
    let missing = mk(&SWU, "ccc333", None, 8);
    assert_eq!(missing.day, None);

    let standings = json!([
        { "placing": 1, "name": "Alpha", "player": "alpha", "deck": {}, "decklist": null },
        { "placing": 2, "name": "Beta", "player": "beta", "deck": { "id": "other", "name": "Other" }, "decklist": {} }
    ]);
    let ev = event(&SWU, &old, standings.as_array().unwrap(), None, NOW);
    assert!(
        ev.lists.is_empty(),
        "null and empty decklists produce no list rows"
    );
    assert_eq!(ev.raw["api"]["lists"], 0);
    assert_eq!(ev.raw["dateLabel"], "");
}

#[test]
fn one_piece_api_event_keeps_deck_name_without_deck_id() {
    let list = mk(&OP, "op999", Some("2026-07-01T12:00:00.000Z"), 32);
    let standings = json!([
        {
            "placing": 1, "name": "Player One", "player": "player_one",
            "deck": { "id": "OP11-041", "name": "Blue/Yellow Nami" },
            "decklist": null
        }
    ]);
    let ev = event(&OP, &list, standings.as_array().unwrap(), Some("OP16"), NOW);
    assert_eq!(ev.standings.len(), 1);
    assert_eq!(
        ev.standings[0].deck, None,
        "no deck_id for one_piece API events"
    );
    assert_eq!(
        ev.standings[0].deck_name.as_deref(),
        Some("Blue/Yellow Nami")
    );
    // 1 event + 1 standing + 1 player = 3 rows (0 deck / 0 deck_result rows).
    assert_eq!(written(&ev), 3);
}

#[test]
fn strange_player_names_and_cookie_banner_and_placeholder_format() {
    assert_eq!(handle("  ★ Player! #1 @Home  ", 2), "player_1_home");
    assert_eq!(
        handle("☆☆☆!!!", 7),
        "7",
        "all-punctuation falls back to placing"
    );
    assert_eq!(handle("a".repeat(50).as_str(), 1).len(), 32);

    let banner = seen(
        &SWU,
        &json!({
            "id": "eee555", "name": "We use cookies - Accept All",
            "players": 10, "format": "Select Options"
        }),
    )
    .unwrap();
    assert_eq!(banner.name, None, "cookie banner is never kept");
    assert_eq!(banner.format, None, "placeholder format is ignored");
    assert_eq!(
        format_label(&SWU, Some("Select Options"), Some("SOR")).as_deref(),
        Some("SOR")
    );
    assert_eq!(
        format_label(&SWU, Some("select options"), None).as_deref(),
        Some("Standard")
    );
    let ev = event(&SWU, &banner, &[], Some("SOR"), NOW);
    assert_eq!(ev.format.as_deref(), Some("SOR"));
}

#[test]
fn one_piece_format_ignores_api_events_and_omits_missing_own_format() {
    assert_eq!(
        game_format(&OP, Some("EXTRA"), Some("OP16")),
        "OP16",
        "API event format never overrides One Piece site format"
    );
    assert_eq!(game_format(&OP, Some("EXTRA"), None), "OP16");
    assert_eq!(
        game_format(&SWU, Some("SOR"), Some("SHD")),
        "SOR",
        "other games still use API format"
    );
    assert_eq!(
        format_label(&OP, None, Some("OP16")),
        None,
        "One Piece API event without a format gets None"
    );
    assert_eq!(
        format_label(&OP, Some("Select Options"), Some("OP16")),
        None
    );
    assert_eq!(
        format_label(&OP, Some("OP16"), None).as_deref(),
        Some("OP16")
    );
    let op_ev = event(
        &OP,
        &mk(&OP, "op123", Some("2026-07-01"), 32),
        &[],
        Some("OP16"),
        NOW,
    );
    assert_eq!(op_ev.format, None);
}
