//! Satellite (non-Pokémon) marketplace text matching.
//!
//! One Piece, Magic, Lorcana … have no Meili index and no local catalog, so their
//! typeahead and results page query `marketplace_search_candidates` in PostgreSQL.
//!
//! Two-pass execution keeps both speed and recall:
//! - Fast pass: hits the existing `gin (search_text gin_trgm_ops)` index directly
//!   via `c.search_text ilike $n` (or the `name_prefix` / `set_prefix` btree index
//!   for short 1-2 letter alpha prefixes), computing hyphen-flat ranking only on
//!   the small matched candidate set (~5–25 ms even on 125k-row Magic).
//! - Fallback pass (only when the fast pass returns 0 rows): hyphen-flattened
//!   `tflat` + `word_similarity` for typos and hyphen-stripped set codes whose
//!   `search_text` only carries the hyphenated form.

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

/// True when at least one token has >= 3 characters so `pg_trgm` GIN can use it.
pub fn has_trigram_token(tokens: &[String]) -> bool {
    tokens.iter().any(|t| t.chars().count() >= 3)
}

/// Exclusive upper bound for a short lowercase ASCII alpha prefix (`"ve"` →
/// `Some("vf")`), allowing btree range scans on `name_prefix` / `set_prefix`.
pub fn prefix_upper_bound(prefix: &str) -> Option<String> {
    if prefix.is_empty() || prefix.len() > 2 || !prefix.bytes().all(|b| b.is_ascii_lowercase()) {
        return None;
    }
    let mut bytes = prefix.as_bytes().to_vec();
    while let Some(last) = bytes.pop() {
        if last < b'z' {
            bytes.push(last + 1);
            return String::from_utf8(bytes).ok();
        }
    }
    None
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

    /// GIN-indexed fast predicate against raw `c.search_text` (`search_text_trgm_idx`).
    /// Returns `None` when no trigram (>= 3 chars) exists in `idx_tokens` or `phrase`.
    pub fn fast_trgm_predicate(
        phrase: &str,
        phrase_like: &str,
        idx_first: usize,
        idx_tokens: &[String],
    ) -> Option<String> {
        if has_trigram_token(idx_tokens) {
            let clause = (0..idx_tokens.len())
                .map(|i| format!("c.search_text ilike ${}", idx_first + i))
                .collect::<Vec<_>>()
                .join(" and ");
            return Some(clause);
        }
        if phrase.chars().count() >= 3 {
            return Some(format!("c.search_text ilike {phrase_like}"));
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
    fn fast_trgm_predicate_uses_index_tokens_or_phrase() {
        let idx = index_tokens("039 vet");
        assert_eq!(
            Coverage::fast_trgm_predicate("039 vet", "$2", 6, &idx).as_deref(),
            Some("c.search_text ilike $6 and c.search_text ilike $7")
        );
        let short_with_hyphen = index_tokens("op-01");
        assert_eq!(
            Coverage::fast_trgm_predicate("op-01", "$2", 6, &short_with_hyphen).as_deref(),
            Some("c.search_text ilike $2")
        );
        let too_short = index_tokens("ve");
        assert_eq!(
            Coverage::fast_trgm_predicate("ve", "$2", 6, &too_short),
            None
        );
    }

    #[test]
    fn prefix_upper_bound_handles_short_alpha_only() {
        assert_eq!(prefix_upper_bound("ve").as_deref(), Some("vf"));
        assert_eq!(prefix_upper_bound("az").as_deref(), Some("b"));
        assert_eq!(prefix_upper_bound("zz"), None);
        assert_eq!(prefix_upper_bound("03"), None);
        assert_eq!(prefix_upper_bound("vet"), None);
    }
}
