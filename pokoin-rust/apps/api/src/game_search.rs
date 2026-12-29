//! Satellite (non-Pokémon) marketplace text matching.
//!
//! One Piece, Magic, Lorcana … have no Meili index and no local catalog, so their
//! typeahead and results page query `marketplace_search_candidates` in PostgreSQL.
//!
//! Two-pass execution keeps both speed and recall:
//! - Fast pass: hits the existing `gin (search_text gin_trgm_ops)` index directly
//!   via `c.search_text ilike $n escape '\'` ([`IndexScan`]), or the `name_prefix` /
//!   `set_prefix` btree index when no word is long enough for a trigram
//!   ([`PrefixScan`]), and filters and ranks only the small matched candidate set
//!   (~5–25 ms even on 125k-row Magic).
//! - Fallback pass (only when the fast pass returns 0 rows): the same filter over
//!   the whole table plus `word_similarity` for typos and punctuation-stripped set
//!   codes whose `search_text` only carries the punctuated form.
//!
//! Punctuation never decides a match: `dd crow`, `d.d. crow` and `d d crow` are all
//! `D.D. Crow`. A one-character word is matched as a word, not as a substring: `x` in
//! `x unstable` is the card `X`, not every name with an x in it.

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

/// [`index_tokens`] with repeats kept: `d.d.` is two segments.
fn segments(word: &str) -> impl Iterator<Item = &str> {
    word.split(|ch: char| !ch.is_alphanumeric())
        .filter(|segment| !segment.is_empty())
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

/// The punctuation game catalogues print inside names, set titles and codes, as a
/// Postgres bracket expression. The characters are listed because `[:alnum:]` depends
/// on the database locale and would drop every Japanese letter under `C`. One regex
/// pass costs what the `replace` for `-` did; `translate` with this list costs 10x,
/// which the fallback's statement timeout does not leave room for.
const PUNCTUATION_SQL: &str =
    r#"'[]\\(){}<>|&*+=_#%@~^$.,:;!?/"''’‘`“”–—·・…☆★♡♥♪†×〜～「」『』（）【】！？：[-]+'"#;

/// `text` lowercased with its punctuation dropped; spaces stay.
fn flat_sql(text: &str) -> String {
    format!("regexp_replace(lower({text}),{PUNCTUATION_SQL},'','g')")
}

/// A word of one ASCII letter or digit. One CJK character is a word of its own in the
/// middle of a name, so it keeps matching anywhere.
fn is_single(token: &str) -> bool {
    token.len() == 1 && token.bytes().all(|b| b.is_ascii_alphanumeric())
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

/// The fast pass over the `gin_trgm_ops` index on `search_text`: one clause per typed
/// word that has a trigram, each a list of spellings the raw text may carry.
struct IndexScan {
    words: Vec<Vec<String>>,
}

impl IndexScan {
    fn new(phrase: &str) -> Self {
        let mut words: Vec<Vec<String>> = Vec::new();
        for typed in phrase.split_whitespace() {
            let long = trigram_tokens(&index_tokens(typed));
            let joined = segments(typed).collect::<String>().to_lowercase();
            // Initials are printed with separators the index keeps: `B.F.M.`, `D/D/D`.
            // Either spelling may be typed, so a short word asks for all of them.
            if joined.len() >= 3
                && joined.bytes().all(|b| b.is_ascii_lowercase())
                && may_be_initials(typed)
            {
                let spaced = |separator: &str| {
                    joined
                        .chars()
                        .map(String::from)
                        .collect::<Vec<_>>()
                        .join(separator)
                };
                words.push(vec![
                    like_pattern(&joined),
                    like_pattern(&spaced(".")),
                    like_pattern(&spaced("/")),
                ]);
            } else {
                words.extend(long.iter().map(|token| vec![like_pattern(token)]));
            }
        }
        words.dedup();
        words.truncate(MAX_TOKENS);
        Self { words }
    }

    /// The index condition over `c.search_text`, its patterns numbered from `first`, or
    /// `None` when no typed word has a trigram and the condition would read the table.
    fn predicate(&self, first: usize) -> Option<String> {
        if self.words.is_empty() {
            return None;
        }
        let mut number = first;
        let clauses = self.words.iter().map(|spellings| {
            let any = spellings
                .iter()
                .map(|_| {
                    let clause = format!("c.search_text ilike ${number} escape '\\'");
                    number += 1;
                    clause
                })
                .collect::<Vec<_>>()
                .join(" or ");
            if spellings.len() == 1 {
                any
            } else {
                format!("({any})")
            }
        });
        Some(clauses.collect::<Vec<_>>().join(" and "))
    }

    /// The patterns in placeholder order.
    fn patterns(&self) -> Vec<String> {
        self.words.iter().flatten().cloned().collect()
    }
}

/// Whether `typed` spells initials (`b.f.m.`), or is a word short enough to be some
/// typed without their separators (`bfm`, `ben`).
fn may_be_initials(typed: &str) -> bool {
    let mut parts = segments(typed).map(|part| part.chars().count());
    match (parts.next(), parts.next()) {
        (Some(only), None) => only <= 4,
        (Some(1), Some(1)) => parts.all(|length| length == 1),
        _ => false,
    }
}

/// The fast pass when no typed word has a trigram: btree ranges on `name_prefix` and
/// `set_prefix`. One short word reads its own range. Several read the range of the
/// first, and only when a one-character word is among them (`k bt`): that word is the
/// card, which the full scan would bury under every text that mentions the rest.
struct PrefixScan {
    /// `[low, high)` pairs.
    ranges: Vec<(String, String)>,
}

impl PrefixScan {
    fn new(tokens: &[String]) -> Option<Self> {
        let head = tokens.first()?;
        if tokens.len() > 1 && !tokens.iter().any(|token| is_single(token)) {
            return None;
        }
        let mut ranges = vec![(head.clone(), prefix_upper_bound(head)?)];
        let bytes = head.as_bytes();
        // `cc` is also `C.C.`, wherever the prefix column keeps the dots.
        if bytes.len() == 2 && bytes.iter().all(u8::is_ascii_lowercase) {
            let (first, second) = head.split_at(1);
            ranges.push((
                format!("{first}.{second}"),
                format!("{first}.{}", prefix_upper_bound(second)?),
            ));
        }
        Some(Self { ranges })
    }

    /// The btree condition, its bounds numbered from `first`.
    fn predicate(&self, first: usize) -> String {
        (0..self.ranges.len())
            .flat_map(|index| {
                let (low, high) = (first + 2 * index, first + 2 * index + 1);
                ["name_prefix", "set_prefix"]
                    .map(|column| format!("(c.{column} >= ${low} and c.{column} < ${high})"))
            })
            .collect::<Vec<_>>()
            .join(" or ")
    }

    /// The bounds in placeholder order.
    fn bounds(&self) -> Vec<String> {
        self.ranges
            .iter()
            .flat_map(|(low, high)| [low.clone(), high.clone()])
            .collect()
    }
}

/// The indexed pass of one typed phrase: a condition over the raw candidate row `c`
/// and the values its placeholders bind, in order.
pub struct FastScan {
    pub condition: String,
    pub values: Vec<String>,
}

impl FastScan {
    /// `tokens` are the [`query_tokens`] of `phrase`; placeholders are numbered from
    /// `first`. `None` when no index can answer and only the fallback pass is left.
    pub fn new(phrase: &str, tokens: &[String], first: usize) -> Option<Self> {
        let index = IndexScan::new(phrase);
        if let Some(condition) = index.predicate(first) {
            return Some(Self {
                condition,
                values: index.patterns(),
            });
        }
        let prefix = PrefixScan::new(tokens)?;
        Some(Self {
            condition: prefix.predicate(first),
            values: prefix.bounds(),
        })
    }

    /// The same scan, also reading collector numbers that start with a lone short word
    /// (`03`). A trigram scan already covers the number through `search_text`.
    pub fn or_collector_number(mut self, tokens: &[String], first: usize) -> Self {
        if tokens.len() == 1 && self.values.first() == tokens.first() {
            self.condition = format!(
                "{} or lower(c.card_number) = ${first} or lower(c.card_number) like ${first} || '%'",
                self.condition
            );
        }
        self
    }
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

/// A candidate column of the satellite statements, read through `m`.
#[derive(Clone, Copy)]
enum Field {
    Name,
    Set,
    Text,
}

impl Field {
    /// Punctuation dropped; what a word of two characters or more is matched against.
    fn flat(self) -> &'static str {
        match self {
            Field::Name => "m.nflat",
            Field::Set => "m.sflat",
            Field::Text => "m.tflat",
        }
    }

    /// Punctuation kept, so a one-character word still has its edges (`S-Snake`).
    fn printed(self) -> &'static str {
        match self {
            Field::Name => "m.nprint",
            Field::Set => "m.sprint",
            Field::Text => "m.tprint",
        }
    }
}

/// How a one-character word may end.
#[derive(Clone, Copy, PartialEq, Eq)]
enum End {
    /// The word is that character.
    Whole,
    /// It may be the start of a longer word when it closes the query: `luffy g` on the
    /// way to `gear`. Anywhere else the owner has already typed a space after it.
    Open,
}

/// The typed words against the flattened candidate columns ([`Coverage::columns`]).
pub struct Coverage {
    /// Placeholder number of the first token parameter.
    first: usize,
    tokens: Vec<String>,
}

impl Coverage {
    /// `first` is the `$n` number of the first token, bound in [`Coverage::patterns`]
    /// order.
    pub fn new(tokens: &[String], first: usize) -> Self {
        Self {
            first,
            tokens: tokens.to_vec(),
        }
    }

    /// The bound pattern of each token: a `like` substring, or a whole-word regex.
    pub fn patterns(&self) -> impl Iterator<Item = String> + '_ {
        self.tokens.iter().map(|token| {
            if is_single(token) {
                format!(r"\m{token}\M")
            } else {
                like_pattern(token)
            }
        })
    }

    /// The candidate columns every clause here reads, computed once per row by the
    /// wrapping subquery: `nflat` name, `sflat` expansion, `tflat` whole search text,
    /// and the same three as printed when a one-character word or initials were typed.
    pub fn columns(&self) -> String {
        let sources = [
            ("n", "c.name"),
            ("s", "coalesce(c.set_name,'')"),
            ("t", "c.search_text"),
        ];
        let mut columns = sources
            .map(|(name, source)| format!("{} as {name}flat", flat_sql(source)))
            .to_vec();
        if self.has_single() || self.has_initials() {
            columns.extend(sources.map(|(name, source)| format!("lower({source}) as {name}print")));
        }
        columns.join(",")
    }

    fn has_single(&self) -> bool {
        self.tokens.iter().any(|token| is_single(token))
    }

    /// The query is one word of two to four letters: `cc` may be `C.C.`.
    fn has_initials(&self) -> bool {
        matches!(self.tokens.as_slice(), [word]
            if (2..=4).contains(&word.len()) && word.bytes().all(|b| b.is_ascii_lowercase()))
    }

    /// Token `index` is in `field`.
    fn matches(&self, index: usize, field: Field, end: End) -> String {
        let pattern = format!("${}", self.first + index);
        if !is_single(&self.tokens[index]) {
            return format!("{} like {pattern} escape '\\'", field.flat());
        }
        if end == End::Open && index + 1 == self.tokens.len() {
            // Without its closing `\M`.
            return format!("{} ~ left({pattern},-2)", field.printed());
        }
        format!("{} ~ {pattern}", field.printed())
    }

    /// `field` contains every token.
    fn all(&self, field: Field, end: End) -> String {
        (0..self.tokens.len())
            .map(|index| self.matches(index, field, end))
            .collect::<Vec<_>>()
            .join(" and ")
    }

    /// How many of the tokens `field` contains.
    fn hits(&self, field: Field) -> String {
        (0..self.tokens.len())
            .map(|index| format!("(({})::int)", self.matches(index, field, End::Whole)))
            .collect::<Vec<_>>()
            .join(" + ")
    }

    /// Every token appears in at least one of `fields`.
    fn any_of(&self, fields: &[Field]) -> String {
        (0..self.tokens.len())
            .map(|index| {
                let any = fields
                    .iter()
                    .map(|field| self.matches(index, *field, End::Whole))
                    .collect::<Vec<_>>()
                    .join(" or ");
                format!("({any})")
            })
            .collect::<Vec<_>>()
            .join(" and ")
    }

    /// The exact row filter over the fast pass's candidates: `where …`, or nothing when
    /// no token was typed. The index only answered for words of three characters.
    pub fn filter(&self) -> String {
        if self.tokens.is_empty() {
            return String::new();
        }
        format!(" where {}", self.all(Field::Text, End::Open))
    }

    /// Row filter of the fallback pass: the tokens must all be somewhere in the
    /// candidate's own text, with the trigram similarity fallback that keeps a
    /// misspelling working. The caller wraps it in its own "no query typed yet" arm.
    pub fn predicate(&self, phrase: &str, like: &str) -> String {
        let similarity = format!(
            "word_similarity({phrase}, m.sflat) > 0.4 or word_similarity({phrase}, m.nflat) > 0.4"
        );
        if self.tokens.is_empty() {
            return format!("{similarity} or m.tflat like {like} escape '\\'");
        }
        format!("({}) or {similarity}", self.all(Field::Text, End::Open))
    }

    /// Relevance: an exact card name first, then rows whose expansion *and* name
    /// the query covers, then a pure name or pure expansion reading, then a card
    /// name plus expansion code (`luffy op01`), then anything else that mentions
    /// the tokens. Names and expansions compare without punctuation or spaces, so
    /// `d d crow`, `dd crow` and `d.d. crow` are the same exact name.
    ///
    /// A one-character word adds three readings: the name opens with the query and
    /// has that word whole (`v` → `V - Streetkid`, `a wing` → `A-Wing`), the name *is*
    /// that word and the rest is elsewhere in the text (`x unstable` → `X`), and,
    /// last of the name readings, a name word that only starts with it (`Viktor`).
    /// A short word puts names that open with it as initials before names that merely
    /// contain it (`cc` → `C.C. (Alternate Art)`, then `CCGs Reaper`).
    pub fn ranking(&self, phrase: &str) -> String {
        let squash = |flat: &str| format!("replace({flat},' ','')");
        let typed = squash(&flat_sql(phrase));
        let name = squash("m.nflat");
        let single = self.has_single();
        let mut arms = vec![format!("{typed} <> '' and {name} = {typed}")];
        if self.has_initials() {
            arms.push(format!(
                "starts_with({},regexp_replace({typed},'(.)','\\1.','g'))",
                Field::Name.printed()
            ));
        }
        if single {
            let singles = (0..self.tokens.len())
                .filter(|index| is_single(&self.tokens[*index]))
                .map(|index| self.matches(index, Field::Name, End::Whole))
                .collect::<Vec<_>>();
            arms.push(format!(
                "starts_with({name},{typed}) and {}",
                singles.join(" and ")
            ));
            arms.push(format!(
                "length({name}) = 1 and ({}) and {}",
                singles.join(" or "),
                self.all(Field::Text, End::Open)
            ));
        }
        arms.push(format!("{typed} <> '' and {} = {typed}", squash("m.sflat")));
        if !self.tokens.is_empty() {
            let names = self.hits(Field::Name);
            let sets = self.hits(Field::Set);
            let total = self.tokens.len();
            arms.push(format!("{names} = {total} and {sets} = {total}"));
            arms.push(format!("{names} = {total}"));
            if single {
                arms.push(self.all(Field::Name, End::Open));
            }
            arms.push(format!("{sets} = {total}"));
            arms.push(format!(
                "{} and {sets} >= 1",
                self.any_of(&[Field::Name, Field::Set])
            ));
            arms.push(self.all(Field::Text, End::Whole));
        }
        let ranked = arms
            .iter()
            .enumerate()
            .map(|(rank, arm)| format!("when {arm} then {rank}"))
            .collect::<Vec<_>>();
        format!("case {} else {} end", ranked.join(" "), arms.len())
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

    /// The index condition of `phrase` from `$6`, and what it binds.
    fn scan(phrase: &str) -> (Option<String>, Vec<String>) {
        let index = IndexScan::new(phrase);
        (index.predicate(6), index.patterns())
    }

    #[test]
    fn index_scan_binds_only_trigram_words_with_escape() {
        let (condition, patterns) = scan("luffy zoro");
        assert_eq!(
            condition.as_deref(),
            Some("c.search_text ilike $6 escape '\\' and (c.search_text ilike $7 escape '\\' or c.search_text ilike $8 escape '\\' or c.search_text ilike $9 escape '\\')")
        );
        assert_eq!(patterns, ["%luffy%", "%zoro%", "%z.o.r.o%", "%z/o/r/o%"]);
        // The 1-character word `v` is not bound: only `039` gets a placeholder.
        let (condition, patterns) = scan("039 v");
        assert_eq!(
            condition.as_deref(),
            Some("c.search_text ilike $6 escape '\\'")
        );
        assert_eq!(patterns, ["%039%"]);
        assert_eq!(
            scan("039/264 dawn-treader").1,
            ["%039%", "%264%", "%dawn%", "%treader%"]
        );
    }

    #[test]
    fn index_scan_reads_initials_in_every_spelling() {
        let spellings = ["%bfm%", "%b.f.m%", "%b/f/m%"];
        for typed in ["bfm", "b.f.m.", "b.f.m", "b/f/m"] {
            assert_eq!(scan(typed).1, spellings, "{typed}");
        }
        assert_eq!(scan("p.j. crowley").1, ["%crowley%"]);
        assert_eq!(scan("d d crow").1, ["%crow%", "%c.r.o.w%", "%c/r/o/w%"]);
    }

    #[test]
    fn index_scan_rejects_phrases_without_a_trigram() {
        // `op-01` has no alphanumeric run of three characters: no trigram index can
        // serve the phrase, so the fast pass declines it.
        for phrase in ["%%%", "___", "1/2", "a_b", "op-01", "x", "k bt", "c.c."] {
            assert_eq!(scan(phrase), (None, Vec::new()), "{phrase}");
        }
    }

    fn fast(phrase: &str) -> Option<FastScan> {
        FastScan::new(phrase, &query_tokens(phrase), 6)
    }

    #[test]
    fn short_words_read_the_prefix_index() {
        let one = fast("V").unwrap();
        assert_eq!(
            one.condition,
            "(c.name_prefix >= $6 and c.name_prefix < $7) or (c.set_prefix >= $6 and c.set_prefix < $7)"
        );
        assert_eq!(one.values, ["v", "w"]);
        // Two letters may be initials, and the prefix column may keep their dots.
        for typed in ["cc", "c.c.", "C.C."] {
            let two = fast(typed).unwrap();
            assert_eq!(two.values, ["cc", "cd", "c.c", "c.d"], "{typed}");
            assert!(two.condition.contains("c.name_prefix >= $8"), "{typed}");
        }
        assert_eq!(fast("03").unwrap().values, ["03", "04"]);
    }

    #[test]
    fn a_lone_letter_next_to_a_short_word_never_scans_the_table_first() {
        assert_eq!(fast("k bt").unwrap().values, ["k", "l"]);
        assert_eq!(fast("d d d").unwrap().values, ["d", "e"]);
        // A trigram word keeps the GIN index; the letter is left to the row filter.
        assert_eq!(fast("a wingman").unwrap().values, ["%wingman%"]);
        // Two short words without a letter keep the complete scan.
        assert!(fast("op 01").is_none());
        assert!(fast("炎").is_none());
    }

    #[test]
    fn only_a_lone_short_word_reads_collector_numbers() {
        let number = |phrase: &str| {
            let tokens = query_tokens(phrase);
            FastScan::new(phrase, &tokens, 6)
                .unwrap()
                .or_collector_number(&tokens, 6)
                .condition
                .contains("lower(c.card_number) like $6 || '%'")
        };
        assert!(number("03"));
        assert!(number("v"));
        assert!(!number("k bt"));
        assert!(!number("luffy"));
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

    fn coverage(phrase: &str) -> Coverage {
        Coverage::new(&query_tokens(phrase), 4)
    }

    #[test]
    fn coverage_numbers_placeholders_in_token_order() {
        let coverage = coverage("luffy op01");
        let both = "m.tflat like $4 escape '\\' and m.tflat like $5 escape '\\'";
        assert_eq!(coverage.filter(), format!(" where {both}"));
        assert_eq!(
            coverage.patterns().collect::<Vec<_>>(),
            ["%luffy%", "%op01%"]
        );
        let predicate = coverage.predicate("$1", "$2");
        assert!(predicate.contains(&format!("({both})")));
        assert!(predicate.contains("word_similarity($1, m.sflat) > 0.4"));
        assert!(predicate.contains("word_similarity($1, m.nflat) > 0.4"));
        let ranking = coverage.ranking("$1");
        let one = "((m.nflat like $4 escape '\\')::int)";
        let two = "((m.nflat like $5 escape '\\')::int)";
        assert!(ranking.contains(&format!("{one} + {two}")));
        assert!(ranking.contains("((m.sflat like $4 escape '\\')::int)"));
        assert!(ranking.contains(&format!("when {both} then 6")));
        assert!(ranking.ends_with("else 7 end"), "{ranking}");
        assert!(ranking.starts_with("case when replace(regexp_replace(lower($1),"));
        // Only a letter or initials read the printed text.
        assert!(!coverage.columns().contains("print"));
        assert!(!ranking.contains("print"));
    }

    #[test]
    fn a_letter_is_a_word_and_only_the_last_one_may_be_unfinished() {
        let sword = coverage("s snake");
        assert_eq!(sword.patterns().collect::<Vec<_>>(), [r"\ms\M", "%snake%"]);
        assert_eq!(
            sword.filter(),
            " where m.tprint ~ $4 and m.tflat like $5 escape '\\'"
        );
        assert_eq!(
            coverage("luffy g").filter(),
            " where m.tflat like $4 escape '\\' and m.tprint ~ left($5,-2)"
        );
        assert_eq!(coverage("V").filter(), " where m.tprint ~ left($4,-2)");
        assert!(sword.columns().contains("lower(c.name) as nprint"));
        // One CJK character is a whole word inside a longer name.
        assert_eq!(
            coverage("炎").filter(),
            " where m.tflat like $4 escape '\\'"
        );
    }

    #[test]
    fn a_letter_ranks_the_card_it_names_before_words_that_start_with_it() {
        let ranking = coverage("v").ranking("$1");
        let order = [
            // `V`
            " <> '' and replace(m.nflat,' ','') = ",
            // `V - Streetkid`
            "starts_with(replace(m.nflat,' ',''),",
            // `X` for `x unstable`
            "length(replace(m.nflat,' ','')) = 1 and (m.nprint ~ $4)",
            // `Agent V`
            "((m.nprint ~ $4)::int) = 1 then",
            // `Viktor Vektor`
            "when m.nprint ~ left($4,-2) then",
        ];
        let at = order.map(|arm| {
            ranking
                .find(arm)
                .unwrap_or_else(|| panic!("{arm}: {ranking}"))
        });
        assert!(at.is_sorted(), "{at:?} {ranking}");
    }

    #[test]
    fn short_words_rank_names_spelled_as_initials_next_to_the_exact_name() {
        for typed in ["cc", "c.c.", "ben", "B.F.M."] {
            let coverage = coverage(typed);
            assert!(coverage.columns().contains("as nprint"), "{typed}");
            let ranking = coverage.ranking("$1");
            let at = ranking.find("when starts_with(m.nprint,").expect(typed);
            assert!(
                ranking[at..].contains(r"'(.)','\1.','g')) then 1 "),
                "{typed}"
            );
        }
        for typed in ["luffy", "op01", "bf sword"] {
            assert!(
                !coverage(typed).ranking("$1").contains("starts_with"),
                "{typed}"
            );
        }
    }

    #[test]
    fn the_punctuation_class_is_one_valid_bracket_expression() {
        let class = PUNCTUATION_SQL
            .strip_prefix("'[]")
            .and_then(|rest| rest.strip_suffix("-]+'"))
            .expect("`]` first and `-` last are literal");
        // `[.`, `[:` and `[=` open a named class inside brackets.
        assert!(class.ends_with('['));
        assert!(
            class.contains(r"\\"),
            "a backslash is an escape in brackets"
        );
        assert!(class.contains("''"), "a quote is doubled in a SQL literal");
        assert!(class.chars().all(|ch| !ch.is_alphanumeric() && ch != ' '));
    }

    #[test]
    fn coverage_without_tokens_falls_back_to_similarity_only() {
        let coverage = Coverage::new(&[], 4);
        let similarity = "word_similarity($1, m.sflat) > 0.4 or word_similarity($1, m.nflat) > 0.4";
        assert_eq!(
            coverage.predicate("$1", "$2"),
            format!("{similarity} or m.tflat like $2 escape '\\'")
        );
        assert_eq!(coverage.filter(), "");
        let typed = format!("replace({},' ','')", flat_sql("$1"));
        let name_arm = format!("when {typed} <> '' and replace(m.nflat,' ','') = {typed} then 0");
        let set_arm = format!("when {typed} <> '' and replace(m.sflat,' ','') = {typed} then 1");
        assert_eq!(
            coverage.ranking("$1"),
            format!("case {name_arm} {set_arm} else 2 end")
        );
    }
}
