//! Satellite (non-Pokémon) marketplace text matching.
//!
//! One Piece, Magic, Lorcana … have no Meili index and no local catalog, so their
//! typeahead and results page query `marketplace_search_candidates` in PostgreSQL.
//!
//! Two-pass execution keeps both speed and recall:
//! - Fast pass: hits the existing `gin (search_text gin_trgm_ops)` index directly
//!   via `c.search_text ilike $n escape '\'` (or the `name_prefix` / `set_prefix`
//!   btree index for short 1-2 character alphanumeric prefixes), computing
//!   hyphen-flat ranking only on the small matched candidate set (~5–25 ms even
//!   on 125k-row Magic).
//! - Fallback pass (only when the fast pass returns 0 rows): hyphen-flattened
//!   `tflat` + `word_similarity` for typos and hyphen-stripped set codes whose
//!   `search_text` only carries the hyphenated form.

/// Tokens bound as `LIKE` patterns. One search page is 100 rows of a phrase the
/// owner typed by hand; anything longer is a paste, and its tail would only add
/// parameters and exclude rows.
pub const MAX_TOKENS: usize = 8;

/// A `LIKE` pattern that matches `raw` as a literal substring: `\`, `%` and `_`
/// are escaped, and every clause the pattern is bound to must carry the matching
/// `escape '\'` so a typed wildcard never acts as one.
pub fn like_pattern(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 2);
    out.push('%');
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '%' => out.push_str("\\%"),
            '_' => out.push_str("\\_"),
            _ => out.push(ch),
        }
    }
    out.push('%');
    out
}

/// Whitespace-separated words with their punctuation dropped (`OP-01` → `op01`).
pub fn query_tokens(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in query.split_whitespace() {
        let token = word
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>();
        if !token.is_empty() && !out.contains(&token) {
            out.push(token);
        }
        if out.len() == MAX_TOKENS {
            break;
        }
    }
    out
}

/// Alphanumeric segments split on any non-alphanumeric separator (`OP-01` →
/// `["op", "01"]`, `039/264` → `["039", "264"]`, `spider-man` → `["spider", "man"]`).
/// Used by the GIN trigram fast pass against raw `c.search_text`.
pub fn index_tokens(query: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in query.chars() {
        if ch.is_alphanumeric() {
            current.extend(ch.to_lowercase());
        } else if !current.is_empty() {
            if !out.contains(&current) {
                out.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
            if out.len() == MAX_TOKENS {
                break;
            }
        }
    }
    if !current.is_empty() && out.len() < MAX_TOKENS && !out.contains(&current) {
        out.push(current);
    }
    out
}

/// Only the tokens `pg_trgm` GIN can use: a `LIKE` pattern shorter than three
/// characters carries no trigram, so binding it would force a lossy full scan.
pub fn trigram_tokens(tokens: &[String]) -> Vec<String> {
    tokens
        .iter()
        .filter(|t| t.chars().count() >= 3)
        .cloned()
        .collect()
}

/// True when `text` holds a contiguous alphanumeric run of at least `min`
/// characters, so a `LIKE` pattern built from it has trigrams for `pg_trgm`.
fn has_alnum_run(text: &str, min: usize) -> bool {
    let mut run = 0;
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            run += 1;
            if run >= min {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

/// Exclusive upper bound for a short lowercase ASCII alphanumeric prefix of 1-2
/// characters (`"ve"` → `Some("vf")`, `"03"` → `Some("04")`), allowing btree
/// range scans on `name_prefix` / `set_prefix`. A last character that cannot be
/// incremented (`"z"`, `"zz"`, `"99"`) gets ASCII DEL (`\u{7f}`), which still
/// bounds every value starting with the prefix.
pub fn prefix_upper_bound(prefix: &str) -> Option<String> {
    if prefix.is_empty()
        || prefix.len() > 2
        || !prefix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return None;
    }
    let mut bytes = prefix.as_bytes().to_vec();
    let last = bytes.pop()?;
    if last == b'z' || last == b'9' {
        return Some(format!("{prefix}\u{7f}"));
    }
    bytes.push(last + 1);
    String::from_utf8(bytes).ok()
}

/// A bare SQL identifier: `[A-Za-z_][A-Za-z0-9_]*`. The print clauses below splice
/// their table alias straight into the statement, so the alias is checked rather
/// than trusted — no request value ever reaches this function, and one that tried
/// would answer `None`.
fn is_sql_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// Whole-word `OCG` in a set name is the Japanese Yu-Gi-Oh! market; every other
/// set is TCG. `\y` is the Postgres word boundary, so `Dragon OCG Art` matches and
/// a set merely ending in `ocgx` does not.
const YUGIOH_OCG_SQL: &str = r"~* '\yocg\y'";
/// A CJK card name is a Japanese Weiss Schwarz printing: Hiragana through
/// Katakana plus the unified ideographs. The range is written with the characters
/// themselves because a backslash inside a standard SQL literal (with
/// `standard_conforming_strings`) is a literal backslash, not an escape.
const WS_CJK_SQL: &str = r"~ '[ぁ-ヿ一-鿿]'";
/// One Piece sets that exist in only one region's market. Shared worldwide sets
/// carry neither word, so `western` drops this whole family.
const OP_REGIONAL_SQL: &str = r"~* '(asian|chinese|\ycn\y|japanese|japan|\yjp\y)'";
/// The Chinese-exclusive half of that family (`Asian Promos` aside).
const OP_CHINESE_ONLY_SQL: &str = r"~* '(chinese|\ycn\y)'";
/// The Asian/Japanese-exclusive half of that family.
const OP_ASIAN_ONLY_SQL: &str = r"~* '(asian|japanese|japan|\yjp\y)'";

/// The `print_language` row filter of a satellite game whose editions share one
/// blueprint per card and differ only by the set they were printed in, as a SQL
/// boolean expression over `alias`.
///
/// `yugioh` splits OCG from TCG on the set name, `weiss_schwarz` on whether the
/// card name is written in CJK, and `one_piece` drops the region-exclusive sets a
/// filter cannot show (its shared sets stay in every bucket). `dragon_ball_super`
/// and `riftbound` print one blueprint for every market and scope only their sold
/// trends, and Pokémon filters in its search index: all answer `None`, which the
/// callers read as "no extra predicate".
pub fn satellite_print_sql_clause(game: &str, print_language: &str, alias: &str) -> Option<String> {
    if !is_sql_identifier(alias) {
        return None;
    }
    let sets = |pattern: &str| format!("coalesce({alias}.set_name,'') {pattern}");
    let names = |pattern: &str| format!("coalesce({alias}.name,'') {pattern}");
    match (game, print_language) {
        ("yugioh", "japanese") => Some(sets(YUGIOH_OCG_SQL)),
        ("yugioh", "western") => Some(format!("not ({})", sets(YUGIOH_OCG_SQL))),
        ("weiss_schwarz", "japanese") => Some(names(WS_CJK_SQL)),
        ("weiss_schwarz", "western") => Some(format!("not ({})", names(WS_CJK_SQL))),
        ("one_piece", "western") => Some(format!("not ({})", sets(OP_REGIONAL_SQL))),
        ("one_piece", "japanese") => Some(format!("not ({})", sets(OP_CHINESE_ONLY_SQL))),
        ("one_piece", "chinese") => Some(format!("not ({})", sets(OP_ASIAN_ONLY_SQL))),
        _ => None,
    }
}

/// [`satellite_print_sql_clause`] already wrapped as `and (…)` on a newline, or the
/// empty string when the game needs no row filter — so both satellite readers
/// write it into their statement unconditionally and every parameter they bind
/// keeps its position.
pub fn satellite_print_fragment(game: &str, print_language: &str, alias: &str) -> String {
    match satellite_print_sql_clause(game, print_language, alias) {
        Some(clause) => format!("\n  and ({clause})"),
        None => String::new(),
    }
}

/// The satellite candidate columns, flattened once per row by the wrapping
/// subquery: `nflat` name, `sflat` expansion, `tflat` whole search text.
pub struct Coverage {
    /// Placeholder number of the first token parameter.
    first: usize,
    count: usize,
}

impl Coverage {
    /// `first` is the `$n` number of the first token, bound in `query_tokens` order.
    pub fn new(tokens: usize, first: usize) -> Self {
        Self {
            first,
            count: tokens,
        }
    }

    fn like(&self, index: usize) -> String {
        format!("${}", self.first + index)
    }

    /// `column` contains every token.
    pub fn all(&self, column: &str) -> String {
        (0..self.count)
            .map(|index| format!("{column} like {} escape '\\'", self.like(index)))
            .collect::<Vec<_>>()
            .join(" and ")
    }

    /// How many of the tokens `column` contains.
    fn hits(&self, column: &str) -> String {
        (0..self.count)
            .map(|index| format!("(({column} like {} escape '\\')::int)", self.like(index)))
            .collect::<Vec<_>>()
            .join(" + ")
    }

    /// Every token appears in at least one of `columns`.
    fn any_of(&self, columns: &[&str]) -> String {
        (0..self.count)
            .map(|index| {
                let pattern = self.like(index);
                format!(
                    "({})",
                    columns
                        .iter()
                        .map(|column| format!("{column} like {pattern} escape '\\'"))
                        .collect::<Vec<_>>()
                        .join(" or ")
                )
            })
            .collect::<Vec<_>>()
            .join(" and ")
    }

    /// GIN-indexed fast predicate against raw `c.search_text` (`search_text_trgm_idx`).
    /// Only the `>= 3`-character tokens of `idx_tokens` are bound, because a
    /// shorter pattern carries no trigram for the index. Returns `None` when no
    /// such token exists and `phrase` holds no contiguous alphanumeric run of
    /// three or more characters either — a wildcard-only phrase (`%%%`) or a
    /// short broken one (`1/2`, `a_b`) would only force a lossy full scan.
    pub fn fast_trgm_predicate(
        phrase: &str,
        phrase_like: &str,
        idx_first: usize,
        idx_tokens: &[String],
    ) -> Option<String> {
        let trigrams = trigram_tokens(idx_tokens);
        if !trigrams.is_empty() {
            let clause = trigrams
                .iter()
                .enumerate()
                .map(|(i, _)| format!("c.search_text ilike ${} escape '\\'", idx_first + i))
                .collect::<Vec<_>>()
                .join(" and ");
            return Some(clause);
        }
        if has_alnum_run(phrase, 3) {
            return Some(format!("c.search_text ilike {phrase_like} escape '\\'"));
        }
        None
    }

    /// Row filter: the tokens must all be somewhere in the candidate's own text,
    /// with the trigram similarity fallback that keeps a misspelling working.
    /// The caller wraps it in its own "no query typed yet" arm.
    pub fn predicate(&self, phrase: &str, like: &str) -> String {
        let similarity = format!(
            "word_similarity({phrase}, m.sflat) > 0.4 or word_similarity({phrase}, m.nflat) > 0.4"
        );
        if self.count == 0 {
            return format!("{similarity} or m.tflat like {like} escape '\\'");
        }
        format!("({}) or {similarity}", self.all("m.tflat"))
    }

    /// Relevance: an exact card name first, then rows whose expansion *and* name
    /// the query covers, then a pure name or pure expansion reading, then a card
    /// name plus expansion code (`luffy op01`), then anything else that mentions
    /// the tokens. A name or expansion written without its hyphen is the same row.
    pub fn ranking(&self, phrase: &str) -> String {
        let flat = format!("replace({phrase}, '-', '')");
        let mut arms = vec![
            format!("when {phrase} <> '' and {flat} = m.nflat then 0"),
            format!("when {phrase} <> '' and {flat} = m.sflat then 1"),
        ];
        if self.count > 0 {
            let names = self.hits("m.nflat");
            let sets = self.hits("m.sflat");
            let total = self.count;
            arms.extend([
                format!("when {names} = {total} and {sets} = {total} then 2"),
                format!("when {names} = {total} then 3"),
                format!("when {sets} = {total} then 4"),
                format!(
                    "when {} and {sets} >= 1 then 5",
                    self.any_of(&["m.nflat", "m.sflat"])
                ),
                format!("when {} then 6", self.all("m.tflat")),
            ]);
        }
        format!("case {} else 7 end", arms.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_tokens_splits_hyphens_and_slashes() {
        assert_eq!(index_tokens("039 vet"), vec!["039", "vet"]);
        assert_eq!(index_tokens("039/264 vet"), vec!["039", "264", "vet"]);
        assert_eq!(index_tokens("OP-01 Luffy"), vec!["op", "01", "luffy"]);
        assert_eq!(index_tokens("spider-man"), vec!["spider", "man"]);
    }

    #[test]
    fn like_pattern_escapes_wildcards() {
        assert_eq!(like_pattern("vet"), "%vet%");
        assert_eq!(like_pattern("a%b"), "%a\\%b%");
        assert_eq!(like_pattern("a_b"), "%a\\_b%");
        assert_eq!(like_pattern("a\\b"), "%a\\\\b%");
        assert_eq!(like_pattern("%%%"), "%\\%\\%\\%%");
        assert_eq!(like_pattern("039_vet\\x%y"), "%039\\_vet\\\\x\\%y%");
    }

    #[test]
    fn satellite_print_clauses_are_fixed_sql_over_the_alias() {
        // Every clause names its game column and carries the alias it was given.
        assert_eq!(
            satellite_print_sql_clause("yugioh", "japanese", "c"),
            Some(r#"coalesce(c.set_name,'') ~* '\yocg\y'"#.into())
        );
        assert_eq!(
            satellite_print_sql_clause("yugioh", "western", "m"),
            Some(r#"not (coalesce(m.set_name,'') ~* '\yocg\y')"#.into())
        );
        // A single backslash reaches Postgres: `\\y` would match a literal one.
        assert!(!satellite_print_sql_clause("yugioh", "japanese", "c")
            .unwrap()
            .contains(r"\\y"));
        // Weiss Schwarz matches the CJK code points themselves, not an escape.
        assert_eq!(
            satellite_print_sql_clause("weiss_schwarz", "japanese", "c"),
            Some("coalesce(c.name,'') ~ '[ぁ-ヿ一-鿿]'".into())
        );
        assert_eq!(
            satellite_print_sql_clause("weiss_schwarz", "western", "c"),
            Some("not (coalesce(c.name,'') ~ '[ぁ-ヿ一-鿿]')".into())
        );
        assert_eq!(
            satellite_print_sql_clause("one_piece", "western", "c"),
            Some(
                r"not (coalesce(c.set_name,'') ~* '(asian|chinese|\ycn\y|japanese|japan|\yjp\y)')"
                    .into()
            )
        );
        assert_eq!(
            satellite_print_sql_clause("one_piece", "japanese", "c"),
            Some(r#"not (coalesce(c.set_name,'') ~* '(chinese|\ycn\y)')"#.into())
        );
        assert_eq!(
            satellite_print_sql_clause("one_piece", "chinese", "c"),
            Some(r#"not (coalesce(c.set_name,'') ~* '(asian|japanese|japan|\yjp\y)')"#.into())
        );
    }

    #[test]
    fn no_other_game_or_bucket_filters_rows() {
        // Pokemon filters in its search index; the listing-language games share
        // one blueprint per card and scope only their sold trends.
        for game in [
            "pokemon",
            "magic",
            "one_piece",
            "riftbound",
            "yugioh",
            "weiss_schwarz",
            "",
        ] {
            for bucket in ["all", "", "korean", "EN", "chinese", "western", "japanese"] {
                let clause = satellite_print_sql_clause(game, bucket, "c");
                // Yu-Gi-Oh! and Weiss Schwarz know only TCG/OCG (western/japanese);
                // a `chinese` bucket has no row predicate there. One Piece is the
                // game with the third region.
                let filtered = matches!(
                    (game, bucket),
                    ("yugioh" | "weiss_schwarz", "western" | "japanese")
                        | ("one_piece", "western" | "japanese" | "chinese")
                );
                assert_eq!(clause.is_some(), filtered, "{game}/{bucket}");
            }
        }
    }

    #[test]
    fn an_alias_that_is_not_an_identifier_splices_nothing() {
        assert_eq!(
            satellite_print_sql_clause("yugioh", "japanese", "c; drop table cards"),
            None
        );
        assert_eq!(satellite_print_sql_clause("yugioh", "japanese", ""), None);
        assert_eq!(satellite_print_sql_clause("yugioh", "japanese", "1"), None);
        assert_eq!(satellite_print_sql_clause("yugioh", "japanese", "'"), None);
        assert!(satellite_print_sql_clause("yugioh", "japanese", "c2").is_some());
    }

    #[test]
    fn the_fragment_is_a_newline_and_clause_or_nothing() {
        // Both satellite readers splice this straight after their last predicate,
        // so a filtered bucket is a newline plus `and (…)` on the alias they passed.
        assert_eq!(
            satellite_print_fragment("one_piece", "chinese", "c"),
            "\n  and (not (coalesce(c.set_name,'') ~* '(asian|japanese|japan|\\yjp\\y)'))"
        );
        assert_eq!(
            satellite_print_fragment("weiss_schwarz", "western", "x"),
            "\n  and (not (coalesce(x.name,'') ~ '[ぁ-ヿ一-鿿]'))"
        );
        // No row filter means the statement is byte-identical to the old one.
        for (game, bucket) in [
            ("pokemon", "japanese"),
            ("dragon_ball_super", "western"),
            ("riftbound", "chinese"),
            ("magic", "all"),
            ("yugioh", "all"),
            ("one_piece", "korean"),
        ] {
            assert_eq!(
                satellite_print_fragment(game, bucket, "c"),
                "",
                "{game}/{bucket}"
            );
        }
        assert_eq!(satellite_print_fragment("yugioh", "japanese", "t t"), "");
    }

    #[test]
    fn trigram_tokens_drops_tokens_shorter_than_three() {
        assert_eq!(
            trigram_tokens(&query_tokens("039 v")),
            vec!["039".to_string()]
        );
        assert_eq!(
            trigram_tokens(&index_tokens("039/264 vet")),
            vec!["039".to_string(), "264".to_string(), "vet".to_string()]
        );
        assert!(trigram_tokens(&index_tokens("op-01")).is_empty());
        assert!(trigram_tokens(&index_tokens("%%%")).is_empty());
    }

    #[test]
    fn fast_trgm_predicate_binds_only_trigram_tokens_with_escape() {
        let idx = index_tokens("039 vet");
        assert_eq!(
            Coverage::fast_trgm_predicate("039 vet", "$2", 6, &idx).as_deref(),
            Some("c.search_text ilike $6 escape '\\' and c.search_text ilike $7 escape '\\'")
        );
        // The 1-character token `v` is not bound: only `039` gets a placeholder.
        let mixed = index_tokens("039 v");
        assert_eq!(
            Coverage::fast_trgm_predicate("039 v", "$2", 6, &mixed).as_deref(),
            Some("c.search_text ilike $6 escape '\\'")
        );
        assert_eq!(
            Coverage::fast_trgm_predicate("vet", "$2", 6, &[]).as_deref(),
            Some("c.search_text ilike $2 escape '\\'")
        );
    }

    #[test]
    fn fast_trgm_predicate_rejects_wildcard_only_and_short_phrases() {
        assert_eq!(
            Coverage::fast_trgm_predicate("%%%", "$2", 4, &index_tokens("%%%")),
            None
        );
        assert_eq!(
            Coverage::fast_trgm_predicate("___", "$2", 4, &index_tokens("___")),
            None
        );
        assert_eq!(
            Coverage::fast_trgm_predicate("1/2", "$2", 4, &index_tokens("1/2")),
            None
        );
        assert_eq!(
            Coverage::fast_trgm_predicate("a_b", "$2", 4, &index_tokens("a_b")),
            None
        );
        // `op-01` has no alphanumeric run of three characters: no trigram index
        // can serve the phrase, so the fast pass declines it.
        let op01 = index_tokens("op-01");
        assert_eq!(Coverage::fast_trgm_predicate("op-01", "$2", 4, &op01), None);
    }

    #[test]
    fn prefix_upper_bound_covers_alpha_and_digits() {
        assert_eq!(prefix_upper_bound("ve").as_deref(), Some("vf"));
        assert_eq!(prefix_upper_bound("03").as_deref(), Some("04"));
        assert_eq!(prefix_upper_bound("9").as_deref(), Some("9\u{7f}"));
        assert_eq!(prefix_upper_bound("z").as_deref(), Some("z\u{7f}"));
        assert_eq!(prefix_upper_bound("zz").as_deref(), Some("zz\u{7f}"));
        assert_eq!(prefix_upper_bound("99").as_deref(), Some("99\u{7f}"));
        assert_eq!(prefix_upper_bound("vet"), None);
        assert_eq!(prefix_upper_bound(""), None);
        assert_eq!(prefix_upper_bound("V3"), None);
    }

    #[test]
    fn coverage_numbers_placeholders_in_token_order() {
        let coverage = Coverage::new(2, 4);
        assert_eq!(
            coverage.all("m.tflat"),
            "m.tflat like $4 escape '\\' and m.tflat like $5 escape '\\'"
        );
        let predicate = coverage.predicate("$1", "$2");
        let both = "m.tflat like $4 escape '\\' and m.tflat like $5 escape '\\'";
        assert!(predicate.contains(&format!("({both})")));
        assert!(predicate.contains("word_similarity($1, m.sflat) > 0.4"));
        assert!(predicate.contains("word_similarity($1, m.nflat) > 0.4"));
        let ranking = coverage.ranking("$1");
        let one = "((m.nflat like $4 escape '\\')::int)";
        let two = "((m.nflat like $5 escape '\\')::int)";
        assert!(ranking.contains(&format!("{one} + {two}")));
        assert!(ranking.contains("((m.sflat like $4 escape '\\')::int)"));
        assert!(ranking.contains(&format!("when {both} then 6")));
        assert!(ranking.starts_with("case when $1 <> '' and replace($1, '-', '') = m.nflat"));
    }

    #[test]
    fn coverage_without_tokens_falls_back_to_similarity_only() {
        let coverage = Coverage::new(0, 4);
        let similarity = "word_similarity($1, m.sflat) > 0.4 or word_similarity($1, m.nflat) > 0.4";
        assert_eq!(
            coverage.predicate("$1", "$2"),
            format!("{similarity} or m.tflat like $2 escape '\\'")
        );
        let name_arm = "when $1 <> '' and replace($1, '-', '') = m.nflat then 0";
        let set_arm = "when $1 <> '' and replace($1, '-', '') = m.sflat then 1";
        assert_eq!(
            coverage.ranking("$1"),
            format!("case {name_arm} {set_arm} else 7 end")
        );
    }
}
