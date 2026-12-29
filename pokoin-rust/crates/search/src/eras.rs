//! Pokémon TCG eras as typed search words.
//!
//! A Redis document carries its set title (`Noble Victories`) and nothing about the
//! era, so `n black and white` could only find sets titled Black & White. This module
//! reads the era out of the query and names its sets, at query time: no reindex.
//!
//! The table is `data/tcg-eras.json`, exported from the site's own classifier
//! (`market/src/tcg-eras.js`) by `scripts/export-tcg-eras.mjs`. Do not edit it by hand.
use serde_json::Value;
use std::collections::HashMap;
use std::sync::LazyLock;

pub(crate) struct Era {
    /// `Black & White` as its words.
    title: Vec<String>,
    /// A two-name era, typed with or without the `and` between its names.
    pair: bool,
    /// Single words that mean this era: `bw`, `black`, `diamond`, `swsh`.
    words: Vec<String>,
    /// Official expansions, then decks, kits and promo lines, as folded title words.
    sets: Vec<String>,
    products: Vec<String>,
    /// Titles of other eras that contain one of the titles above.
    not: Vec<String>,
}

/// Words printed next to an era word in some other set title (`black` → `bolt`).
struct Joins {
    before: Vec<String>,
    after: Vec<String>,
}

struct Table {
    eras: Vec<Era>,
    joins: HashMap<String, Joins>,
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect()
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let data: Value = serde_json::from_str(include_str!("data/tcg-eras.json"))
        .expect("tcg-eras.json is generated JSON");
    Table {
        eras: data["eras"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|era| Era {
                title: strings(&era["title"]),
                pair: era["pair"].as_bool().unwrap_or(false),
                words: strings(&era["words"]),
                sets: strings(&era["sets"]),
                products: strings(&era["products"]),
                not: strings(&era["not"]),
            })
            .collect(),
        joins: data["joins"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(word, row)| {
                let joins = Joins {
                    before: strings(&row["before"]),
                    after: strings(&row["after"]),
                };
                (word.clone(), joins)
            })
            .collect(),
    }
});

/// How a set title relates to an era.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EraSet {
    /// One of its official expansions.
    Expansion,
    /// A deck, kit or stamped reprint line filed under it.
    Product,
}

fn holds_words(title: &str, phrases: &[String]) -> bool {
    phrases
        .iter()
        .any(|phrase| format!(" {title} ").contains(&format!(" {phrase} ")))
}

impl Era {
    /// The RediSearch clause for a printing of this era.
    pub(crate) fn redis_clause(&self) -> String {
        let any = |phrases: &mut dyn Iterator<Item = &String>| {
            phrases
                .map(|phrase| format!("\"{phrase}\""))
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let sets = any(&mut self.sets.iter().chain(&self.products));
        if self.not.is_empty() {
            return format!("(@set_name:({sets}))");
        }
        let not = any(&mut self.not.iter());
        format!("(@set_name:({sets}) -@set_name:({not}))")
    }

    /// Where `set_name` stands in this era; `None` when it is not one of its sets.
    pub(crate) fn holds(&self, set_name: &str) -> Option<EraSet> {
        let title = set_name
            .to_lowercase()
            .split(|ch: char| ch.is_ascii_punctuation() || ch.is_whitespace())
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if holds_words(&title, &self.not) {
            None
        } else if holds_words(&title, &self.sets) {
            Some(EraSet::Expansion)
        } else if holds_words(&title, &self.products) {
            Some(EraSet::Product)
        } else {
            None
        }
    }
}

/// `len` query words from `start` that name `era`.
pub(crate) struct Reading {
    pub(crate) start: usize,
    pub(crate) len: usize,
    pub(crate) era: &'static Era,
}

impl Reading {
    /// The words of the reading that a set title can print: not the joining `and`,
    /// not a closing `era`.
    pub(crate) fn printed<'a>(&self, tokens: &'a [String]) -> Vec<&'a String> {
        let span = &tokens[self.start..self.start + self.len];
        span.iter()
            .enumerate()
            .filter(|(at, word)| *at == 0 || !matches!(word.as_str(), "and" | "era"))
            .map(|(_, word)| word)
            .collect()
    }
}

/// Words from the head of `rest` that spell a two-name era; 0 for none. The last
/// typed word may be unfinished (`black and wh`), and `black and` already names it.
fn pair_len(rest: &[String], era: &Era) -> usize {
    let [left, right] = era.title.as_slice() else {
        return 0;
    };
    if !era.pair || rest.first() != Some(left) {
        return 0;
    }
    let joined = rest.get(1).is_some_and(|word| word == "and");
    let at = if joined { 2 } else { 1 };
    match rest.get(at) {
        Some(word) if word == right => at + 1,
        Some(word)
            if at + 1 == rest.len()
                && right.starts_with(word.as_str())
                && word.len() >= if joined { 1 } else { 2 } =>
        {
            at + 1
        }
        None if joined => at,
        _ => 0,
    }
}

/// Era words spelled out at the head of `rest`: a whole title, or any era word with
/// the word `era` after it (`ex era`; a bare `ex` stays the card mechanic).
fn spelled_len(rest: &[String], era: &Era) -> usize {
    let closed = |len: usize| rest.get(len).is_some_and(|word| word == "era");
    let pair = pair_len(rest, era);
    if pair > 0 {
        return pair + usize::from(closed(pair));
    }
    if rest.starts_with(&era.title) && (era.title.len() > 1 || closed(1)) {
        return era.title.len() + usize::from(closed(era.title.len()));
    }
    if rest.first().is_some_and(|word| era.words.contains(word)) && closed(1) {
        return 2;
    }
    0
}

/// Whether the single word at `at` may stand for its era.
///
/// Half of a two-name era is an ordinary word too (`Black Kyurem`, `Black Bolt`,
/// `Shield Energy`), so it counts only when no whole word follows it: `n black`,
/// `pikachu diamond`. A short code (`bw`, `xy`) counts anywhere. Neither does when
/// its neighbour completes another set title (`ultra sun`, `xy black star`).
fn word_stands_alone(tokens: &[String], at: usize, era: &Era) -> bool {
    let next = tokens.get(at + 1).filter(|word| word.len() > 1);
    if era.pair && era.title.contains(&tokens[at]) && next.is_some() {
        return false;
    }
    let Some(joins) = TABLE.joins.get(&tokens[at]) else {
        return true;
    };
    let before = at.checked_sub(1).map(|index| &tokens[index]);
    !before.is_some_and(|word| joins.before.contains(word))
        && !next.is_some_and(|word| {
            joins
                .after
                .iter()
                .any(|title| title.starts_with(word.as_str()))
        })
}

/// Every era named in `tokens`, left to right. Empty when the era is all the query
/// says: `black & white` alone is a set title, and the literal search answers it.
pub(crate) fn readings(tokens: &[String]) -> Vec<Reading> {
    let found = spelled_readings(tokens);
    let covered: usize = found.iter().map(|reading| reading.len).sum();
    if covered == tokens.len() {
        return Vec::new();
    }
    found
}

/// [`readings`] before the era-only rule.
pub(crate) fn spelled_readings(tokens: &[String]) -> Vec<Reading> {
    let mut found = Vec::new();
    let mut start = 0;
    while start < tokens.len() {
        let rest = &tokens[start..];
        let reading = TABLE
            .eras
            .iter()
            .map(|era| (era, spelled_len(rest, era)))
            .find(|(_, len)| *len > 0)
            .or_else(|| {
                TABLE
                    .eras
                    .iter()
                    .find(|era| {
                        era.words.contains(&rest[0]) && word_stands_alone(tokens, start, era)
                    })
                    .map(|era| (era, 1))
            });
        match reading {
            Some((era, len)) => {
                found.push(Reading { start, len, era });
                start += len;
            }
            None => start += 1,
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(str::to_string).collect()
    }

    /// `(first title word, words read)` of every reading.
    fn read(text: &str) -> Vec<(String, usize)> {
        readings(&words(text))
            .iter()
            .map(|reading| (reading.era.title[0].clone(), reading.len))
            .collect()
    }

    fn era(title: &str) -> &'static Era {
        TABLE
            .eras
            .iter()
            .find(|era| era.title.join(" ") == title)
            .unwrap()
    }

    #[test]
    fn every_two_name_era_reads_with_and_without_and() {
        for (query, head, len) in [
            ("n black and white", "black", 3),
            ("n black white", "black", 2),
            ("pikachu diamond and pearl", "diamond", 3),
            ("charizard scarlet and violet", "scarlet", 3),
            ("umbreon sword and shield", "sword", 3),
            ("mew sun and moon", "sun", 3),
            ("lugia heartgold and soulsilver", "heartgold", 3),
            ("n black and", "black", 2),
            ("n black and wh", "black", 3),
            ("n black whi", "black", 2),
        ] {
            assert_eq!(read(query), vec![(head.to_string(), len)], "{query}");
        }
    }

    #[test]
    fn short_codes_and_single_names_read_as_their_era() {
        for (query, head) in [
            ("n bw", "black"),
            ("bw n", "black"),
            ("n black", "black"),
            ("black n", "black"),
            ("n white", "black"),
            ("mew sun", "sun"),
            ("pikachu dp", "diamond"),
            ("pikachu xy", "xy"),
            ("pikachu sm", "sun"),
            ("pikachu swsh", "sword"),
            ("pikachu sv", "scarlet"),
            ("lugia hgss", "heartgold"),
            ("lugia neo", "neo"),
            ("mewtwo original", "original"),
            ("pikachu platinum", "platinum"),
        ] {
            assert_eq!(read(query), vec![(head.to_string(), 1)], "{query}");
        }
        assert_eq!(read("gardevoir ex era"), vec![("ex".to_string(), 2)]);
        assert_eq!(read("lugia neo era"), vec![("neo".to_string(), 2)]);
    }

    #[test]
    fn card_names_and_set_titles_keep_their_words() {
        for query in [
            "black",
            "bw",
            "black white",
            "black and white",
            "black belt",
            "black belts training",
            "black kyurem ex",
            "black bolt",
            "n black bolt",
            "black bolt n",
            "white flare",
            "shield energy",
            "pikachu ultra sun",
            "charizard scarlet ex",
            "pikachu xy black star promos",
            "gardevoir ex",
            "umbreon battle partner",
            "flareon call of legendsd",
        ] {
            assert_eq!(read(query), Vec::new(), "{query}");
        }
    }

    #[test]
    fn an_era_holds_its_sets_and_no_longer_title_of_another() {
        let bw = era("black white");
        assert_eq!(bw.holds("Noble Victories"), Some(EraSet::Expansion));
        assert_eq!(bw.holds("Dark Explorers"), Some(EraSet::Expansion));
        assert_eq!(bw.holds("Black & White"), Some(EraSet::Expansion));
        assert_eq!(bw.holds("BW Black Star Promos"), Some(EraSet::Product));
        assert_eq!(
            bw.holds("World Championship Decks 2012"),
            Some(EraSet::Product)
        );
        assert_eq!(bw.holds("Fates Collide"), None);
        assert_eq!(bw.holds("Black Bolt"), None);
        assert_eq!(era("xy").holds("Evolutions"), Some(EraSet::Expansion));
        assert_eq!(era("xy").holds("Prismatic Evolutions"), None);
        assert_eq!(
            era("sword shield").holds("Champion's Path"),
            Some(EraSet::Expansion)
        );
    }

    #[test]
    fn every_era_names_its_sets_in_quoted_phrases() {
        assert_eq!(TABLE.eras.len(), 16);
        for era in &TABLE.eras {
            let clause = era.redis_clause();
            assert!(clause.starts_with("(@set_name:(\""), "{clause}");
            for phrase in era.sets.iter().chain(&era.products).chain(&era.not) {
                assert!(
                    phrase.chars().all(|ch| ch.is_alphanumeric() || ch == ' '),
                    "{phrase}"
                );
            }
        }
        assert!(era("xy").redis_clause().contains(" -@set_name:("));
    }
}
