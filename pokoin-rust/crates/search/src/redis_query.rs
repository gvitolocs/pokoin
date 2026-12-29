use crate::eras::{readings, spelled_readings, Reading};

/// High-recall Redis Search query. Pokoin ranks the hits afterwards.
///
/// A query that ends in a lone letter is still being typed (`charizard e` on the way
/// to `ex`), so that letter is an optional DIALECT 2 boost (`~(...)`): exact matches
/// rise first and recall never collapses to zero. [`redis_required_query`] is the
/// strict reading of the same text.
pub fn redis_search_query(raw: &str, print_language: &str) -> String {
    let tokens = query_tokens(raw);
    let Some((last, typed)) = tokens.split_last() else {
        return String::new();
    };
    let text = if !typed.is_empty() && is_lone_letter(last) {
        format!("{} ~{}", clauses(typed), token_clause(last))
    } else {
        clauses(&tokens)
    };
    with_print(text, print_language)
}

/// The query whose closing letter is a card (`black bolt n` → `N's Plan`), or `None`
/// when the text has no such letter. It names a card or nothing: callers ask it first
/// and fall back to [`redis_search_query`] when it finds no card.
pub fn redis_required_query(raw: &str, print_language: &str) -> Option<String> {
    let tokens = query_tokens(raw);
    let (last, typed) = tokens.split_last()?;
    // A closing `s` is every possessive (`Blaine's Charizard` indexes `blaine s
    // charizard`), so it cannot tell a card from `charizard s` on the way to `sir`.
    if typed.is_empty() || !is_lone_letter(last) || last == "s" {
        return None;
    }
    let letter = format!(
        "(@name:{last} | @name_compact:{last} | @name_normalized:{last} | @nicknames:{last})"
    );
    Some(with_print(
        format!("{} {letter}", required_clauses(&tokens)),
        print_language,
    ))
}

/// Weight of the strict reading in [`redis_suggest_query`].
const REQUIRED_WEIGHT: u32 = 50;

/// The suggest query: both readings of a closing letter in one round trip. The popup
/// ranks only the first ~100 hits, and an optional letter does not lift `N's Plan`
/// over the hundreds of cards named after or printed in Black Bolt, so the strict
/// reading carries a weight that puts its cards first.
pub fn redis_suggest_query(raw: &str, print_language: &str) -> String {
    let relaxed = redis_search_query(raw, print_language);
    match redis_required_query(raw, print_language) {
        Some(required) => {
            format!("(({required}) => {{$weight: {REQUIRED_WEIGHT}}}) | ({relaxed})")
        }
        None => relaxed,
    }
}

/// The query without the words that only name an era, for ranking names:
/// `n black and white` ranks as `n`. Unchanged when it names none.
pub(crate) fn name_query(raw: &str) -> String {
    let tokens = query_tokens(raw);
    let eras = readings(&tokens);
    if eras.is_empty() {
        return raw.to_string();
    }
    tokens
        .iter()
        .enumerate()
        .filter(|(at, _)| !eras.iter().any(|era| covers(era, *at)))
        .map(|(_, token)| token.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The eras `raw` names next to a card.
pub(crate) fn query_eras(raw: &str) -> Vec<Reading> {
    readings(&query_tokens(raw))
}

/// A one-letter word that may be a card or an unfinished word. Digits are collector
/// numbers and always exact.
pub(crate) fn is_lone_letter(token: &str) -> bool {
    token.len() == 1 && token.chars().all(|ch| ch.is_ascii_alphabetic())
}

fn covers(reading: &Reading, at: usize) -> bool {
    (reading.start..reading.start + reading.len).contains(&at)
}

fn with_print(text: String, print_language: &str) -> String {
    match print_clause(print_language) {
        Some(print) => format!("({text}) {print}"),
        None => text,
    }
}

/// Every token must match; an era's words match its sets as well as themselves.
fn clauses(tokens: &[String]) -> String {
    clauses_until(tokens, tokens.len())
}

/// [`clauses`] of all but the closing letter, which still counts as the card an era
/// is read next to.
fn required_clauses(tokens: &[String]) -> String {
    clauses_until(tokens, tokens.len() - 1)
}

fn clauses_until(tokens: &[String], end: usize) -> String {
    let eras = readings(tokens);
    // An era on its own is a set title. Its `and` still is not a word of the title.
    let titles = if eras.is_empty() {
        spelled_readings(tokens)
    } else {
        Vec::new()
    };
    let mut parts = Vec::new();
    let mut at = 0;
    while at < end {
        if let Some(reading) = eras.iter().chain(&titles).find(|era| era.start == at) {
            let literal = reading
                .printed(tokens)
                .into_iter()
                .map(|token| token_clause(token))
                .collect::<Vec<_>>()
                .join(" ");
            parts.push(if eras.is_empty() {
                literal
            } else {
                format!("(({literal}) | {})", reading.era.redis_clause())
            });
            at += reading.len;
        } else {
            parts.push(token_clause(&tokens[at]));
            at += 1;
        }
    }
    parts.join(" ")
}

/// Mechanics the index stores as one word and people type as two.
const SPACED_MECHANICS: &[(&str, &str, &str)] = &[
    ("v", "max", "vmax"),
    ("v", "star", "vstar"),
    ("lv", "x", "lvx"),
];

/// Mechanics the index stores as two words (`LV.X`, `V-UNION`) and people join.
const SPLIT_MECHANICS: &[(&str, &str)] = &[("lvx", "lv x"), ("vunion", "v union")];

fn query_tokens(raw: &str) -> Vec<String> {
    let folded: String = raw
        .chars()
        .filter(|ch| *ch != '\'' && *ch != '\u{2019}')
        .collect::<String>()
        .to_lowercase();
    let words = folded
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    let mut tokens = Vec::new();
    let mut at = 0;
    while at < words.len() {
        match spaced_mechanic(&words[at..]) {
            Some(joined) => {
                push_token(&mut tokens, &joined);
                at += 2;
            }
            None => {
                push_token(&mut tokens, words[at]);
                at += 1;
            }
        }
    }
    tokens.truncate(8);
    tokens
}

/// `v max` → `vmax`, also while the second word is still being typed (`v ma`).
fn spaced_mechanic(words: &[&str]) -> Option<String> {
    let (head, tail) = (words.first()?, words.get(1)?);
    let unfinished = words.len() == 2 && tail.len() >= 2;
    SPACED_MECHANICS
        .iter()
        .find(|(first, second, _)| {
            first == head && (second == tail || (unfinished && second.starts_with(tail)))
        })
        .map(|(first, _, _)| format!("{first}{tail}"))
}

fn push_token(tokens: &mut Vec<String>, token: &str) {
    if !tokens.iter().any(|existing| existing == token) {
        tokens.push(token.to_string());
    }
}

fn token_clause(token: &str) -> String {
    if token.chars().all(|ch| ch.is_ascii_digit()) {
        return format!(
            "(@card_number:{token} | @name:{token} | @set_name:{token} | @expansion_name:{token})"
        );
    }
    // RediSearch's default MIN_PREFIX=2 yields zero hits for one-character
    // prefix wildcards, so a bare letter matches as a whole token instead:
    // `n` finds `N` and `N's Plan`, not nothing.
    if token.len() == 1 {
        return format!(
            "(@name:{token} | @name_compact:{token} | @name_normalized:{token} | @nicknames:{token} | @card_number:{token} | @set_name:{token} | @expansion_name:{token})"
        );
    }
    let mut parts = vec![
        format!("@name:{token}*"),
        format!("@name_compact:{token}*"),
        format!("@name_normalized:{token}*"),
        format!("@nicknames:{token}*"),
        format!("@card_number:{token}*"),
        format!("@set_name:{token}*"),
        format!("@expansion_name:{token}*"),
    ];
    if token.len() >= 6 {
        parts.push(format!("@name:%%{token}%%"));
        parts.push(format!("@name_compact:%%{token}%%"));
    } else if token.len() >= 4 {
        parts.push(format!("@name:%{token}%"));
        parts.push(format!("@name_compact:%{token}%"));
    }
    if let Some((_, split)) = SPLIT_MECHANICS.iter().find(|(joined, _)| *joined == token) {
        parts.push(format!("@name:\"{split}\""));
        parts.push(format!("@name_normalized:\"{split}\""));
    }
    format!("({})", parts.join(" | "))
}

fn print_clause(value: &str) -> Option<String> {
    let want = value.trim().to_ascii_lowercase();
    if want.is_empty() || want == "all" {
        return None;
    }
    if matches!(
        want.as_str(),
        "japanese" | "ja" | "jp" | "ko" | "korean" | "jpko"
    ) {
        return Some(
            "(@effective_print_bucket:{japanese} | @effective_print_bucket:{korean})".into(),
        );
    }
    if want.len() >= 2
        && want.len() <= 24
        && want
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
    {
        return Some(format!("(@effective_print_bucket:{{{want}}})"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const N_CLAUSE: &str = "(@name:n | @name_compact:n | @name_normalized:n | @nicknames:n | @card_number:n | @set_name:n | @expansion_name:n)";

    #[test]
    fn a_bare_letter_is_an_exact_token_not_a_dropped_one() {
        assert_eq!(redis_search_query("N", "all"), N_CLAUSE);
        assert!(!redis_search_query("n", "all").contains(":n*"));
    }

    #[test]
    fn a_letter_keeps_its_neighbour_word() {
        let query = redis_search_query("n black", "all");
        assert!(query.starts_with(N_CLAUSE), "{query}");
        assert!(query.contains("@name:black*"), "{query}");
        assert!(query.contains("@set_name:black*"), "{query}");
        assert!(query.contains("@name:%black%"), "{query}");
    }

    #[test]
    fn a_trailing_letter_is_an_optional_boost_so_mid_typing_keeps_recall() {
        let charizard_v = redis_search_query("charizard v", "all");
        assert!(charizard_v.contains("@name:charizard*"), "{charizard_v}");
        assert!(charizard_v.contains("@name:%%charizard%%"), "{charizard_v}");
        assert!(
            charizard_v.contains("~(@name:v | @name_compact:v"),
            "{charizard_v}"
        );
        assert!(!charizard_v.contains(":v*"), "{charizard_v}");

        let charizard_e = redis_search_query("charizard e", "all");
        assert!(
            charizard_e.contains("~(@name:e | @name_compact:e"),
            "{charizard_e}"
        );

        let black_n = redis_search_query("black n", "all");
        assert!(black_n.ends_with(&format!("~{N_CLAUSE}")), "{black_n}");
    }

    #[test]
    fn a_bare_digit_keeps_the_numeric_exact_clause() {
        assert_eq!(
            redis_search_query("5", "all"),
            "(@card_number:5 | @name:5 | @set_name:5 | @expansion_name:5)"
        );
    }

    #[test]
    fn print_language_wraps_the_text() {
        let plan = token_clause("plan");
        assert_eq!(
            redis_search_query("n plan", "western"),
            format!("({N_CLAUSE} {plan}) (@effective_print_bucket:{{western}})")
        );
        assert_eq!(redis_search_query("n", "all"), N_CLAUSE);
    }

    /// `(literal | era sets)` for one era clause in `query`.
    fn names_era(query: &str, set: &str) -> bool {
        query.contains(&format!("\"{set}\""))
    }

    #[test]
    fn an_era_next_to_a_card_names_its_sets() {
        for typed in [
            "n black",
            "n black and white",
            "n black & white",
            "n black white",
            "n bw",
        ] {
            let query = redis_search_query(typed, "all");
            for set in ["noble victories", "dark explorers", "bw black star promos"] {
                assert!(names_era(&query, set), "{typed}: {set}");
            }
            assert!(!query.contains(":and"), "{typed}: {query}");
        }
        for (typed, set) in [
            ("pikachu diamond and pearl", "mysterious treasures"),
            ("charizard scarlet and violet", "obsidian flames"),
            ("umbreon sword and shield", "evolving skies"),
            ("mew sun and moon", "unified minds"),
            ("lugia heartgold and soulsilver", "undaunted"),
            ("pikachu xy", "flashfire"),
            ("lugia neo", "southern islands"),
            ("mewtwo original", "jungle"),
            ("gardevoir ex era", "ex sandstorm"),
        ] {
            let query = redis_search_query(typed, "all");
            assert!(names_era(&query, set), "{typed}: {query}");
        }
    }

    #[test]
    fn an_era_keeps_the_literal_reading_of_its_words() {
        let query = redis_search_query("n black", "all");
        let black = token_clause("black");
        assert!(
            query.starts_with(&format!("{N_CLAUSE} (({black}) | (@set_name:(")),
            "{query}"
        );
    }

    #[test]
    fn a_name_or_set_that_starts_with_an_era_word_is_unchanged() {
        for typed in ["black belt", "black kyurem", "black bolt", "ultra sun"] {
            let (first, second) = typed.split_once(' ').unwrap();
            assert_eq!(
                redis_search_query(typed, "all"),
                format!("{} {}", token_clause(first), token_clause(second)),
                "{typed}"
            );
        }
        // An era alone is that title; `and` is not a word any set prints.
        assert_eq!(
            redis_search_query("black and white", "all"),
            redis_search_query("black & white", "all")
        );
        assert_eq!(redis_search_query("bw", "all"), token_clause("bw"));
    }

    #[test]
    fn spaced_mechanics_fold_to_the_indexed_word() {
        for (typed, folded) in [
            ("charizard v max", "charizard vmax"),
            ("charizard v star", "charizard vstar"),
            ("charizard v-max", "charizard vmax"),
            ("garchomp lv x", "garchomp lvx"),
            ("garchomp lv.x", "garchomp lvx"),
            ("charizard v ma", "charizard vma"),
        ] {
            assert_eq!(
                redis_search_query(typed, "all"),
                redis_search_query(folded, "all"),
                "{typed}"
            );
        }
        // `LV.X` is indexed as two words, so the joined word also asks for them.
        assert!(redis_search_query("garchomp lvx", "all").contains("@name:\"lv x\""));
        assert_eq!(
            query_tokens("pikachu v starter"),
            ["pikachu", "v", "starter"]
        );
        assert_eq!(query_tokens("shiny star v"), ["shiny", "star", "v"]);
    }

    #[test]
    fn a_closing_letter_has_a_strict_reading_on_the_name() {
        let letter = "(@name:n | @name_compact:n | @name_normalized:n | @nicknames:n)";
        let bolt = redis_required_query("black bolt n", "all").unwrap();
        assert_eq!(
            bolt,
            format!(
                "{} {} {letter}",
                token_clause("black"),
                token_clause("bolt")
            )
        );
        // The letter is the card the era is read next to.
        let black = redis_required_query("black n", "western").unwrap();
        assert!(names_era(&black, "noble victories"), "{black}");
        assert!(
            black.ends_with(&format!("{letter}) (@effective_print_bucket:{{western}})")),
            "{black}"
        );
        for typed in [
            "n",
            "n black",
            "charizard ex",
            "charizard 4",
            "charizard s",
            "",
        ] {
            assert_eq!(redis_required_query(typed, "all"), None, "{typed}");
        }
    }

    #[test]
    fn suggest_asks_both_readings_of_a_closing_letter() {
        let black_n = redis_suggest_query("black n", "all");
        assert!(names_era(&black_n, "noble victories"), "{black_n}");
        let bw_n = redis_suggest_query("bw n", "all");
        assert!(names_era(&bw_n, "noble victories"), "{bw_n}");
        for typed in ["black n", "black bolt n", "charizard e"] {
            assert_eq!(
                redis_suggest_query(typed, "all"),
                format!(
                    "(({}) => {{$weight: 50}}) | ({})",
                    redis_required_query(typed, "all").unwrap(),
                    redis_search_query(typed, "all")
                ),
                "{typed}"
            );
        }
        for typed in ["n black", "charizard s", "pikachu sv", "n", ""] {
            assert_eq!(
                redis_suggest_query(typed, "all"),
                redis_search_query(typed, "all"),
                "{typed}"
            );
        }
    }

    #[test]
    fn names_rank_without_the_era_words() {
        assert_eq!(name_query("n black and white"), "n");
        assert_eq!(name_query("Pikachu VMAX swsh"), "pikachu vmax");
        assert_eq!(name_query("Black Bolt N"), "Black Bolt N");
        assert_eq!(name_query("black & white"), "black & white");
    }
}
