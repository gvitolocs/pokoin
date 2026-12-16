//! Automatic selection of the latest major expansions for homepage hero banners
//! across every TCG (Pokémon and all satellite games).
//!
//! CardTrader assigns monotonically increasing `expansion_id` values, so ordering
//! major sets by `expansionId DESC` promotes every newly imported major expansion
//! to Slide #1 automatically without manual edits or per-game hardcoding.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use super::js;

fn non_major_name_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)(?:",
            r"\b(?:promos?|promotional|prerelease|pre-release|release\s+event|weekly\s+play|",
            r"box\s+topper|tournament\s+pack|winner'?s?\s+pack|championship|judge|prize\s+cards?|",
            r"nexus\s+night|organized\s+play|treasure\s+cup|limited\s+pack|mcdonald'?s|d23|",
            r"demo\s+deck|demo|starter\s+decks?|starter\s+sets?|welcome\s+decks?|",
            r"preconstructed\s+decks?|armory\s+decks?|blitz\s+decks?|world\s+championship\s+decks?|",
            r"premium\s+deck\s+set|deck\s+set|rune\s+kit|trainer\s+box|collector'?s?\s+selection|",
            r"curator'?s?\s+collection|beginner\s+box|battle\s+pack|mega-?tin|extra\s+regulation|",
            r"anniversary\s+set|happy\s+set|variants?|art\s+series|collectors?|secret\s+lair|",
            r"the\s+list|mystery\s+booster|jumpstart|playtest|reprints?|reverse\s+holo|",
            r"pok[eé]\s*ball\s+reverse|master\s+ball\s+reverse|alternate\s+art|\bocg\b|gem\s+pack|",
            r"products?|prototype|eternal|premium\s+battle\s+set|premium\s+card\s+collection|",
            r"twin\s+suns|illumineer'?s?\s+quest|legendary\s+.*decks?|advanced\s+deck|",
            r"summer\s+fest|edition\s+beta|beta\s+edition|showdown|brawl|open\s+season|",
            r"t1\s+2025|project\s+k)\b",
            r"|^commander\s*:",
            r"|^st-?\d+\b",
            r"|^sd-?\d+\b",
            r"|^td-?\d+\b",
            r"|^pb-?\d+\b",
            r"|\bcommander\s+deck\b",
            r")",
        ))
        .expect("valid hero non-major name regex")
    })
}

fn non_major_code_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^(?:st-?\d+|sd-?\d+|td-?\d+|pb-?\d+|wcd\d+|sld.*|plist.*|pr\d*|prm.*|pre.*|jgd.*|p\d+|.*pre|.*var|.*-p|.*-m)$",
        )
        .expect("valid hero non-major code regex")
    })
}

fn promo_like_name_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:promos?|promotional|prerelease|pre-release|variants?|art\s+series|collectors?|playtest|secret\s+lair|the\s+list|prototype)\b",
        )
        .expect("valid hero promo fallback regex")
    })
}

fn row_card_count(row: &Value) -> i64 {
    let raw = js::get(row, "cardCount")
        .filter(|v| !v.is_null())
        .or_else(|| js::get(row, "catalog_card_count"));
    let n = js::number(raw);
    if n.is_finite() && n > 0.0 {
        n as i64
    } else {
        0
    }
}

fn row_expansion_id(row: &Value) -> i64 {
    let raw = js::get(row, "expansionId")
        .filter(|v| !v.is_null())
        .or_else(|| js::get(row, "expansion_id"));
    let n = js::number(raw);
    if n.is_finite() && n > 0.0 {
        n as i64
    } else {
        0
    }
}

fn row_name(row: &Value) -> String {
    let name = js::string_or_empty(js::get(row, "name")).trim().to_string();
    if !name.is_empty() {
        return name;
    }
    js::string_or_empty(js::get(row, "expansionName"))
        .trim()
        .to_string()
}

fn row_slug(row: &Value) -> String {
    js::string_or_empty(js::get(row, "slug")).trim().to_string()
}

fn row_code(row: &Value) -> String {
    js::string_or_empty(js::get(row, "code")).trim().to_string()
}

fn row_nationality(row: &Value) -> String {
    js::string_or_empty(js::get(row, "nationality"))
        .trim()
        .to_lowercase()
}

/// True when `rows` carry at least one positive `expansionId`.
pub fn has_expansion_ids(rows: &[Value]) -> bool {
    rows.iter().any(|row| row_expansion_id(row) > 0)
}

/// Pick up to `limit` latest major expansions for a game, ordered newest first.
pub fn select_latest_major(rows: &[Value], is_pokemon: bool, limit: usize) -> Vec<Value> {
    let cap = limit.max(1);
    let mut pool: Vec<&Value> = rows
        .iter()
        .filter(|row| {
            row_card_count(row) > 0 && !row_slug(row).is_empty() && !row_name(row).is_empty()
        })
        .collect();

    if pool.is_empty() {
        return Vec::new();
    }

    if is_pokemon {
        let western: Vec<&Value> = pool
            .iter()
            .copied()
            .filter(|row| row_nationality(row) == "western")
            .collect();
        if !western.is_empty() {
            pool = western;
        }
    }

    let max_cards = pool
        .iter()
        .map(|row| row_card_count(row))
        .max()
        .unwrap_or(0);
    let min_major: i64 = if max_cards >= 140 {
        80
    } else {
        ((max_cards as f64) * 0.45).floor().max(25.0) as i64
    };
    let min_fallback: i64 = if max_cards >= 60 { 20 } else { 1 };

    pool.sort_by(|a, b| {
        row_expansion_id(b)
            .cmp(&row_expansion_id(a))
            .then_with(|| row_card_count(b).cmp(&row_card_count(a)))
            .then_with(|| row_name(a).cmp(&row_name(b)))
    });

    let name_re = non_major_name_re();
    let code_re = non_major_code_re();
    let promo_re = promo_like_name_re();

    let is_major = |row: &&Value| -> bool {
        if row_card_count(row) < min_major {
            return false;
        }
        if name_re.is_match(&row_name(row)) {
            return false;
        }
        let code = row_code(row);
        code.is_empty() || !code_re.is_match(&code)
    };

    let is_non_promo_sized = |row: &&Value| -> bool {
        row_card_count(row) >= min_fallback && !promo_re.is_match(&row_name(row))
    };

    let mut out = Vec::with_capacity(cap);
    let mut seen: HashSet<String> = HashSet::new();

    for tier in 0..3 {
        for row in &pool {
            let slug = row_slug(row);
            if seen.contains(&slug) {
                continue;
            }
            let keep = match tier {
                0 => is_major(row),
                1 => is_non_promo_sized(row),
                _ => out.is_empty() || row_card_count(row) >= min_fallback,
            };
            if keep {
                seen.insert(slug);
                out.push((*row).clone());
                if out.len() >= cap {
                    return out;
                }
            }
        }
        if tier == 1 && !out.is_empty() {
            break;
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn exp(id: i64, code: &str, name: &str, slug: &str, cards: i64, nat: &str) -> Value {
        json!({
            "expansionId": id,
            "code": code,
            "name": name,
            "slug": slug,
            "cardCount": cards,
            "nationality": nat,
        })
    }

    #[test]
    fn riftbound_picks_latest_major_expansions_over_origins() {
        let rows = vec![
            exp(4166, "ogn", "Origins", "origins", 353, ""),
            exp(4299, "sfd", "Spiritforged", "spiritforged", 302, ""),
            exp(
                4348,
                "nnp",
                "Nexus Night Promos",
                "nexus-night-promos",
                92,
                "",
            ),
            exp(4425, "unl", "Unleashed", "unleashed", 300, ""),
            exp(4521, "ven", "Vendetta", "vendetta", 247, ""),
            exp(4522, "rad", "Radiance", "radiance", 243, ""),
            exp(
                4771,
                "t1s",
                "Riftbound x T1 2025 Worlds Champion Collection",
                "t1",
                15,
                "",
            ),
            exp(4947, "prk", "Project K", "project-k", 83, ""),
            exp(4951, "rfb", "Rune Kit", "rune-kit", 1, ""),
        ];
        let picked = select_latest_major(&rows, false, 5);
        let slugs: Vec<String> = picked.iter().map(row_slug).collect();
        assert_eq!(
            slugs,
            vec![
                "radiance",
                "vendetta",
                "unleashed",
                "spiritforged",
                "origins"
            ]
        );
    }

    #[test]
    fn pokemon_picks_newest_western_major_sets_and_skips_wcd_and_non_western() {
        let rows = vec![
            exp(
                4943,
                "smf",
                "Ultra Sun & Ultra Moon Premium Trainer Box",
                "smf",
                20,
                "japanese",
            ),
            exp(
                4927,
                "m26",
                "McDonald's Collection 2026",
                "m26",
                15,
                "american",
            ),
            exp(4868, "m7", "Aura Seeker", "aura-seeker", 114, "japanese"),
            exp(4799, "der", "Delta Reign", "delta-reign", 144, "western"),
            exp(
                4679,
                "30c",
                "30th Celebration",
                "30th-celebration",
                200,
                "western",
            ),
            exp(4639, "pbl", "Pitch Black", "pitch-black", 120, "western"),
            exp(4546, "cri", "Chaos Rising", "chaos-rising", 122, "western"),
            exp(
                4519,
                "wcd2025",
                "World Championship Decks 2025",
                "wcd2025",
                99,
                "western",
            ),
            exp(
                4461,
                "p-asc",
                "Ascended Heroes - Ball & Rocket Reverse Holo",
                "p-asc",
                140,
                "western",
            ),
            exp(
                4448,
                "por",
                "Perfect Order",
                "perfect-order",
                124,
                "western",
            ),
        ];
        let picked = select_latest_major(&rows, true, 5);
        let slugs: Vec<String> = picked.iter().map(row_slug).collect();
        assert_eq!(
            slugs,
            vec![
                "delta-reign",
                "30th-celebration",
                "pitch-black",
                "chaos-rising",
                "perfect-order"
            ]
        );
    }

    #[test]
    fn lorcana_skips_unpopulated_spoiler_until_imported_with_cards() {
        let mut rows = vec![
            exp(4811, "lor15", "Into the Inkdark", "into-the-inkdark", 2, ""),
            exp(4698, "lor14", "Hyperia City", "hyperia-city", 244, ""),
            exp(
                4562,
                "lor13",
                "Attack of the Vine!",
                "attack-of-the-vine",
                260,
                "",
            ),
        ];
        let before: Vec<String> = select_latest_major(&rows, false, 3)
            .iter()
            .map(row_slug)
            .collect();
        assert_eq!(before, vec!["hyperia-city", "attack-of-the-vine"]);

        rows[0]["cardCount"] = json!(216);
        let after: Vec<String> = select_latest_major(&rows, false, 3)
            .iter()
            .map(row_slug)
            .collect();
        assert_eq!(
            after,
            vec!["into-the-inkdark", "hyperia-city", "attack-of-the-vine"]
        );
    }

    #[test]
    fn magic_and_one_piece_skip_promos_secret_lair_commander_and_starters() {
        let mtg = vec![
            exp(
                4926,
                "slcmh",
                "Secret Lair Countdown Kit: Marvel",
                "slcmh",
                61,
                "",
            ),
            exp(
                4923,
                "ctrc",
                "Commander: Star Trek Collectors",
                "ctrc",
                232,
                "",
            ),
            exp(
                4913,
                "plist-c",
                "The List - Mystery Booster Commander Edition",
                "plist-c",
                473,
                "",
            ),
            exp(4661, "trc", "Commander: Star Trek", "trc", 286, ""),
            exp(4660, "ctrk", "Star Trek Collectors", "ctrk", 260, ""),
            exp(4659, "trk", "Star Trek", "star-trek", 326, ""),
            exp(4634, "fra", "Reality Fracture", "reality-fracture", 291, ""),
            exp(4629, "hob", "The Hobbit", "the-hobbit", 208, ""),
        ];
        let slugs: Vec<String> = select_latest_major(&mtg, false, 3)
            .iter()
            .map(row_slug)
            .collect();
        assert_eq!(slugs, vec!["star-trek", "reality-fracture", "the-hobbit"]);

        let op = vec![
            exp(4832, "t-cup", "Treasure Cup", "treasure-cup", 50, ""),
            exp(
                4828,
                "op-17p",
                "OP-17: The World's Strongest Warriors Promos",
                "op17p",
                76,
                "",
            ),
            exp(4819, "st38", "ST-38: Baroque Works", "st38", 17, ""),
            exp(
                4817,
                "op18",
                "OP-18: The Dominance of God",
                "op-18",
                166,
                "",
            ),
            exp(
                4769,
                "op17",
                "OP-17: The World's Strongest Warriors",
                "op-17",
                181,
                "",
            ),
        ];
        let op_slugs: Vec<String> = select_latest_major(&op, false, 2)
            .iter()
            .map(row_slug)
            .collect();
        assert_eq!(op_slugs, vec!["op-18", "op-17"]);
    }
}
