//! Satellite (non-Pokémon) marketplace text matching.
//!
//! One Piece, Magic, Lorcana … have no Meili index and no local catalog, so their
//! typeahead and results page are one SQL statement over
//! `marketplace_search_candidates`. That statement used to compare the *whole*
//! typed phrase against `search_text`, so `luffy op01` — a character plus the
//! expansion the owner means — matched almost nothing, and an expansion code lost
//! its hyphen (`op01` for `OP-01`) only matched through the collector number,
//! which sorted last. Here the query becomes a set of tokens that must each appear
//! in the row's own name, expansion or search text, hyphen-insensitively, so
//! `op01`, `OP-01` and `romance dawn` all find `OP-01: Romance Dawn`.

/// Tokens bound as `LIKE` patterns. One search page is 100 rows of a phrase the
/// owner typed by hand; anything longer is a paste, and its tail would only add
/// parameters and exclude rows.
pub const MAX_TOKENS: usize = 8;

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
    fn all(&self, column: &str) -> String {
        (0..self.count)
            .map(|index| format!("{column} like {}", self.like(index)))
            .collect::<Vec<_>>()
            .join(" and ")
    }

    /// How many of the tokens `column` contains.
    fn hits(&self, column: &str) -> String {
        (0..self.count)
            .map(|index| format!("(({column} like {})::int)", self.like(index)))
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
                        .map(|column| format!("{column} like {pattern}"))
                        .collect::<Vec<_>>()
                        .join(" or ")
                )
            })
            .collect::<Vec<_>>()
            .join(" and ")
    }

    /// Row filter: the tokens must all be somewhere in the candidate's own text,
    /// with the trigram similarity fallback that keeps a misspelling working.
    /// The caller wraps it in its own "no query typed yet" arm.
    pub fn predicate(&self, phrase: &str, like: &str) -> String {
        let similarity = format!(
            "word_similarity({phrase}, m.sflat) > 0.4 or word_similarity({phrase}, m.nflat) > 0.4"
        );
        if self.count == 0 {
            return format!("{similarity} or m.tflat like {like}");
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
