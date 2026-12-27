//! The `Illus.` credit half of `market/src/ocr-artists.js`, ported.
//!
//! `parseOcrArtists` is the source of truth: one non-global regex finds the first
//! `Illus.`-shaped token in the OCR text, the capture ends at that line's end or at
//! the window's limit, whichever comes first, the capture is split on `/`, `&`, `,`
//! and the word `and`, and every part goes through `normalizeArtistName`.
//!
//! [`credit_head`] is this tool's own addition: the name part of a cleaned credit, cut
//! back at a set stamp (the card's own code, a `PROMO`, a code with a digit, a language
//! pair), the card's own name or the first words of the text that follows the name, using
//! the `STOP`/`ENGLISH`/`FLAVOR_SUFFIX` lists of
//! `market/src/ocr-artists.js:22-69,125-144`.
//!
//! The matching half of the JS file (`matchOcrArtist` and the pokemontcg.io
//! name pool behind it) is deliberately NOT ported: this tool decides with the
//! known-name token-prefix rule of `artists.rs` instead, whose only book is
//! `marketplace_blueprint_artists` — so no catalog of known names is needed here.
//! [`fold_artist_key`] is the one piece of that half this tool does need.

use std::collections::HashSet;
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

/// The longest capture [`illus_re`] can return: the character outside the repeat
/// plus the `{0,80}` after it.
const CAPTURE_CHARS: usize = 81;

/// The credit as the first `Illus.`-shaped token in `text` offers it. Nothing in
/// the capture's character class is a newline, so a match on stored text ends the
/// credit at that line's end.
fn credit_capture(text: &str) -> Option<String> {
    illus_re()
        .captures(text)
        .and_then(|caps| caps.get(1))
        .map(|found| found.as_str().to_string())
}

/// `splitArtistCredits`, then `normalizeArtistName`, then drop the empties:
/// `parseOcrArtists`.
///
/// The text is read as stored, not flattened: the line under a credit is the card's
/// own text — `it stores in the fruit on its head. It can easily go` — and a credit
/// that ends at its line's end must not swallow it. Only a capture that filled the
/// whole window can have cut a name off, and only then is the flattened text read
/// again, which is what the old code did to every credit.
pub fn parse_ocr_artists(text: &str) -> Vec<String> {
    let Some(credit) = credit_capture(text) else {
        return Vec::new();
    };
    let credit = if credit.chars().count() < CAPTURE_CHARS {
        credit
    } else {
        credit_capture(&text.replace('\n', " ")).unwrap_or(credit)
    };
    credits_split_re()
        .split(&credit)
        .map(normalize_artist_name)
        .filter(|name| !name.is_empty())
        .collect()
}

/// `STOP` at `market/src/ocr-artists.js:26-34`, whose first eight words are the
/// `JUNK` set of `:22-24`: the words of a rules line or of a sentence.
const STOP_WORDS: &[&str] = &[
    "your",
    "turn",
    "match",
    "the",
    "and",
    "graphics",
    "rule",
    "illus",
    "a",
    "an",
    "as",
    "around",
    "another",
    "became",
    "because",
    "can",
    "comes",
    "creatures",
    "defense",
    "discard",
    "doesn",
    "during",
    "eat",
    "from",
    "gamefreak",
    "if",
    "into",
    "it",
    "its",
    "may",
    "need",
    "nintendo",
    "of",
    "once",
    "play",
    "pok",
    "pokemon",
    "result",
    "retreat",
    "stadium",
    "study",
    "that",
    "then",
    "this",
    "vrule",
    "weakness",
    "what",
    "when",
    "while",
    "with",
    "you",
    "evolves",
    "restored",
    "apparently",
    "swinging",
    "recordings",
    "therefore",
];

/// `ENGLISH` at `market/src/ocr-artists.js:36-69`: the words a flavour text or an
/// attack line is written with.
const FLAVOUR_WORDS: &[&str] = &[
    "attention",
    "away",
    "back",
    "becomes",
    "bigger",
    "blink",
    "body",
    "blown",
    "ceilings",
    "chase",
    "chomps",
    "choose",
    "claws",
    "colors",
    "comes",
    "contraction",
    "done",
    "down",
    "downpours",
    "eating",
    "eats",
    "elegant",
    "enemies",
    "even",
    "fall",
    "flame",
    "force",
    "gathers",
    "given",
    "glow",
    "head",
    "however",
    "inside",
    "itself",
    "knocked",
    "lightning",
    "liquid",
    "loathed",
    "makes",
    "many",
    "membrane",
    "metal",
    "more",
    "mountains",
    "moves",
    "nearly",
    "night",
    "nostrils",
    "others",
    "out",
    "over",
    "plants",
    "pounds",
    "power",
    "prey",
    "purchased",
    "pupa",
    "rank",
    "rhythm",
    "same",
    "sensitive",
    "sharp",
    "shoulders",
    "snow",
    "sound",
    "stolen",
    "stomach",
    "strong",
    "tail",
    "taller",
    "tap",
    "temperature",
    "them",
    "they",
    "tough",
    "turns",
    "uses",
    "using",
    "water",
    "without",
    "wil",
    "glo",
    "cla",
    "arou",
    "basic",
    "one",
    "for",
    "has",
    "be",
    "to",
    "on",
    "in",
    "so",
    "at",
    "by",
    "which",
    "where",
    "making",
    "other",
    "search",
    "these",
    "years",
    "causing",
    "kicks",
    "known",
    "fields",
    "reach",
    "there",
    "like",
    "magma",
    "move",
    "devastating",
    "circulates",
    "through",
    "degrees",
    "fahrenheit",
    "places",
    "dark",
    "starlike",
    "silhouette",
    "groups",
    "apart",
    "fall",
    "thickest",
    "trees",
    "adapt",
    "anything",
    "avoid",
    "between",
    "blasts",
    "blends",
    "chain",
    "ensure",
    "exhaled",
    "figure",
    "flames",
    "feelers",
    "fluttering",
    "pillows",
    "both",
    "six",
    "some",
    "friendly",
    "getting",
    "grasslands",
    "horns",
    "living",
    "makeup",
    "minerals",
    "mornings",
    "moving",
    "pathetic",
    "powerful",
    "remove",
    "rocks",
    "scent",
    "shower",
    "since",
    "speed",
    "stretch",
    "tails",
    "touching",
    "turning",
    "until",
    "variety",
    "although",
    "earning",
    "reverberates",
    "nests",
    "control",
    "strikes",
    "bones",
    "forces",
    "medium",
    "pectoral",
    "predicting",
    "regardless",
    "dance",
    "enemy",
    "hairs",
    "nothing",
    "peaks",
    "sneaky",
    "tormenting",
    "turned",
    "walls",
    "watching",
    "within",
    "about",
    "absorbing",
    "ancient",
    "angry",
    "allies",
    "allowing",
    "balloons",
    "beautiful",
    "bloom",
    "boosting",
    "bottom",
    "brain",
    "brass",
    "brightly",
    "cheeks",
    "chasing",
    "cloth",
    "competes",
    "have",
    "split",
    "vile",
    "sludge",
    "volts",
    "higher",
    "malice",
    "blows",
    "cheek",
    "chops",
    "conquer",
    "contains",
    "attacks",
    "disappears",
    "discharge",
    "dopey",
    "dreams",
    "aside",
    "actual",
    "continuous",
    "draw",
    "people",
    "long",
    "time",
    "after",
    "ago",
    "thought",
    "feared",
    "reaper",
    "identifiable",
    "eerie",
    "howls",
    "among",
    "hidden",
    "quills",
];

fn flavour_words() -> &'static HashSet<&'static str> {
    static WORDS: OnceLock<HashSet<&'static str>> = OnceLock::new();
    WORDS.get_or_init(|| STOP_WORDS.iter().chain(FLAVOUR_WORDS).copied().collect())
}

fn flavour_suffix_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(concat!(
            r"(?:ing|ings|ed|edly|ly|tion|tions|ment|ments|ness|ful|ous|less|able|ible|ally|",
            r"ence|ance)$",
        ))
        .expect("flavour suffix regex compiles")
    })
}

/// `isEnglishFlavorToken` at `market/src/ocr-artists.js:127-136`, on a token already
/// run through [`fold_artist_key`]: a listed word, a word built like one, or the
/// plural of either.
fn is_flavour_word(key: &str) -> bool {
    if key.is_empty() {
        return true;
    }
    if flavour_words().contains(key) || flavour_suffix_re().is_match(key) {
        return true;
    }
    let Some(plural) = key.strip_suffix('s') else {
        return false;
    };
    key.len() >= 5 && is_flavour_word(plural)
}

/// The print languages a set code is followed by on a card: `DLR EN`, `SVI JP`.
const LANGUAGES: &[&str] = &["EN", "JP", "JA", "KO", "CN", "DE", "FR", "ES", "IT", "PT"];

/// The rarity marker a credit line ends with.
const PROMO: &str = "PROMO";

/// A token the card writes entirely in capitals, with the two to four letters a set code
/// has: `DLR`, `SVI`, `SMD`. A longer all-capital word is a name, not a code, and a word
/// with one lowercase letter in it is neither.
fn short_caps(word: &str) -> bool {
    let mut letters = 0usize;
    for letter in word.chars().filter(|letter| letter.is_ascii_alphabetic()) {
        if !letter.is_ascii_uppercase() {
            return false;
        }
        letters += 1;
    }
    (2..=4).contains(&letters)
}

/// Letters with a digit among them, the other shape of a set or rarity code: `SV4`.
fn has_digit(word: &str) -> bool {
    word.chars().any(|letter| letter.is_ascii_digit())
}

/// Whether the token at `index` ends the name and starts the set line. A stamp is decided
/// from its position and from what stands beside it, never from capital letters alone: the
/// card's own set code, the rarity marker `PROMO`, letters with a digit among them, a
/// language pair like `EN`, or a short all-capital code with a language, a digit or a bare
/// rarity letter after it. An artist written in capitals therefore survives the walk:
/// `Illus. KEN NISHIDA` is the book's `Ken Nishida`, and `Illus. YUKI TANAKA` keeps both
/// words. The first token of a credit is never a stamp.
fn is_set_stamp(words: &[&str], index: usize, set_code: &str) -> bool {
    let Some(word) = words.get(index) else {
        return false;
    };
    if index == 0 {
        return false;
    }
    if *word == PROMO {
        return true;
    }
    if is_run_code(word, set_code) {
        return true;
    }
    if !short_caps(word) {
        return false;
    }
    if has_digit(word) || LANGUAGES.contains(word) {
        return true;
    }
    let Some(next) = words.get(index + 1) else {
        return false;
    };
    has_digit(next) || LANGUAGES.contains(next) || is_rarity_letter(next)
}

/// The card's own set code, the one stamp the run can name rather than guess: `SVI` on a
/// card of that set. Codes are two to four characters, and only a token after the first
/// word ends a name.
fn is_run_code(word: &str, set_code: &str) -> bool {
    let shaped = (2..=4).contains(&set_code.chars().count());
    shaped && word.eq_ignore_ascii_case(set_code)
}

/// The bare rarity letter a set code is followed by on a card: `SMD A`, `SVI H`.
fn is_rarity_letter(word: &str) -> bool {
    let mut letters = word.chars();
    let Some(letter) = letters.next() else {
        return false;
    };
    letter.is_ascii_alphabetic() && letters.next().is_none()
}

/// The name part of a cleaned credit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Head {
    /// The credit's leading name tokens, in the spelling the OCR wrote.
    pub tokens: Vec<String>,
    /// `tokens` joined, or the whole credit when the walk kept nothing: the
    /// `unknown_name` note records this as its detail.
    pub text: String,
    /// False when the head is the card's own name or a sentence fragment. The rules
    /// that have to guess refuse such a head; the rule that reads a trusted name in the
    /// credit's leading words does not look at it, so a name the book holds is still
    /// written whatever the word in front of it looks like.
    pub is_name_shaped: bool,
}

/// The credit cut back to its name head. The walk keeps the credit's leading tokens
/// and stops at the first one that ends the name: a set stamp, the card's own name, or a
/// flavour or rules word. A single-letter token — the `H` of `Minahamu H PROMO` — is
/// skipped, not kept, and a full stop ends the head after the word it closes.
///
/// A flavour word is only a cut once the head holds two tokens, so the studio of
/// `5ban Graphics` survives. `card_name` and `set_code` are what belongs to this card, and
/// nothing else from the run: `Purrloin` is a Pokémon, so a credit that starts with a name
/// and continues with this card's own name is reading the card, not a second artist, and
/// `SVI` ends the name on a card of that set. A word that is some *other* card's name stays
/// part of the head, which is why the same credit is decided the same way whatever else the
/// run happens to be looking at.
pub fn credit_head(credit: &str, card_name: &str, set_code: &str) -> Head {
    let words: Vec<&str> = credit.split_whitespace().collect();
    let folded_card = fold_artist_key(card_name);
    let mut tokens: Vec<&str> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    for (index, word) in words.iter().copied().enumerate() {
        let key = fold_artist_key(word);
        if key.chars().count() < 2 {
            continue;
        }
        if !tokens.is_empty() && word.ends_with('.') {
            tokens.push(word.trim_end_matches('.'));
            keys.push(key);
            break;
        }
        let ends_the_name = is_set_stamp(&words, index, set_code) || key == folded_card;
        if !tokens.is_empty() && ends_the_name {
            break;
        }
        if tokens.len() >= 2 && is_flavour_word(&key) {
            break;
        }
        tokens.push(word);
        keys.push(key);
    }
    let text = if tokens.is_empty() {
        credit.trim().to_string()
    } else {
        tokens.join(" ")
    };
    Head {
        is_name_shaped: is_name_shaped(&keys, &text, &folded_card),
        tokens: tokens.into_iter().map(str::to_string).collect(),
        text,
    }
}

/// Whether a head reads as the name of a person: a studio is one whatever its words
/// are, a head that is only the card's own name is not, and neither is a head that opens
/// with a word of the rules text or is built entirely of such words. `keys` holds the head
/// tokens and `folded_card` the card's own name, both already run through
/// [`fold_artist_key`].
fn is_name_shaped(keys: &[String], joined: &str, folded_card: &str) -> bool {
    let Some(first) = keys.first() else {
        return false;
    };
    if studio_fix(joined).is_some() {
        return true;
    }
    if flavour_words().contains(first.as_str()) {
        return false;
    }
    let all_cards = keys.iter().all(|key| key == folded_card);
    let all_flavour = keys.iter().map(String::as_str).all(is_flavour_word);
    !all_cards && !all_flavour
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

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().copied().map(str::to_string).collect()
    }

    /// The credit is read from the line that carries it: the line under it is the
    /// card's own text, and only a capture that filled the window reads further.
    #[test]
    fn a_credit_ends_at_the_line_that_carries_it() {
        let tail = "z".repeat(64);
        let short = format!("Illus. Yuko Kanehira {tail}");
        let long = format!("Illus. Yuko Kanehira {}", "z".repeat(90));
        let short_line = format!("{short}\nSaitou");
        let long_line = format!("{long}\nSaitou");
        for (text, expected) in [
            (
                "Illus. Kanami Ogata\nit stores in the fruit on its head. It can easily go\nDLR EN",
                strings(&["Kanami Ogata"]),
            ),
            (
                "Hit Points 30\nIllus. Atsushi Furukawa\nit spores from the ground and rests",
                strings(&["Atsushi Furukawa"]),
            ),
            ("Illus. Kanami\nOgata", strings(&["Kanami"])),
            (
                "Illus. Kouki Saitou\nIllus. Yuko Kanehira",
                strings(&["Kouki Saitou"]),
            ),
            (
                "Illus. Mayukou Maeda / Sachin Kanbara",
                strings(&["Mayukou Maeda", "Sachin Kanbara"]),
            ),
            (
                short_line.as_str(),
                strings(&[&format!("Yuko Kanehira {tail}")]),
            ),
        ] {
            let got = parse_ocr_artists(text);
            assert_eq!(got, expected, "credit read from {text:?}");
        }
        // A capture that used the whole window is cut at the window, not at the line.
        let cut = parse_ocr_artists(&long_line);
        assert_eq!(cut.len(), 1, "credit cut from {long:?}");
        assert_eq!(cut[0].chars().count(), CAPTURE_CHARS);
        assert!(!cut[0].contains("Saitou"), "credit {}", cut[0]);
    }
}
