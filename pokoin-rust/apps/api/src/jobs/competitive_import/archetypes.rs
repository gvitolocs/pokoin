//! Archetype ranking, points, share, featured list and core cards over the window
//! of recent events (last 180 days, or last 200 events when fewer fall inside).
use std::cmp::Ordering;
use std::collections::HashMap;

/// A card of at least this share of an archetype's lists with cards is a core card.
pub(super) const CORE_SHARE: f64 = 40.0;
/// As many core cards as the scraper showed at most.
pub(super) const CORE_LIMIT: usize = 40;
/// The archetype pass reads the last [`READ_DAYS`] days, or this many events when
/// the window holds fewer.
pub(super) const LAST_EVENTS: usize = 200;
/// One Piece reads the site's events of the last [`READ_DAYS`] days, or the newest
/// [`ONE_PIECE_LAST_EVENTS`] when fewer than [`ONE_PIECE_MIN_FRESH`] fall in it.
pub(super) const ONE_PIECE_MIN_FRESH: usize = 10;
pub(super) const ONE_PIECE_LAST_EVENTS: usize = 25;
pub(super) const READ_DAYS: i64 = 180;

/// Percent of `whole`, two decimals.
fn share(part: i64, whole: i64) -> f64 {
    if whole <= 0 {
        return 0.0;
    }
    ((part as f64 * 10_000.0) / whole as f64).round() / 100.0
}

/// The points of a finish, keeping the scraper's rule: 1st 30, top 4 15, top 8 8,
/// every other place 2.
fn points(firsts: i64, fourths: i64, eighths: i64, rest: i64) -> i64 {
    firsts * 30 + fourths * 15 + eighths * 8 + rest * 2
}

/// The same rule for a player, which the scraper scored one point outside the top 8.
pub(super) fn player_points(firsts: i64, fourths: i64, eighths: i64, rest: i64) -> i64 {
    firsts * 30 + fourths * 15 + eighths * 8 + rest
}

/// One archetype as the standings of the window say it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DeckStat {
    pub id: String,
    pub name: String,
    pub entries: i64,
    pub firsts: i64,
    pub fourths: i64,
    pub eighths: i64,
    pub rest: i64,
}

/// One card of one archetype over the window.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct DeckCard {
    pub deck: String,
    pub key: String,
    pub name: String,
    pub set: Option<String>,
    pub number: Option<String>,
    /// Lists of the archetype that play it.
    pub lists: i64,
    /// The number of copies its lists usually play.
    pub count: f64,
}

/// The list an archetype is shown by: its best finish.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Finish {
    pub list: String,
    pub placing: i64,
    pub event: String,
    pub player: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct CoreCard {
    pub key: String,
    pub name: String,
    pub count: f64,
    pub share: f64,
    pub set: Option<String>,
    pub number: Option<String>,
}

/// An archetype to write: points, share of the lists, rank, its featured list and
/// its core cards.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Archetype {
    pub id: String,
    pub name: String,
    pub points: i64,
    pub share: f64,
    pub rank: i64,
    pub lists: i64,
    pub firsts: i64,
    pub top8: i64,
    pub featured: Option<Finish>,
    pub core: Vec<CoreCard>,
}

/// The core cards of an archetype: the cards of at least [`CORE_SHARE`]% of the
/// lists that have cards. An archetype with no such list has no core card at all.
pub(super) fn core_cards(carded: i64, cards: &[&DeckCard]) -> Vec<CoreCard> {
    if carded <= 0 {
        return Vec::new();
    }
    let mut core: Vec<CoreCard> = cards
        .iter()
        .map(|card| CoreCard {
            key: card.key.clone(),
            name: card.name.clone(),
            count: card.count,
            share: share(card.lists, carded),
            set: card.set.clone(),
            number: card.number.clone(),
        })
        .filter(|card| card.share >= CORE_SHARE)
        .collect();
    core.sort_by(|a, b| {
        b.share
            .partial_cmp(&a.share)
            .unwrap_or(Ordering::Equal)
            .then(b.count.partial_cmp(&a.count).unwrap_or(Ordering::Equal))
            .then_with(|| a.key.cmp(&b.key))
    });
    core.truncate(CORE_LIMIT);
    core
}

/// The archetypes of one game, ranked. `stats` come from the standings of the
/// window, `cards` and `carded` from its decklists, `finishes` from its best lists.
pub(super) fn archetypes(
    stats: Vec<DeckStat>,
    cards: Vec<DeckCard>,
    carded: HashMap<String, i64>,
    finishes: HashMap<String, Finish>,
) -> Vec<Archetype> {
    let total = stats.iter().map(|stat| stat.entries).sum();
    let mut by_deck: HashMap<&str, Vec<&DeckCard>> = HashMap::new();
    for card in &cards {
        by_deck.entry(card.deck.as_str()).or_default().push(card);
    }
    let mut out: Vec<Archetype> = stats
        .into_iter()
        .map(|stat| {
            let some = carded.get(&stat.id).copied().unwrap_or(0);
            let core = core_cards(
                some,
                by_deck
                    .get(stat.id.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            );
            Archetype {
                featured: finishes.get(&stat.id).cloned(),
                points: points(stat.firsts, stat.fourths, stat.eighths, stat.rest),
                share: share(stat.entries, total),
                core,
                rank: 0,
                id: stat.id,
                name: stat.name,
                lists: stat.entries,
                firsts: stat.firsts,
                top8: stat.fourths + stat.eighths,
            }
        })
        .collect();
    // "Other" gathers the lists that fit no archetype: it is not a deck to rank.
    let leftover = |a: &Archetype| a.id.ends_with(":other");
    out.sort_by(|a, b| {
        leftover(a)
            .cmp(&leftover(b))
            .then(b.points.cmp(&a.points))
            .then(b.share.partial_cmp(&a.share).unwrap_or(Ordering::Equal))
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.id.cmp(&b.id))
    });
    for (index, archetype) in out.iter_mut().enumerate() {
        archetype.rank = index as i64 + 1;
    }
    out
}

/// The events an archetype pass reads: the last [`READ_DAYS`] days, or the last
/// [`LAST_EVENTS`] when the window holds fewer. `events` come newest first.
pub(super) fn window(events: &[(String, Option<String>)], cutoff: &str) -> Vec<String> {
    let fresh: Vec<&String> = events
        .iter()
        .filter(|(_, day)| day.as_deref().is_some_and(|day| day >= cutoff))
        .map(|(id, _)| id)
        .collect();
    if fresh.len() >= LAST_EVENTS {
        return fresh.into_iter().cloned().collect();
    }
    events
        .iter()
        .take(LAST_EVENTS)
        .map(|(id, _)| id.clone())
        .collect()
}

/// The One Piece site window: events of the last [`READ_DAYS`] days, or the newest
/// [`ONE_PIECE_LAST_EVENTS`] (25) when fewer than [`ONE_PIECE_MIN_FRESH`] (10) fall
/// within 180 days. `events` come newest first.
pub(super) fn one_piece_window(events: &[(String, Option<String>)], cutoff: &str) -> Vec<String> {
    let fresh: Vec<String> = events
        .iter()
        .filter(|(_, day)| day.as_deref().is_some_and(|day| day >= cutoff))
        .map(|(id, _)| id.clone())
        .collect();
    if fresh.len() >= ONE_PIECE_MIN_FRESH {
        return fresh;
    }
    events
        .iter()
        .take(ONE_PIECE_LAST_EVENTS)
        .map(|(id, _)| id.clone())
        .collect()
}

/// Core cards and best carded finish for existing One Piece archetypes only.
pub(super) fn one_piece_core(
    existing: &[String],
    cards: Vec<DeckCard>,
    carded: &HashMap<String, i64>,
    finishes: &HashMap<String, Finish>,
) -> Vec<(String, Option<Finish>, Vec<CoreCard>)> {
    let mut by_deck: HashMap<&str, Vec<&DeckCard>> = HashMap::new();
    for card in &cards {
        by_deck.entry(card.deck.as_str()).or_default().push(card);
    }
    existing
        .iter()
        .map(|deck_id| {
            let count = carded.get(deck_id).copied().unwrap_or(0);
            let core = core_cards(
                count,
                by_deck
                    .get(deck_id.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
            );
            let featured = (count > 0)
                .then(|| finishes.get(deck_id).cloned())
                .flatten();
            (deck_id.clone(), featured, core)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deck_card(deck: &str, key: &str, lists: i64, count: f64) -> DeckCard {
        DeckCard {
            deck: deck.into(),
            key: key.into(),
            name: key.into(),
            set: Some("S1".into()),
            number: Some("001".into()),
            lists,
            count,
        }
    }

    #[test]
    fn core_cards_require_forty_percent_and_zero_lists_yields_none() {
        let cards = [
            deck_card("g:alpha", "S1-001", 5, 4.0), // 100%
            deck_card("g:alpha", "S1-002", 2, 3.0), // 40% (included)
            deck_card("g:alpha", "S1-003", 1, 2.0), // 20% (excluded)
        ];
        let refs: Vec<&DeckCard> = cards.iter().collect();
        let kept = core_cards(5, &refs);
        assert_eq!(kept.len(), 2);
        assert_eq!(
            (kept[0].key.as_str(), kept[0].share, kept[0].count),
            ("S1-001", 100.0, 4.0)
        );
        assert_eq!(
            (kept[1].key.as_str(), kept[1].share, kept[1].count),
            ("S1-002", 40.0, 3.0)
        );
        assert!(
            core_cards(0, &refs).is_empty(),
            "no carded lists means no core cards"
        );
    }

    #[test]
    fn the_leftover_group_ranks_last() {
        let stat = |id: &str, firsts| DeckStat {
            id: id.into(),
            name: id.into(),
            entries: 9,
            firsts,
            fourths: 0,
            eighths: 0,
            rest: 0,
        };
        let stats = vec![stat("g:other", 9), stat("g:another", 1)];
        let ranked = archetypes(stats, Vec::new(), HashMap::new(), HashMap::new());
        assert_eq!((ranked[0].id.as_str(), ranked[0].rank), ("g:another", 1));
        assert_eq!((ranked[1].id.as_str(), ranked[1].rank), ("g:other", 2));
    }

    #[test]
    fn archetypes_rank_by_points_and_window_falls_back_to_last_200() {
        let stats = vec![
            DeckStat {
                id: "g:b".into(),
                name: "Beta".into(),
                entries: 3,
                firsts: 0,
                fourths: 1,
                eighths: 1,
                rest: 1,
            },
            DeckStat {
                id: "g:a".into(),
                name: "Alpha".into(),
                entries: 2,
                firsts: 1,
                fourths: 0,
                eighths: 1,
                rest: 0,
            },
        ];
        let mut carded = HashMap::new();
        carded.insert("g:a".into(), 2);
        let mut finishes = HashMap::new();
        finishes.insert(
            "g:a".into(),
            Finish {
                list: "g:e1_p1".into(),
                placing: 1,
                event: "Cup".into(),
                player: "Player One".into(),
            },
        );
        let ranked = archetypes(
            stats,
            vec![deck_card("g:a", "S1-001", 2, 4.0)],
            carded,
            finishes,
        );
        assert_eq!(
            (ranked[0].id.as_str(), ranked[0].rank, ranked[0].points),
            ("g:a", 1, 38)
        );
        assert_eq!(
            (ranked[1].id.as_str(), ranked[1].rank, ranked[1].points),
            ("g:b", 2, 25)
        );
        assert_eq!(ranked[0].share, 40.0);
        assert_eq!(ranked[0].core.len(), 1);
        assert!(
            ranked[1].core.is_empty(),
            "archetype without carded lists keeps no core cards"
        );

        let events: Vec<(String, Option<String>)> = (0..250)
            .map(|i| {
                (
                    format!("e{i}"),
                    if i < 10 {
                        Some("2026-07-01".into())
                    } else {
                        Some("2025-01-01".into())
                    },
                )
            })
            .collect();
        assert_eq!(window(&events, "2026-01-01").len(), LAST_EVENTS);
    }

    #[test]
    fn one_piece_window_uses_25_when_fewer_than_10_in_180_days() {
        let sparse: Vec<(String, Option<String>)> = (0..60)
            .map(|i| {
                let day = if i < 9 { "2026-07-01" } else { "2025-01-01" };
                (format!("one_piece:{}", 500 - i), Some(day.into()))
            })
            .collect();
        let picked = one_piece_window(&sparse, "2026-01-15");
        assert_eq!(picked.len(), ONE_PIECE_LAST_EVENTS);
        assert_eq!(picked[0], "one_piece:500");
        assert_eq!(picked[24], "one_piece:476");

        let busy: Vec<(String, Option<String>)> = (0..60)
            .map(|i| {
                let day = if i < 12 { "2026-07-01" } else { "2025-01-01" };
                (format!("one_piece:{}", 500 - i), Some(day.into()))
            })
            .collect();
        let fresh = one_piece_window(&busy, "2026-01-15");
        assert_eq!(
            fresh.len(),
            12,
            ">= 10 in 180 days keeps only the 180-day window"
        );
    }
}
