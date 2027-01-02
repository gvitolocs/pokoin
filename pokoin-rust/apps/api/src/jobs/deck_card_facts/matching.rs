//! Matches catalog singles to snapshot products by link, number+name, or name.

use std::collections::{BTreeMap, HashMap};

use super::csv::Product;
use super::mapping::{map_product, Fact};

/// One single card from a game's `marketplace_search_candidates`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogCard {
    pub card_id: i64,
    pub name: String,
    pub card_number: String,
    pub set_name: String,
    pub product_variant: String,
    pub image_url: String,
}

/// How a card matched a snapshot product.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Link,
    NumberName,
    Name,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Link => "link",
            Source::NumberName => "number_name",
            Source::Name => "name",
        }
    }
}

/// One catalog single and the facts it matched.
#[derive(Clone, Debug, PartialEq)]
pub struct MatchedFact {
    pub card_id: i64,
    pub source: Source,
    pub fact: Fact,
}

/// Pre-indexed snapshot products for matching one game.
pub struct Matcher<'a> {
    game: &'a str,
    by_id: &'a BTreeMap<i64, Product>,
    by_number_name: HashMap<(String, String), &'a Product>,
    by_name: HashMap<String, Option<&'a Product>>,
}

impl<'a> Matcher<'a> {
    pub fn new(game: &'a str, products: &'a BTreeMap<i64, Product>) -> Self {
        let mut by_number_name: HashMap<(String, String), &'a Product> = HashMap::new();
        let mut name_groups: HashMap<String, Vec<&'a Product>> = HashMap::new();

        for product in products.values() {
            let cleaned =
                clean_card_name(product_display_name(product), product.ext_str("extNumber"));
            let norm_name = normalize_name(&cleaned);
            if norm_name.is_empty() {
                continue;
            }
            let norm_num = normalize_number(product.ext_str("extNumber"));
            if !norm_num.is_empty() {
                by_number_name
                    .entry((norm_num, norm_name.clone()))
                    .or_insert(product);
            }
            name_groups.entry(norm_name).or_default().push(product);
        }

        // Keep a name-only entry only when every product sharing that name
        // agrees on kind, cost, and colours.
        let mut by_name: HashMap<String, Option<&'a Product>> = HashMap::new();
        for (name, group) in name_groups {
            let first_fact = map_product(game, group[0], "");
            let first_sig = fact_signature(&first_fact);
            let agrees = group.iter().skip(1).all(|p| {
                let fact = map_product(game, p, "");
                fact_signature(&fact) == first_sig
            });
            by_name.insert(name, agrees.then_some(group[0]));
        }

        Self {
            game,
            by_id: products,
            by_number_name,
            by_name,
        }
    }

    #[cfg(test)]
    pub fn match_card(&self, card: &CatalogCard, links: &HashMap<i64, i64>) -> Option<MatchedFact> {
        self.match_card_with_product(card, links).map(|(f, _)| f)
    }

    pub fn match_card_with_product(
        &self,
        card: &CatalogCard,
        links: &HashMap<i64, i64>,
    ) -> Option<(MatchedFact, &'a Product)> {
        if let Some(product_id) = links.get(&card.card_id) {
            if let Some(product) = self.by_id.get(product_id) {
                return Some((
                    MatchedFact {
                        card_id: card.card_id,
                        source: Source::Link,
                        fact: map_product(self.game, product, &card.card_number),
                    },
                    product,
                ));
            }
        }

        let cleaned = clean_card_name(&card.name, &card.card_number);
        let norm_name = normalize_name(&cleaned);
        if norm_name.is_empty() {
            return None;
        }
        let norm_num = normalize_number(&card.card_number);
        if !norm_num.is_empty() {
            if let Some(product) = self.by_number_name.get(&(norm_num, norm_name.clone())) {
                return Some((
                    MatchedFact {
                        card_id: card.card_id,
                        source: Source::NumberName,
                        fact: map_product(self.game, product, &card.card_number),
                    },
                    product,
                ));
            }
        }

        if let Some(Some(product)) = self.by_name.get(&norm_name) {
            return Some((
                MatchedFact {
                    card_id: card.card_id,
                    source: Source::Name,
                    fact: map_product(self.game, product, &card.card_number),
                },
                product,
            ));
        }
        None
    }
}

fn fact_signature(f: &Fact) -> (&str, Option<&str>, &[String]) {
    (f.kind.as_str(), f.cost.as_deref(), f.colors.as_slice())
}

pub fn product_display_name(product: &Product) -> &str {
    if !product.name.is_empty() {
        &product.name
    } else {
        &product.clean_name
    }
}

/// Strip brackets first, then remove a trailing ` - X` when `X` matches the
/// product's `extNumber` or looks like a card number token.
pub fn clean_card_name(input: &str, ext_number: &str) -> String {
    let stripped = strip_brackets(input);
    let Some((head, tail)) = stripped.rsplit_once(" - ") else {
        return stripped;
    };
    let head = head.trim();
    let tail = tail.trim();
    if head.is_empty() || tail.is_empty() {
        return stripped;
    }
    if matches_ext_number(tail, ext_number) || looks_like_card_number(tail) {
        head.to_string()
    } else {
        stripped
    }
}

fn matches_ext_number(tail: &str, ext_number: &str) -> bool {
    let norm_tail = normalize_number(tail);
    let norm_ext = normalize_number(ext_number);
    !norm_tail.is_empty() && !norm_ext.is_empty() && norm_tail == norm_ext
}

fn looks_like_card_number(tail: &str) -> bool {
    if tail.contains(char::is_whitespace) {
        return false;
    }
    if !tail.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    if !tail
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '/' | '_'))
    {
        return false;
    }
    if let Some((left, right)) = tail.split_once('/') {
        return !left.is_empty()
            && !right.is_empty()
            && left.chars().any(|c| c.is_ascii_digit())
            && (right.chars().any(|c| c.is_ascii_digit()) || right.contains('-'));
    }
    if tail.contains('-') {
        return tail
            .rsplit('-')
            .next()
            .is_some_and(|last| max_digit_run(last) >= 2);
    }
    tail.chars().all(|c| c.is_ascii_digit()) || max_digit_run(tail) >= 2
}

fn max_digit_run(s: &str) -> usize {
    let mut best = 0;
    let mut cur = 0;
    for c in s.chars() {
        if c.is_ascii_digit() {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

/// Strip bracketed suffixes like `(Full Art)` or `[Promo]`, fold common
/// accents, lowercase, and keep ASCII letters and digits only.
pub fn normalize_name(input: &str) -> String {
    let stripped = strip_brackets(input);
    stripped
        .chars()
        .map(fold_accent)
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Remove `(...)` and `[...]` sections from a card name, keeping surrounding
/// text trimmed and single-spaced.
pub fn strip_brackets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut round = 0usize;
    let mut square = 0usize;
    for c in input.chars() {
        match c {
            '(' => round += 1,
            ')' => round = round.saturating_sub(1),
            '[' => square += 1,
            ']' => square = square.saturating_sub(1),
            _ if round == 0 && square == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Number without rarity prefix (`|`), without `/total`, and without leading
/// zeros. Upper-cased so codes like `op01-016` and `OP01-16` match.
pub fn normalize_number(input: &str) -> String {
    let after_bar = input.rsplit('|').next().unwrap_or(input);
    let before_slash = after_bar.split('/').next().unwrap_or(after_bar).trim();
    let before_slash = strip_variant_suffix(before_slash);
    if before_slash.is_empty() {
        return String::new();
    }
    let upper = before_slash.to_ascii_uppercase();
    strip_leading_zeros_in_segments(&upper)
}

/// Base card number preserving leading zeros in codes (e.g. `OP01-016`), while
/// dropping rarity prefixes, `/total`, and alt-art suffixes like `_p2`.
pub fn base_number(input: &str) -> String {
    let after_bar = input.rsplit('|').next().unwrap_or(input);
    let before_slash = after_bar.split('/').next().unwrap_or(after_bar).trim();
    strip_variant_suffix(before_slash).to_ascii_uppercase()
}

/// Base number for a catalog fallback when the snapshot product has no
/// `extNumber`: strips special printing endings like `OP01-016a`, `OP01-016αa`,
/// `EB04-058a`, `OP01-016-s`, and `12-120C`.
pub fn catalog_base_number(input: &str) -> String {
    let mut base = base_number(input);
    for suffix in ["-S", "-P", "-SP", "-AA"] {
        if let Some(head) = base.strip_suffix(suffix) {
            if head.chars().any(|c| c.is_ascii_digit()) {
                base = head.trim().to_string();
                break;
            }
        }
    }
    let trimmed = base.trim_end_matches(|c: char| c.is_alphabetic());
    if !trimmed.is_empty()
        && trimmed
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_digit())
    {
        return trimmed.to_string();
    }
    base
}

fn strip_variant_suffix(raw: &str) -> &str {
    if let Some((head, tail)) = raw.rsplit_once('_') {
        if tail.starts_with('p')
            || tail.starts_with('P')
            || tail.chars().all(|c| c.is_ascii_digit())
        {
            return head.trim();
        }
    }
    raw
}

fn strip_leading_zeros_in_segments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() {
            let mut digits = String::new();
            digits.push(c);
            while chars.peek().is_some_and(|n| n.is_ascii_digit()) {
                digits.push(chars.next().expect("peeked digit"));
            }
            let trimmed = digits.trim_start_matches('0');
            if trimmed.is_empty() {
                out.push('0');
            } else {
                out.push_str(trimmed);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn fold_accent(c: char) -> char {
    match c {
        'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => 'e',
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'Á' | 'À' | 'Â' | 'Ä' | 'Ã' => 'a',
        'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'Ó' | 'Ò' | 'Ô' | 'Ö' | 'Õ' => 'o',
        'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => 'u',
        'ñ' | 'Ñ' => 'n',
        'ç' | 'Ç' => 'c',
        other => other,
    }
}
