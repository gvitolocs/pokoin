//! The `Illus.` credit half of `market/src/ocr-artists.js`, ported.
//!
//! `parseOcrArtists` is the source of truth: one non-global regex finds the
//! first `Illus.`-shaped token in the OCR text, the capture runs to the end of
//! the (80-character-capped) credit, the capture is split on `/`, `&`, `,` and
//! the word `and`, and every part goes through `normalizeArtistName`.
//!
//! The matching half of the JS file (`matchOcrArtist` and the pokemontcg.io
//! name pool behind it) is deliberately NOT ported: this tool decides with the
//! known-name token-prefix rule of `artists.rs` instead, whose only book is
//! `marketplace_blueprint_artists` — so no catalog of known names is needed here.
//! [`fold_artist_key`] is the one piece of that half this tool does need.

use std::sync::OnceLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

fn illus_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        // concat!, not a trailing `\`: inside a raw string the backslash is
        // part of the pattern, and both regexes silently matched nothing.
        Regex::new(concat!(
            r"(?i)\b(?:illu|mllus|illus|ithus|ilus|ilius|wus|fles|llus)(?:\.\s*|\s+)",
            r"([A-Za-z0-9\u{C0}-\u{24F}][A-Za-z0-9\u{C0}-\u{24F} .,'/&-]{0,80})",
        ))
        .expect("illus regex compiles")
    })
}

/// Same alternation, same order, same trailing word boundary: the first hit
/// ends the credit. `©` and `NO.` are why the boundary matters — a mark with no
/// word character after it is not a cut.
fn cut_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?i)\s+(?:during your turn|you may play|weakness|retreat|when your|",
            r"pokémon-|pokemon-|while\b|it['\u{2019}]s\b|this attack\b|once during\b|",
            r"\u{A9}|NO\.|HT:|WT:|\bWh\b|\bRes\b|\d{1,3}[a-z]?/\d{2,4})\b",
        ))
        .expect("cut regex compiles")
    })
}

fn whitespace_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").expect("whitespace regex compiles"))
}

fn tail_punct_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[.,;:]+$").expect("tail punct regex compiles"))
}

fn collector_tail_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\d+[a-z]?/\d+.*$").expect("collector tail regex compiles"))
}

fn bare_number_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\s+\d+[a-z]?$").expect("bare number regex compiles"))
}

fn your_turn_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\s+(?:your\s+)?turn$").expect("your turn regex compiles"))
}

fn code_tail_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\s*c?\d{4}$").expect("code tail regex compiles"))
}

fn promo_zero_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^0\d{3}$").expect("promo zero regex compiles"))
}

fn letter_digit_tail_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\s+[A-Za-z]+\d+[A-Za-z0-9]*.*$").expect("letter digit tail compiles")
    })
}

fn short_code_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\s+[A-Za-z]{1,2}\d[A-Za-z0-9]?$").expect("short code regex compiles")
    })
}

fn v_mechanic_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\s+v(?:rule|max|star).*$").expect("v mechanic regex compiles")
    })
}

fn company_tail_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:nintendo|creatures|game\s*freak)\b.*$")
            .expect("company tail regex compiles")
    })
}

/// `STUDIO_FIX`: a credit that IS one of these studios collapses to its stored
/// spelling, and nothing else in `normalizeArtistName` runs.
fn studio_fix(name: &str) -> Option<&'static str> {
    static FIXES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let fixes = FIXES.get_or_init(|| {
        [
            (
                r"(?i)^sban graphics(?:\s+(?:pok|vrule|v rule))?$",
                "5ban Graphics",
            ),
            (
                r"(?i)^5ban graphics(?:\s+(?:pok|vrule|v rule))?$",
                "5ban Graphics",
            ),
            (r"(?i)^planeta(?:\s+vrule)?$", "PLANETA"),
        ]
        .into_iter()
        .map(|(pattern, fixed)| (Regex::new(pattern).expect("studio fix compiles"), fixed))
        .collect()
    });
    fixes
        .iter()
        .find(|(pattern, _)| pattern.is_match(name))
        .map(|(_, fixed)| *fixed)
}

fn planeta_lead_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^planeta\s+[a-z]").expect("planeta lead compiles"))
}

fn planeta_strip_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^planeta\s+").expect("planeta strip compiles"))
}

fn credits_split_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\s*(?:/|&|,|\band\b)\s*").expect("credits split compiles"))
}

/// `cutIllusTail`: collapse whitespace, keep what is before the first rules-text
/// marker, drop trailing punctuation.
pub fn cut_illus_tail(raw: &str) -> String {
    let text = whitespace_re().replace_all(raw, " ").trim().to_string();
    if text.is_empty() {
        return String::new();
    }
    let head = match cut_re().find(&text) {
        Some(hit) => text[..hit.start()].to_string(),
        None => text,
    };
    let head = tail_punct_re().replace_all(&head, "");
    head.trim().to_string()
}

/// `normalizeArtistName`: the credit as it should be written to the database.
pub fn normalize_artist_name(raw: &str) -> String {
    let mut name = cut_illus_tail(raw);
    if name.is_empty() {
        return String::new();
    }
    name = collector_tail_re().replace(&name, "").trim().to_string();
    name = bare_number_re().replace(&name, "").trim().to_string();
    name = your_turn_re().replace(&name, "").trim().to_string();
    if !promo_zero_re().is_match(&name) {
        name = code_tail_re().replace(&name, "").trim().to_string();
    }
    name = letter_digit_tail_re()
        .replace_all(&name, "")
        .trim()
        .to_string();
    name = short_code_re().replace(&name, "").trim().to_string();
    name = v_mechanic_re().replace(&name, "").trim().to_string();
    name = company_tail_re().replace(&name, "").trim().to_string();
    name = whitespace_re().replace_all(&name, " ").to_string();
    if let Some(fixed) = studio_fix(&name) {
        return fixed.to_string();
    }
    if planeta_lead_re().is_match(&name) {
        name = planeta_strip_re().replace(&name, "PLANETA ").to_string();
    }
    name
}

/// `splitArtistCredits`, then `normalizeArtistName`, then drop the empties:
/// `parseOcrArtists`.
pub fn parse_ocr_artists(text: &str) -> Vec<String> {
    let blob = text.replace('\n', " ");
    let Some(caps) = illus_re().captures(&blob) else {
        return Vec::new();
    };
    let Some(found) = caps.get(1) else {
        return Vec::new();
    };
    credits_split_re()
        .split(found.as_str())
        .map(normalize_artist_name)
        .filter(|name| !name.is_empty())
        .collect()
}

/// The `normalized_artist` column value: diacritics folded away, lowercase,
/// whitespace collapsed. Byte-for-byte the JS `normalize('NFD')` +
/// `replace(/\p{M}/gu, '')` + `toLowerCase()` + `replace(/\s+/g, ' ')` +
/// `trim()` of `fill-missing-artists-from-ocr-io.js`.
pub fn normalized_artist_key(name: &str) -> String {
    let folded: String = name
        .nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect();
    let lowered = folded.to_lowercase();
    let spaced = whitespace_re().replace_all(&lowered, " ");
    spaced.trim().to_string()
}

/// `foldArtistKey` at `market/src/ocr-artists.js:232-239`, rule for rule and in
/// that order:
///
/// 1. diacritics folded away (NFD, combining marks dropped — the same fold as
///    [`normalized_artist_key`], `ocr-artists.js:10-12`);
/// 2. `toLowerCase()`;
/// 3. `sben | sbon | sban` → `5ban` (:235);
/// 4. `grophics | grephics` → `graphics` (:236);
/// 5. every character outside `[a-z0-9]` dropped (:237);
/// 6. every remaining digit dropped (:238).
///
/// 5 and 6 together leave letters only, which is why `5ban Graphics`, `sbon
/// grophics` and `SBan Graphics` all fold to `bangraphics` even though
/// [`normalized_artist_key`] keeps them apart. A credit that folds to nothing (a
/// bare collector number) has no key and must never match.
pub fn fold_artist_key(name: &str) -> String {
    let folded: String = name
        .nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect();
    let repaired = folded
        .to_lowercase()
        .replace("sben", "5ban")
        .replace("sbon", "5ban")
        .replace("sban", "5ban")
        .replace("grophics", "graphics")
        .replace("grephics", "graphics");
    repaired.chars().filter(char::is_ascii_alphabetic).collect()
}
