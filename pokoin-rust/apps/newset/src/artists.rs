//! `pokoin-newset artists`: the OCR half of
//! `scripts/fill-missing-artists-from-ocr-io.js`, with the pokemontcg.io lookup
//! replaced by the rule the brief of change SP-C003 sets — a cleaned credit is
//! accepted when the artist book already trusts that name.
//!
//! Real OCR puts the set code on the line after the credit and the card's own text
//! under it, so a candidate reads `Kouki Saitou G PARD`, not `Kouki Saitou`. The
//! credit is therefore cut back to its name head ([`illus::credit_head`]) and matched
//! against the names the book agrees on [`Known`] by the rules of [`match_credit`],
//! and what is written is the KNOWN spelling, not the OCR text.
//!
//! The insert is the JS one: `artist` and `illustrator` both get the name,
//! `normalized_artist` gets the folded form, `source='ocr_illus'`,
//! `source_card_id` is the ct_id (not the public card id), `raw_metadata` carries the
//! credit that was read and how many tokens of it the match needed, and
//! `confidence`/`match_reason` say which rule wrote the row.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use serde_json::Value;
use sqlx::Row;

use crate::db::Db;
use crate::illus;
use crate::notes::{self, Note};

/// How many rows NOT written by this pipeline a name needs before the tool trusts
/// it: `marketplace_blueprint_artists` rows whose `source` is neither `ocr_illus`
/// (this tool's own output) nor `same_artwork` (CLIP copying a neighbour), so the
/// vote comes from a real credit — CardTrader, OCR of a western scan, pkmncards.
pub const ACCEPT_VOTES: i64 = 3;
/// A one-token prefix — `PLANETA`, `Kouki` — is a whole word of nothing else, so an
/// exact match on it needs many more votes than the rules that look the token up in
/// a longer known name.
pub const SOLO_VOTES: i64 = 10;
/// How many leading tokens of a credit a match may consume at most: a name is
/// two or three words, and the fourth is where set codes live.
pub const CREDIT_TOKENS: usize = 4;
/// Rows per transaction, as the JS script chunked them.
pub const CHUNK: usize = 400;
/// `fill-missing-artists-from-ocr-io.js` wrote `0.9` for every OCR fill.
pub const CONFIDENCE: &str = "0.9";
/// The confidence of a match that needed a rule short of an exact one: low enough to
/// land in the review queue that reads `confidence < 0.92`.
pub const CONFIDENCE_NEAR: &str = "0.85";
pub const SOURCE: &str = "ocr_illus";
/// The shortest a folded credit may be for a near rule to read it at all: below this, a
/// prefix of a book key is a word of its own, not a name with letters missing. A folded key
/// is ASCII letters, so its byte length is its letter count.
pub const NEAR_KEY_LETTERS: usize = 8;
/// The shortest a single word of a credit may be to tolerate an edited letter at all;
/// shorter, the word has to fold-equal the book's word in that position.
pub const WORD_NEAR_LETTERS: usize = 5;
/// A word this long tolerates two edited letters rather than one.
pub const WORD_NEAR_LONG_LETTERS: usize = 9;
/// The fewest letters a one-token credit needs before it may be read as the given
/// name of a longer known artist.
pub const UNIQUE_TOKEN_LETTERS: usize = 5;
/// `scripts/fill-missing-artists-from-ocr-io.js:227-231`: the SQL function that
/// denormalizes the artist book onto the card rows. Called once after `--apply`
/// wrote something, never when nothing was written.
pub const REFRESH_FN: &str = "refresh_marketplace_artist_card_counts()";

#[derive(Clone, Debug, Default)]
pub struct OcrText {
    pub text: String,
    pub ok: bool,
}

/// One `ct_id` record as `scripts/western-gpu-ocr.py` writes it. `crop` is read
/// and ignored: a `footer` strip is a normal record here, and the retry pass
/// concatenates the previous text into it, so the longer record is the better
/// one either way.
pub fn jsonl_records(path: &Path) -> Result<Vec<(i64, OcrText)>, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    Ok(jsonl_text(&raw))
}

/// One record per line. A blank or broken line is skipped rather than fatal: an
/// OCR run that died mid-file still contributes every row it flushed.
pub fn jsonl_text(raw: &str) -> Vec<(i64, OcrText)> {
    let mut records = Vec::new();
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(ct_id) = value.get("ct_id").and_then(as_i64) else {
            continue;
        };
        records.push((
            ct_id,
            OcrText {
                text: value
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                ok: value.get("ok").and_then(Value::as_bool).unwrap_or(false),
            },
        ));
    }
    records
}

/// `Number(row.ct_id)` in the JS reader: a quoted number is still a number.
fn as_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| {
            number
                .as_f64()
                .filter(|value| value.fract() == 0.0)
                .map(|value| value as i64)
        }),
        Value::String(text) => text.trim().parse::<i64>().ok(),
        _ => None,
    }
}

/// Merge one record: `ok` beats not-ok, then the richer text wins, and a tie
/// goes to the newer record (the JS script kept the older one on an exact tie).
pub fn merge(map: &mut HashMap<i64, OcrText>, ct_id: i64, record: OcrText) {
    match map.get(&ct_id) {
        None => {
            map.insert(ct_id, record);
        }
        Some(prev) => {
            let better = (record.ok && !prev.ok)
                || (record.ok == prev.ok
                    && record.text.chars().count() >= prev.text.chars().count());
            if better {
                map.insert(ct_id, record);
            }
        }
    }
}

/// Which rule accepted a credit. Every written row carries the rule's
/// `match_reason`, so a name assigned by a relaxed rule can be listed, reviewed and
/// reverted without touching the exact matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// A leading token prefix of the credit, or its whole name head, folds to a
    /// known key the book trusts.
    Exact,
    /// The head is one word the book trusts at [`ACCEPT_VOTES`] votes — below the
    /// [`SOLO_VOTES`] an exact match on a single word needs, so the word is a guessed
    /// name — and no longer known name starts with it.
    Solo,
    /// The head is two words written family name first, and the reversed pair is a
    /// known key.
    Flip,
    /// The head is one word that is the given name of exactly one known artist.
    UniqueToken,
    /// The head is a truncation of, or one misspelled word away from, exactly one known
    /// name.
    Near,
}

impl Rule {
    /// The `match_reason` column: the rule that fired, as the artist book has always
    /// spelled it.
    pub fn match_reason(self) -> &'static str {
        match self {
            Self::Exact => "ocr_illus_3plus",
            Self::Solo => "ocr_illus_solo3",
            Self::Flip => "ocr_illus_flip",
            Self::UniqueToken => "ocr_illus_uniquetoken",
            Self::Near => "ocr_illus_near",
        }
    }

    /// The `confidence` column. An exact match on the whole word is the only rule that
    /// reads the book straight; every rule below `SOLO_VOTES`, a reversed order, a
    /// truncated given name or a near miss is a guess, and is written low enough to land
    /// in the review queue.
    pub fn confidence(self) -> &'static str {
        match self {
            Self::Exact => CONFIDENCE,
            Self::Solo | Self::Flip | Self::UniqueToken | Self::Near => CONFIDENCE_NEAR,
        }
    }
}

/// What a rule found in the book.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// The spelling from the artist book, never the OCR spelling.
    pub artist: String,
    /// How many leading tokens of the credit the match read.
    pub tokens: usize,
    pub rule: Rule,
}

/// An accepted card: the name to write plus the credit it was read from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Accepted {
    /// The spelling from the artist book, never the OCR text.
    pub artist: String,
    /// The whole cleaned candidate, for `raw_metadata.ocr_credit`.
    pub credit: String,
    /// How many leading tokens of that credit the match consumed.
    pub tokens: usize,
    /// The rule that wrote the row.
    pub rule: Rule,
}

/// What the artist step decided for one card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Accept(Accepted),
    Note {
        reason: &'static str,
        detail: String,
    },
}

/// The names the artist book already agrees on, keyed by `foldArtistKey`
/// (`market/src/ocr-artists.js:232-239`, ported as [`illus::fold_artist_key`]).
///
/// One key holds the TOTAL votes of every spelling that folds to it — `Kouki
/// Saitou` twice and `Kouki  Saitou` twice is one known name with four votes, not
/// two unknown ones — and the display form is the most frequent spelling, the
/// shorter one on a tie. The vote count decides whether a name is trusted at all.
/// The keys are also indexed by the first token of their display spelling, which is
/// how a credit that gives only `Kouki` can tell a one-word artist from the given
/// name of a longer one.
#[derive(Clone, Debug, Default)]
pub struct Known {
    by_key: HashMap<String, KnownName>,
    by_first: HashMap<String, BTreeSet<String>>,
}

/// Votes for one folded key: the total, the spelling they came mostly from, and
/// whether that spelling is more than one word.
#[derive(Clone, Debug, Default)]
struct KnownName {
    display: String,
    votes: i64,
    top: i64,
    multi: bool,
}

impl Known {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.by_key.len()
    }

    /// The book is allowed to be empty — a fresh test schema has no votes at all
    /// — and an empty book means every credit is `unknown_name`.
    pub fn is_empty(&self) -> bool {
        self.by_key.is_empty()
    }

    /// Add one spelling and its vote count. A name that folds to nothing (a bare
    /// collector number) is not a name and is not recorded.
    pub fn record(&mut self, display: &str, votes: i64) {
        let display = display.trim();
        let key = illus::fold_artist_key(display);
        if key.is_empty() || display.is_empty() || votes <= 0 {
            return;
        }
        let words: Vec<&str> = display.split_whitespace().collect();
        let first = words
            .first()
            .map(|word| illus::fold_artist_key(word))
            .unwrap_or_default();
        let multi = words.len() > 1;
        if !first.is_empty() {
            self.by_first
                .entry(first.clone())
                .or_default()
                .insert(key.clone());
        }
        let entry = self.by_key.entry(key).or_default();
        entry.votes += votes;
        if votes > entry.top
            || (votes == entry.top && display.chars().count() < entry.display.chars().count())
        {
            entry.display = display.to_string();
            entry.top = votes;
            entry.multi = multi;
        }
    }

    /// The trusted names whose display spelling begins with this folded token. A
    /// credit that stops at that token either belongs to one of them or to none.
    fn trusted_from(&self, first: &str) -> Vec<&KnownName> {
        let Some(keys) = self.by_first.get(first) else {
            return Vec::new();
        };
        keys.iter()
            .filter_map(|key| self.by_key.get(key))
            .filter(|name| name.votes >= ACCEPT_VOTES)
            .collect()
    }

    /// Whether a trusted name other than `except` writes this folded word as one of its
    /// own. This walks the book, and it is asked only about a word already found to be one
    /// edit from a candidate name, which is the rare case.
    fn holds_word(&self, word: &str, except: &str) -> bool {
        self.by_key.iter().any(|(_, name)| {
            name.votes >= ACCEPT_VOTES
                && name.display != except
                && name
                    .display
                    .split_whitespace()
                    .any(|part| illus::fold_artist_key(part) == word)
        })
    }

    /// Total votes behind the key this name folds to.
    pub fn votes(&self, display: &str) -> Option<i64> {
        self.by_key
            .get(&illus::fold_artist_key(display))
            .map(|name| name.votes)
    }

    /// The book's name for a folded key, once its total votes reach `need`.
    fn trusted(&self, key: &str, need: i64) -> Option<&KnownName> {
        self.by_key.get(key).filter(|name| name.votes >= need)
    }
}

/// The rules that read a credit against the book, in the order they are tried.
///
/// 1. an exact leading token prefix of the credit — the rule the tool has always had, the
///    reason the real sample `Kouki Saitou G PARD` still lands (the 2-token prefix is the
///    artist, so the trailing set code costs nothing), and the one rule
///    [`illus::Head::is_name_shaped`] has no say over: a credit whose leading words are a
///    trusted name is that name whatever the word in front looks like, so
///    `Illus. May Nakamura` is `May Nakamura` even though `May` is a word of the rules text;
/// 2. [`Rule::Solo`], a one-word head the book trusts at three votes;
/// 3. an exact match on the whole name head, once the text after the name is cut;
/// 4. [`Rule::Flip`], a two-word head written family name first;
/// 5. [`Rule::UniqueToken`], a one-word head that is the given name of exactly one
///    known artist;
/// 6. [`Rule::Near`], a head that truncates to, or is one misspelled word away from,
///    exactly one known name.
///
/// Rules 2 to 6 read the cut head, and a head that is not shaped like a name — the card's
/// own name, a sentence fragment — is tried against none of them. Where two different known
/// names are candidates under a relaxed rule, nothing is assigned: the credit is ambiguous,
/// and the note is what a person reads.
pub fn match_credit(credit: &str, head: &illus::Head, known: &Known) -> Option<Match> {
    let credit_words: Vec<&str> = credit.split_whitespace().collect();
    if let Some((artist, tokens)) = exact_prefix(&credit_words, known) {
        return Some(Match {
            artist,
            tokens,
            rule: Rule::Exact,
        });
    }
    if !head.is_name_shaped {
        return None;
    }
    let head_words: Vec<&str> = head.tokens.iter().map(String::as_str).collect();
    if let Some(artist) = solo_name(&head_words, known) {
        return Some(Match {
            artist,
            tokens: 1,
            rule: Rule::Solo,
        });
    }
    if let Some((artist, tokens)) = exact_prefix(&head_words, known) {
        return Some(Match {
            artist,
            tokens,
            rule: Rule::Exact,
        });
    }
    if let Some(artist) = flipped(&head_words, known) {
        return Some(Match {
            artist,
            tokens: 2,
            rule: Rule::Flip,
        });
    }
    if let Some(artist) = unique_owner(&head_words, known) {
        return Some(Match {
            artist,
            tokens: 1,
            rule: Rule::UniqueToken,
        });
    }
    near_head(&head_words, known)
}

/// `credit` names a known artist when one of its leading token prefixes — the longest
/// first, at most [`CREDIT_TOKENS`] tokens — folds to a known key whose total votes
/// reach [`ACCEPT_VOTES`]; a single-token prefix folds to a word that has to be a name
/// on its own, so it needs [`SOLO_VOTES`].
fn exact_prefix(tokens: &[&str], known: &Known) -> Option<(String, usize)> {
    let take = tokens.len().min(CREDIT_TOKENS);
    for count in (1..=take).rev() {
        let key = illus::fold_artist_key(&tokens[..count].join(" "));
        if key.is_empty() {
            continue;
        }
        let need = if count == 1 { SOLO_VOTES } else { ACCEPT_VOTES };
        if let Some(name) = known.trusted(&key, need) {
            return Some((name.display.clone(), count));
        }
    }
    None
}

/// A one-word head the book trusts at three votes, refused when a longer known name
/// starts with the same word: then the credit has named nobody in particular.
fn solo_name(head: &[&str], known: &Known) -> Option<String> {
    let [first] = head else {
        return None;
    };
    let key = illus::fold_artist_key(first);
    let Some(name) = known.trusted(&key, ACCEPT_VOTES) else {
        return None;
    };
    if known.trusted_from(&key).iter().any(|owner| owner.multi) {
        return None;
    }
    Some(name.display.clone())
}

/// A two-word head written family name first, accepted when the forward order missed
/// and the reversed pair is a known name. The book's spelling is what is written, so
/// the artist desk does not split.
fn flipped(head: &[&str], known: &Known) -> Option<String> {
    let [given, family] = head else {
        return None;
    };
    let key = illus::fold_artist_key(&format!("{family} {given}"));
    let Some(name) = known.trusted(&key, ACCEPT_VOTES) else {
        return None;
    };
    Some(name.display.clone())
}

/// A one-word head that is the given name of exactly one known artist, so the credit
/// is that name with its family cut off. `market/src/ocr-artists.js:359-372`, with the
/// length floor of `:360` and this tool's own vote bar.
fn unique_owner(head: &[&str], known: &Known) -> Option<String> {
    let [first] = head else {
        return None;
    };
    let key = illus::fold_artist_key(first);
    if key.chars().count() < UNIQUE_TOKEN_LETTERS {
        return None;
    }
    let owners = known.trusted_from(&key);
    let [only] = owners.as_slice() else {
        return None;
    };
    Some(only.display.clone())
}

/// A head that truncates to, or is one misspelled word away from, exactly one known name.
/// The head's prefixes of two tokens or more are tried, the longest first, and a one-token
/// head is never fuzzied: one word a letter off is a different person as often as it is the
/// same one. Both ways of being nearly right share one pool, because a credit that truncates
/// to one name and misspells towards another has named nobody.
fn near_head(head: &[&str], known: &Known) -> Option<Match> {
    let take = head.len().min(CREDIT_TOKENS);
    for count in (2..=take).rev() {
        let words = &head[..count];
        let fold = illus::fold_artist_key(&words.join(" "));
        if fold.len() < NEAR_KEY_LETTERS {
            continue;
        }
        let mut pool = cut_names(&fold, known);
        for name in close_names(words, known) {
            // One key carries one display spelling, so two candidates that print the same
            // word are one name counted twice, not two names.
            if !pool.iter().any(|seen| seen.display == name.display) {
                pool.push(name);
            }
        }
        if pool.len() > 1 {
            return None;
        }
        let Some(only) = pool.first().copied() else {
            continue;
        };
        if names_somebody_else(words, only, known) {
            return None;
        }
        return Some(near_match(only, count));
    }
    None
}

/// The trusted names `fold` truncates: a key longer than the head that begins with it.
fn cut_names<'a>(fold: &str, known: &'a Known) -> Vec<&'a KnownName> {
    known
        .by_key
        .iter()
        .filter(|(_, name)| name.votes >= ACCEPT_VOTES)
        .filter(|(key, _)| key.len() > fold.len() && key.starts_with(fold))
        .map(|(_, name)| name)
        .collect()
}

/// The trusted names one word of the credit is a misspelling of.
fn close_names<'a>(words: &[&str], known: &'a Known) -> Vec<&'a KnownName> {
    known
        .by_key
        .iter()
        .filter(|(_, name)| name.votes >= ACCEPT_VOTES)
        .filter(|(_, name)| one_word_away(words, name))
        .map(|(_, name)| name)
        .collect()
}

/// Whether a credit is one word away from a known name. The words are compared in position,
/// so a name written with a different number of words is not this credit's; every word but
/// one has to fold-equal the book's word in that position, and the one that does not has to
/// sit inside that word's edit radius. A name equal in every word is the exact rules'
/// business, not this one's.
fn one_word_away(words: &[&str], name: &KnownName) -> bool {
    let book = word_keys(&name.display);
    if book.len() != words.len() {
        return false;
    }
    let mut wrong = 0usize;
    for (index, word) in words.iter().enumerate() {
        let key = illus::fold_artist_key(word);
        if key == book[index] {
            continue;
        }
        wrong += 1;
        if wrong > 1 || !word_within_edits(&key, &book[index]) {
            return false;
        }
    }
    wrong == 1
}

/// The refusal that is not about this name at all: a word of the credit that the book's name
/// does not have in that position, and that some other trusted name writes as a whole word,
/// means the credit named that other person rather than misspelling this one. `Ken Saito` is
/// one letter from `Ken Saitou` until the book also holds somebody else's `Saito`.
fn names_somebody_else(words: &[&str], name: &KnownName, known: &Known) -> bool {
    let book = word_keys(&name.display);
    words.iter().enumerate().any(|(index, word)| {
        let key = illus::fold_artist_key(word);
        book.get(index) != Some(&key) && known.holds_word(&key, &name.display)
    })
}

/// A name as the folded words it is written with.
fn word_keys(display: &str) -> Vec<String> {
    display
        .split_whitespace()
        .map(illus::fold_artist_key)
        .collect()
}

fn near_match(name: &KnownName, tokens: usize) -> Match {
    Match {
        artist: name.display.clone(),
        tokens,
        rule: Rule::Near,
    }
}

/// How far one word of a credit may be from the book's word in that position: none below
/// [`WORD_NEAR_LETTERS`] letters, one up to [`WORD_NEAR_LONG_LETTERS`], two beyond it. The
/// longer of the two spellings sets the budget, because a dropped letter is the commonest
/// misspelling. `market/src/ocr-artists.js:277-285` is the shape of the radius; the bar is
/// lower than that one, because a wrong name here is copied over the artwork group and
/// becomes an artist album on the desk.
fn word_within_edits(credit: &str, book: &str) -> bool {
    let longest = credit.len().max(book.len());
    let short = usize::from(longest >= WORD_NEAR_LETTERS);
    let allowed = short + usize::from(longest >= WORD_NEAR_LONG_LETTERS);
    if credit.len().abs_diff(book.len()) > allowed {
        return false;
    }
    key_distance(credit.as_bytes(), book.as_bytes()) <= allowed
}

/// The Levenshtein distance of two folded keys, ported from
/// `market/src/ocr-artists.js:258-275`: insertions, deletions and substitutions.
fn key_distance(left: &[u8], right: &[u8]) -> usize {
    let mut previous: Vec<usize> = (0..=right.len()).collect();
    let mut current = vec![0usize; right.len() + 1];
    for (row, letter) in left.iter().enumerate() {
        current[0] = row + 1;
        for (column, other) in right.iter().enumerate() {
            let kept = previous[column] + usize::from(letter != other);
            current[column + 1] = kept.min(previous[column + 1] + 1).min(current[column] + 1);
        }
        previous.clone_from(&current);
    }
    previous[right.len()]
}

/// The decision for one card, as a pure function of its OCR text, whether a picture is
/// stored, the names the artist book agrees on, and what belongs to this card: its own name
/// and its own set code. Nothing that belongs to the rest of the run reaches in, so the same
/// credit on the same card is decided the same way alone and inside a batch.
///
/// Text wins over the picture: a card that has usable OCR but no stored picture
/// now still gets its artist, and `no_picture` is left for the cards that can
/// never be read at all. An `unknown_name` note records the credit's name head, which
/// is the part a person has to look up.
pub fn decide(
    record: Option<&OcrText>,
    has_picture: bool,
    known: &Known,
    card_name: &str,
    set_code: &str,
) -> Outcome {
    let text = record.map(|record| record.text.trim()).unwrap_or("");
    if !text.is_empty() {
        let names = illus::parse_ocr_artists(text);
        let mut head: Option<String> = None;
        for name in &names {
            let credit_head = illus::credit_head(name, card_name, set_code);
            if head.is_none() {
                head = Some(credit_head.text.clone());
            }
            if let Some(found) = match_credit(name, &credit_head, known) {
                return Outcome::Accept(Accepted {
                    artist: found.artist,
                    credit: name.clone(),
                    tokens: found.tokens,
                    rule: found.rule,
                });
            }
        }
        if names.is_empty() {
            // No credit token, or one whose every part cleaned away: the JS
            // script counted both as `ocrNoIllus`.
            return Outcome::Note {
                reason: notes::REASON_NO_ILLUS_LINE,
                detail: notes::detail(text),
            };
        }
        return Outcome::Note {
            reason: notes::REASON_UNKNOWN_NAME,
            detail: notes::detail(&head.unwrap_or_default()),
        };
    }
    if has_picture {
        return Outcome::Note {
            reason: notes::REASON_NO_OCR,
            detail: if record.is_some() {
                "empty text".to_string()
            } else {
                "no record".to_string()
            },
        };
    }
    Outcome::Note {
        reason: notes::REASON_NO_PICTURE,
        detail: String::new(),
    }
}

/// `merged` names for the tests: the credits a card offered, as one line.
pub fn offered_names(record: Option<&OcrText>) -> Vec<String> {
    let text = record.map(|record| record.text.as_str()).unwrap_or("");
    illus::parse_ocr_artists(text)
}

#[derive(Debug, Default)]
pub struct Plan {
    pub candidates: usize,
    pub accepted: Vec<(i64, Accepted)>,
    pub notes: Vec<Note>,
    pub by_reason: BTreeMap<&'static str, usize>,
    pub stale_notes: i64,
}

impl Plan {
    /// The rows `--apply` would put in the database, one line each: an insert,
    /// a note, or a note that the next run removes. Lines rather than prints, so a
    /// caller that keeps a log of its own can file the same text it shows the terminal.
    pub fn would_write_lines(&self) -> Vec<String> {
        let mut lines = Vec::with_capacity(self.accepted.len() + self.notes.len() + 1);
        for (ct_id, hit) in &self.accepted {
            lines.push(format!(
                "would insert {ct_id} artist={} tokens={} reason={} credit={}",
                hit.artist,
                hit.tokens,
                hit.rule.match_reason(),
                hit.credit
            ));
        }
        for note in &self.notes {
            lines.push(format!(
                "would note {} {}/{} {}",
                note.blueprint_id, note.facet, note.reason, note.detail
            ));
        }
        if self.stale_notes > 0 {
            lines.push(format!("would clear {} artist notes", self.stale_notes));
        }
        lines
    }

    pub fn print_would_write(&self) {
        for line in self.would_write_lines() {
            println!("{line}");
        }
    }

    pub fn summary(&self, apply: bool) -> String {
        let mut keys = vec![
            format!("candidates={}", self.candidates),
            format!("accepted={}", self.accepted.len()),
            format!("noted={}", self.notes.len()),
            format!("stale_notes={}", self.stale_notes),
        ];
        for (reason, count) in &self.by_reason {
            keys.push(format!("note_{reason}={count}"));
        }
        keys.push(format!("apply={apply}"));
        keys.join(" ")
    }
}

/// The names the artist book agrees on, with the display spelling of each. Only
/// rows this tool did not write count as a vote: `ocr_illus` is this command's own
/// output and `same_artwork` is CLIP copying a neighbour, so including them would
/// let one credit confirm itself and reach three votes on its own printings.
///
/// No threshold is applied here: the votes of every spelling that folds to the
/// same key are summed in [`Known`], and three rows split across two spellings is
/// still a name the book agrees on.
pub async fn known_names(db: &mut Db) -> Result<Known, String> {
    let sql = format!(
        r#"select coalesce(nullif(a.artist, ''), nullif(a.illustrator, '')) as display,
                  count(*) as votes
             from {} a
            where a.source is null or a.source not in ('{SOURCE}', 'same_artwork')
            group by 1
            order by 2 desc, 1"#,
        db.t("marketplace_blueprint_artists")
    );
    let rows = sqlx::query(&sql)
        .fetch_all(&mut db.conn)
        .await
        .map_err(|error| db.why("the artist name vote failed", error))?;
    let mut known = Known::new();
    for row in rows {
        let display: String = row.try_get("display").unwrap_or_default();
        let votes: i64 = row.try_get("votes").unwrap_or(0);
        known.record(&display, votes);
    }
    Ok(known)
}

/// Singles with no artist row. A row whose artist is empty is NOT a candidate:
/// this tool never updates an existing row, so it would note a card it can never
/// fill. Those rows belong to the hand-run scripts.
async fn candidates(
    db: &mut Db,
    sets: &[String],
    limit: Option<i64>,
) -> Result<Vec<crate::worklist::Candidate>, String> {
    let set_filter = if sets.is_empty() {
        String::new()
    } else {
        "and c.set_name = any($1::text[])".to_string()
    };
    let sql = format!(
        r#"select c.ct_id,
                  coalesce(c.card_id, c.ct_id * 2) as card_id,
                  coalesce(nullif(c.name, ''), nullif(b.name, ''), '') as name,
                  coalesce(c.set_name, '') as set_name,
                  coalesce(nullif(c.card_number, ''), '') as num,
                  0 as expansion_id,
                  coalesce(e.code, '') as code,
                  coalesce(e.nationality, '') as nationality,
                  nullif(b.cdn_object_key, '') as object_key
             from {} c
             left join {} e on e.name = c.set_name
             left join {} b on b.id = c.ct_id
             left join {} a on a.blueprint_id = c.ct_id
            where c.ct_id is not null
              and a.blueprint_id is null
              and coalesce(nullif(c.item_kind, ''), 'single') = 'single'
              and coalesce(nullif(c.product_type, ''), 'card') = 'card'
              {set_filter}
            order by c.imported_at desc nulls last, c.ct_id"#,
        db.t("marketplace_cards"),
        db.t("pokoin_pokemon_expansions"),
        db.t("pokoin_pokemon_blueprints"),
        db.t("marketplace_blueprint_artists"),
    );
    let mut query = sqlx::query(&sql);
    if !sets.is_empty() {
        query = query.bind(sets);
    }
    let rows = query
        .fetch_all(&mut db.conn)
        .await
        .map_err(|error| db.why("the artist candidate list failed", error))?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(crate::worklist::Candidate {
            ct_id: row
                .try_get::<i64, _>("ct_id")
                .map_err(|error| db.why("ct_id", error))?,
            card_id: row.try_get::<i64, _>("card_id").unwrap_or_default(),
            name: row.try_get("name").unwrap_or_default(),
            set_name: row.try_get("set_name").unwrap_or_default(),
            num: row.try_get("num").unwrap_or_default(),
            expansion_id: 0,
            code: row.try_get("code").unwrap_or_default(),
            nationality: row.try_get("nationality").unwrap_or_default(),
            object_key: row.try_get("object_key").unwrap_or(None),
        });
    }
    if let Some(n) = limit {
        out.truncate(n as usize);
    }
    Ok(out)
}

/// OCR rows stored by `scripts/import-marketplace-card-ocr.py`, for the
/// candidates only: the whole book is 100k rows of text and there is no reason
/// to read the ones nobody asked about.
pub async fn table_texts(
    db: &mut Db,
    ct_ids: &[i64],
    map: &mut HashMap<i64, OcrText>,
) -> Result<usize, String> {
    let table = db.t("marketplace_card_ocr");
    let sql = format!(
        "select leftover_id as ct_id, coalesce(text, '') as text, coalesce(ok, false) as ok \
           from {table} where leftover_id = any($1::bigint[])"
    );
    let mut read = 0usize;
    for chunk in ct_ids.chunks(2000) {
        let rows = sqlx::query(&sql)
            .bind(chunk)
            .fetch_all(&mut db.conn)
            .await
            .map_err(|error| db.why("the OCR table read failed", error))?;
        for row in rows {
            let Ok(ct_id) = row.try_get::<i64, _>("ct_id") else {
                continue;
            };
            merge(
                map,
                ct_id,
                OcrText {
                    text: row.try_get("text").unwrap_or_default(),
                    ok: row.try_get("ok").unwrap_or(false),
                },
            );
            read += 1;
        }
    }
    Ok(read)
}

/// The candidates a call is allowed to decide on. `only` names the ct_ids the
/// caller actually read: a card that is artist-less but is not in that list has no
/// OCR record behind it, and deciding on it would write a `no_ocr` note about a
/// card this run never looked at. `None` is every candidate of the sets, which is
/// what the standalone `artists` subcommand plans over.
pub fn keep_only(
    rows: Vec<crate::worklist::Candidate>,
    only: Option<&[i64]>,
) -> Vec<crate::worklist::Candidate> {
    let Some(ids) = only else {
        return rows;
    };
    let allowed: BTreeSet<i64> = ids.iter().copied().collect();
    rows.into_iter()
        .filter(|card| allowed.contains(&card.ct_id))
        .collect()
}

/// One decision per candidate row, from the OCR text the caller actually read: an
/// accept when the credit names someone the book agrees on, a note otherwise. A row
/// that is not in `rows` cannot be decided on at all, which is why the nightly hands
/// [`keep_only`] its own list before calling this.
///
/// Each card is decided against its own name, its own set code and nothing else from the
/// batch: a credit is cut where this card's name or code starts, and another card's name in
/// the same run is not allowed to change what this one reads.
pub fn decide_all(
    rows: Vec<crate::worklist::Candidate>,
    texts: &HashMap<i64, OcrText>,
    known: &Known,
) -> Plan {
    let mut out = Plan {
        candidates: rows.len(),
        ..Plan::default()
    };
    for card in rows {
        let record = texts.get(&card.ct_id);
        let outcome = decide(
            record,
            card.object_key.is_some(),
            known,
            &card.name,
            &card.code,
        );
        match outcome {
            Outcome::Accept(hit) => out.accepted.push((card.ct_id, hit)),
            Outcome::Note { reason, detail } => {
                *out.by_reason.entry(reason).or_insert(0) += 1;
                out.notes.push(Note {
                    blueprint_id: card.ct_id,
                    facet: notes::FACET_ARTIST,
                    reason,
                    detail,
                });
            }
        }
    }
    out
}

pub async fn plan(
    db: &mut Db,
    texts: &mut HashMap<i64, OcrText>,
    sets: &[String],
    only: Option<&[i64]>,
    limit: Option<i64>,
    from_table: bool,
) -> Result<Plan, String> {
    let known = known_names(db).await?;
    let rows = keep_only(candidates(db, sets, limit).await?, only);
    if from_table {
        let ids: Vec<i64> = rows.iter().map(|card| card.ct_id).collect();
        table_texts(db, &ids, texts).await?;
    }
    let mut out = decide_all(rows, texts, &known);
    if db.notes_exist {
        out.stale_notes = notes::count_stale_artist(
            db,
            &db.t(crate::db::NOTES_TABLE),
            &db.t("marketplace_blueprint_artists"),
        )
        .await?;
    }
    Ok(out)
}

/// The credit that produced a match, how much of it the match needed, and which
/// program wrote the row.
pub fn raw_metadata(credit: &str, tokens: usize) -> Value {
    serde_json::json!({
        "ocr_credit": credit,
        "tokens_used": tokens,
        "source": "newset-rust",
    })
}

/// One artist row, exactly eleven columns and eleven values in the order
/// [`insert_sql`] lists them: the ct_id in both id columns, the same name in both
/// spelling columns, `source='ocr_illus'`, `source_card_id` the ct_id as text, no
/// source url, the rule's `confidence` and `match_reason` and the credit as
/// `raw_metadata`. `on conflict (blueprint_id) do nothing`, so an artist a human wrote
/// first is never overwritten. The two values that describe the rule are written into
/// the statement, so the row still carries four bind parameters.
pub fn insert_sql(table: &str, rule: Rule) -> String {
    let confidence = rule.confidence();
    let match_reason = rule.match_reason();
    format!(
        "insert into {table}
   (blueprint_id, ct_id, artist, illustrator, normalized_artist, source, source_card_id,
    source_url, confidence, match_reason, raw_metadata)
 values ($1, $1, $2, $2, $3, '{SOURCE}', cast($1 as text), '', cast({confidence} as numeric),
         '{match_reason}', $4::jsonb)
on conflict (blueprint_id) do nothing"
    )
}

/// What the writer said while it wrote. Every line goes to stdout, because the
/// standalone subcommand is read there, and the same lines are kept so a caller that
/// files a log can put down what actually happened rather than a summary of it.
#[derive(Debug, Default)]
pub struct Echo {
    lines: Vec<String>,
}

impl Echo {
    pub fn say(&mut self, line: impl Into<String>) {
        let line = line.into();
        println!("{line}");
        self.lines.push(line);
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }
}

/// The inserts, chunked like the JS script. Returns how many rows went in.
pub async fn apply(db: &mut Db, plan: &Plan, echo: &mut Echo) -> Result<usize, String> {
    let artists = db.t("marketplace_blueprint_artists");
    let notes_table = db.t(crate::db::NOTES_TABLE);
    let mut inserted = 0usize;
    for chunk in plan.accepted.chunks(CHUNK) {
        sqlx::query("begin")
            .execute(&mut db.conn)
            .await
            .map_err(|error| db.why("begin failed", error))?;
        let mut mine = 0usize;
        let mut failed: Option<String> = None;
        for (ct_id, hit) in chunk {
            let normalized = illus::normalized_artist_key(&hit.artist);
            let raw = raw_metadata(&hit.credit, hit.tokens);
            let sql = insert_sql(&artists, hit.rule);
            let result = sqlx::query(&sql)
                .bind(ct_id)
                .bind(&hit.artist)
                .bind(normalized)
                .bind(raw)
                .execute(&mut db.conn)
                .await;
            match result {
                Ok(written) => {
                    let went_in = written.rows_affected() == 1;
                    mine += usize::from(went_in);
                    if went_in {
                        echo.say(format!(
                            "newset artists: {ct_id} {} via {}",
                            hit.artist,
                            hit.rule.match_reason()
                        ));
                    }
                }
                Err(error) => {
                    failed = Some(db.why("the artist insert failed", error));
                    break;
                }
            }
        }
        if let Some(error) = failed {
            let _ = sqlx::query("rollback").execute(&mut db.conn).await;
            return Err(error);
        }
        sqlx::query("commit")
            .execute(&mut db.conn)
            .await
            .map_err(|error| db.why("commit failed", error))?;
        inserted += mine;
        echo.say(format!(
            "newset artists: inserted {inserted}/{}",
            plan.accepted.len()
        ));
    }
    let noted = notes::write(db, &notes_table, &plan.notes).await?;
    let cleared = notes::clear_stale_artist(db, &notes_table, &artists).await?;
    echo.say(format!(
        "newset artists: notes_written={noted} notes_cleared={cleared}"
    ));
    Ok(inserted)
}

/// `scripts/fill-missing-artists-from-ocr-io.js:227-231`: the card rows carry a
/// denormalized artist count and the JS script refreshed it after every write.
/// Called once, after the inserts, and only when something went in; no trigger is
/// disabled to make the refresh cheap. Returns 1 when the function ran, 0 when it
/// is not in this schema — the summary line's `refresh=` key.
pub async fn refresh_counts(db: &mut Db, inserted: usize, echo: &mut Echo) -> Result<u8, String> {
    if inserted == 0 {
        return Ok(0);
    }
    let call = format!("\"{}\".{REFRESH_FN}", db.schema.name());
    let exists: Option<String> = sqlx::query_scalar("select to_regprocedure($1::text)::text")
        .bind(&call)
        .fetch_optional(&mut db.conn)
        .await
        .map_err(|error| db.why("cannot look for the artist count refresh", error))?;
    if exists.is_none() {
        echo.say("artist counts: function absent, not refreshed");
        return Ok(0);
    }
    sqlx::query(&format!("select {call}"))
        .execute(&mut db.conn)
        .await
        .map_err(|error| db.why("the artist count refresh failed", error))?;
    echo.say("artist counts: refreshed");
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One row of a test table: a credit, the book it is read against, the name of the card
    /// it belongs to, and what the artist step owes for it.
    #[derive(Debug)]
    struct Row {
        text: &'static str,
        votes: &'static [(&'static str, i64)],
        card: &'static str,
        expected: Expected,
    }

    #[derive(Debug)]
    enum Expected {
        /// The artist, how many credit tokens the rule read, and which rule fired.
        Hit(&'static str, usize, Rule),
        /// The note reason and the detail it carries.
        Miss(&'static str, &'static str),
    }

    /// The book as `known_names` builds it: spellings and the votes behind them, so no
    /// test walks past the vote rule.
    fn book(rows: &[(&str, i64)]) -> Known {
        let mut known = Known::new();
        for (display, votes) in rows {
            known.record(display, *votes);
        }
        known
    }

    fn outcome(text: &str, rows: &[(&str, i64)], card: &str) -> Outcome {
        let record = OcrText {
            text: text.to_string(),
            ok: true,
        };
        decide(Some(&record), true, &book(rows), card, "")
    }

    fn check(rows: &[Row]) {
        for row in rows {
            let got = outcome(row.text, row.votes, row.card);
            match (&got, &row.expected) {
                (Outcome::Accept(hit), Expected::Hit(artist, tokens, rule)) => {
                    let want = (*artist, *tokens, *rule);
                    let got = (hit.artist.as_str(), hit.tokens, hit.rule);
                    assert_eq!(got, want, "credit {:?}", row.text);
                }
                (Outcome::Note { reason, detail }, Expected::Miss(want, want_detail)) => {
                    let got = (*reason, detail.as_str());
                    let want = (*want, *want_detail);
                    assert_eq!(got, want, "credit {:?}", row.text);
                }
                (got, want) => panic!("credit {:?}: got {got:?}, want {want:?}", row.text),
            }
        }
    }

    /// A credit is read from the line that carries it, and cut back to its name head:
    /// the text under a name is the card's own, not part of the name.
    #[test]
    fn the_credit_head_is_the_name_and_nothing_after_it() {
        for (credit, text, shaped) in [
            (
                "Kanami Ogata it stores in the fruit on its head",
                "Kanami Ogata",
                true,
            ),
            ("Kanami Ogata DLR EN", "Kanami Ogata", true),
            ("Nakano Satoshi SMD A", "Nakano Satoshi", true),
            ("Fuzichoco PROMO", "Fuzichoco", true),
            ("Minahamu H PROMO", "Minahamu", true),
            // A name written in capitals is a name: an all-capital token is only a stamp
            // when the credit marks it out, and two of them in a row are an artist.
            ("KEN NISHIDA", "KEN NISHIDA", true),
            ("YUKI TANAKA", "YUKI TANAKA", true),
            // A stamp beside a name written in capitals is still cut.
            ("KEN NISHIDA DLR EN", "KEN NISHIDA", true),
            ("YUKI TANAKA SMD A", "YUKI TANAKA", true),
            ("5ban Graphics Pok", "5ban Graphics", true),
            ("the Active Spot", "the Active Spot", false),
        ] {
            let head = illus::credit_head(credit, "", "");
            let got = (head.text.as_str(), head.is_name_shaped);
            assert_eq!(got, (text, shaped), "credit {credit:?}");
        }
        let head = illus::credit_head("Hachinana Purrloin eats its prey", "Purrloin", "");
        assert_eq!(head.text, "Hachinana");
        assert!(head.is_name_shaped, "card name as a person: {head:?}");
        // The other card of the run is not part of this one's credit: the same text on a
        // card that is not Purrloin keeps the word.
        let head = illus::credit_head("Hachinana Purrloin eats its prey", "Cinderace", "");
        assert_eq!(head.text, "Hachinana Purrloin");
        // The card's own set code is the one stamp the run can name rather than guess, so it
        // ends the name even with nothing written after it.
        let head = illus::credit_head("KEN NISHIDA SVI", "Mewtwo", "SVI");
        assert_eq!(head.text, "KEN NISHIDA");
        // The same token on a card of another set is a word of the name: it is this card's
        // code that ends it, not any three capital letters.
        let head = illus::credit_head("Yuki Tanaka SVI", "Mewtwo", "");
        assert_eq!(head.text, "Yuki Tanaka SVI");

        check(&[
            Row {
                text: "Illus. Nakano Satoshi SMD A\n",
                votes: &[],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Nakano Satoshi"),
            },
            Row {
                text: "Illus. Minahamu H PROMO\n",
                votes: &[],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Minahamu"),
            },
            Row {
                text: "Illus. 5ban Graphics Pok\n",
                votes: &[("5ban Graphics", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("5ban Graphics", 2, Rule::Exact),
            },
            Row {
                text: "Illus. Kanami Ogata it stores in the fruit on its head. It can easily go DLR EN\n",
                votes: &[],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Kanami Ogata"),
            },
            Row {
                text: "Illus. Ken Sugimori\n",
                votes: &[("Ken Sugimori", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Ken Sugimori", 2, Rule::Exact),
            },
        ]);
    }

    /// The rule that reads a trusted name in the credit's leading words runs before any
    /// rule that has to guess, so the shape of the words around the name is not its
    /// business: a name the book holds is written whatever the first word looks like.
    #[test]
    fn a_name_the_book_holds_wins_however_its_words_look() {
        check(&[
            // `May` is a word of the rules text, so the head it opens is refused by every
            // guessing rule — and the name in front of it needs no guessing.
            Row {
                text: "Illus. May Nakamura\n",
                votes: &[("May Nakamura", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("May Nakamura", 2, Rule::Exact),
            },
            // A given name that is also a word of the flavour text: the credit's first word
            // is the whole name here, so the one-word vote bar is what admits it.
            Row {
                text: "Illus. Chase\n",
                votes: &[("Chase", SOLO_VOTES)],
                card: "",
                expected: Expected::Hit("Chase", 1, Rule::Exact),
            },
            Row {
                text: "Illus. the Active Spot\n",
                votes: &[("the Active Spot", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("the Active Spot", 3, Rule::Exact),
            },
            // The refusal still stands where the credit does not name the book straight.
            // This head is the card's own name, so the rule that reads a short head as the
            // front of a longer name never runs.
            Row {
                text: "Illus. Purrloin Purrloin\n",
                votes: &[("Purrloin Things", ACCEPT_VOTES)],
                card: "Purrloin",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Purrloin"),
            },
        ]);
    }

    /// An artist printed in capitals is an artist. Capital letters are the shape of a set
    /// stamp and never the proof of one: only a token the credit marks out — a rarity
    /// marker, a code with a digit, a language pair beside a short code — ends the name.
    #[test]
    fn a_name_written_in_capitals_is_a_name() {
        check(&[
            Row {
                text: "Illus. KEN NISHIDA\n",
                votes: &[("Ken Nishida", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Ken Nishida", 2, Rule::Exact),
            },
            // The stamp beside the name is cut and the name is not.
            Row {
                text: "Illus. KEN NISHIDA DLR EN\n",
                votes: &[],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "KEN NISHIDA"),
            },
            // Two words in capitals are two words of name: a book that trusts the first one
            // alone is not allowed to claim the pair.
            Row {
                text: "Illus. YUKI TANAKA\n",
                votes: &[("Yuki", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "YUKI TANAKA"),
            },
        ]);
    }

    /// A one-word name the book trusts is the artist, as long as no longer known name
    /// starts with that word. At the bar a single word needs it is a name read straight;
    /// below that bar it is one the tool inferred, and it is written as such.
    #[test]
    fn a_one_word_name_the_book_trusts_is_accepted() {
        check(&[
            Row {
                text: "Illus. Fuzichoco PROMO\n",
                votes: &[("Fuzichoco", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Fuzichoco", 1, Rule::Solo),
            },
            Row {
                text: "Illus. Kouki PROMO\n",
                votes: &[("Kouki", ACCEPT_VOTES), ("Kouki Saitou", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Kouki"),
            },
            Row {
                text: "Illus. Fuzichoco\n",
                votes: &[("Fuzichoco", 9)],
                card: "",
                expected: Expected::Hit("Fuzichoco", 1, Rule::Solo),
            },
            // The same word at the bar a single word on its own needs is a name read
            // straight, so it keeps the exact confidence.
            Row {
                text: "Illus. Fuzichoco\n",
                votes: &[("Fuzichoco", SOLO_VOTES)],
                card: "",
                expected: Expected::Hit("Fuzichoco", 1, Rule::Exact),
            },
            Row {
                text: "Illus. tayu\n",
                votes: &[("tayu", 1)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "tayu"),
            },
            Row {
                text: "Illus. PLANETA SVI EN\n",
                votes: &[("PLANETA", 12)],
                card: "",
                expected: Expected::Hit("PLANETA", 1, Rule::Exact),
            },
            Row {
                text: "Illus. PLANETA SVI EN\n",
                votes: &[
                    ("PLANETA", ACCEPT_VOTES),
                    ("Planeta Wisteria", ACCEPT_VOTES),
                ],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "PLANETA"),
            },
            Row {
                text: "Illus. Kouki Saitou G PARD\n",
                votes: &[("Kouki Saitou", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Kouki Saitou", 2, Rule::Exact),
            },
        ]);
    }

    /// A credit that gives only a given name belongs to the artist the book holds with
    /// that name in front, when it holds exactly one.
    #[test]
    fn a_truncated_given_name_with_one_owner_is_accepted() {
        check(&[
            Row {
                text: "Illus. Kouki\n",
                votes: &[("Kouki Saitou", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Kouki Saitou", 1, Rule::UniqueToken),
            },
            Row {
                text: "Illus. Kouki\n",
                votes: &[
                    ("Kouki Saitou", ACCEPT_VOTES),
                    ("Kouki Yamada", ACCEPT_VOTES),
                ],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Kouki"),
            },
            Row {
                text: "Illus. Yukiko\n",
                votes: &[("Yukiko Baba", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Yukiko Baba", 1, Rule::UniqueToken),
            },
            Row {
                text: "Illus. Lee\n",
                votes: &[("Lee Something", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Lee"),
            },
            Row {
                text: "Illus. Kouki\n",
                votes: &[("Kouki Saitou", 2)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Kouki"),
            },
        ]);
    }

    /// A credit that truncates to, or has one misspelled word of, exactly one known name is
    /// that name. Two names in one pool — two truncations, two spellings, or one of each —
    /// is nobody, and so is a credit whose misspelled word is another artist's whole name.
    #[test]
    fn a_near_miss_of_a_known_name_is_accepted() {
        check(&[
            Row {
                text: "Illus. Ken Sugimo\n",
                votes: &[("Ken Sugimori", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Ken Sugimori", 2, Rule::Near),
            },
            Row {
                text: "Illus. Ken Sugimo\n",
                votes: &[
                    ("Ken Sugimori", ACCEPT_VOTES),
                    ("Ken Sugimoto", ACCEPT_VOTES),
                ],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Ken Sugimo"),
            },
            // One name is a truncation of, and a different name one misspelled word from:
            // the pool holds both, so it decides neither.
            Row {
                text: "Illus. Ken Sugimo\n",
                votes: &[("Ken Sugimori", ACCEPT_VOTES), ("Ken Sugino", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Ken Sugimo"),
            },
            Row {
                text: "Illus. Akira Komayoma\n",
                votes: &[("Akira Komayama", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Akira Komayama", 2, Rule::Near),
            },
            Row {
                text: "Illus. Midori Haroda\n",
                votes: &[("Midori Harada", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Midori Harada", 2, Rule::Near),
            },
            // A three-letter word gets no edits at all: `Rye` is not `Ryo`, it is somebody
            // else's given name or nobody's.
            Row {
                text: "Illus. Rye Uedo\n",
                votes: &[("Ryo Uedo", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Rye Uedo"),
            },
            Row {
                text: "Illus. Tomokozu Komiya\n",
                votes: &[("Tomokazu Komiya", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Tomokazu Komiya", 2, Rule::Near),
            },
            // One word, not two: a credit a letter off in both of its words is a credit
            // that has not been misspelled, it has been misremembered.
            Row {
                text: "Illus. Hitonaro Furuoyam\n",
                votes: &[("Hitonari Furuoya", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Hitonaro Furuoyam"),
            },
            Row {
                text: "Illus. Ken Saito\n",
                votes: &[("Ken Sugimori", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Ken Saito"),
            },
            // `Saito` is a letter from `Saitou` until the book holds somebody else's
            // `Saito`: then the credit spelled that other artist, not this one badly.
            Row {
                text: "Illus. Ken Saito\n",
                votes: &[("Ken Saitou", ACCEPT_VOTES), ("Yuki Saito", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Ken Saito"),
            },
            Row {
                text: "Illus. Saito\n",
                votes: &[("Ken Saito", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Saito"),
            },
            // The floor under a truncation: `Ken Sug` is too short a piece of a name for
            // any rule to call it that name.
            Row {
                text: "Illus. Ken Sug\n",
                votes: &[("Ken Sugimori", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Ken Sug"),
            },
            // The card's own name ends this credit, and the head that is left is too short
            // a piece of the one known name.
            Row {
                text: "Illus. Hachinana Purrloin\n",
                votes: &[("Hitonari Furuoya", ACCEPT_VOTES)],
                card: "Purrloin",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Hachinana"),
            },
        ]);
    }

    /// A credit written family name first is the book's name, in the book's order.
    #[test]
    fn a_name_written_family_name_first_is_accepted() {
        check(&[
            Row {
                text: "Illus. Yasuda Shuhei\n",
                votes: &[("Shuhei Yasuda", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Shuhei Yasuda", 2, Rule::Flip),
            },
            Row {
                text: "Illus. Nakano Satoshi\n",
                votes: &[("Satoshi Nakano", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Satoshi Nakano", 2, Rule::Flip),
            },
            Row {
                text: "Illus. Yasuda Shuhei\n",
                votes: &[("Shuhei Yasuda", 2)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Yasuda Shuhei"),
            },
            Row {
                text: "Illus. Yasuda Shuhei\n",
                votes: &[("Yasuda Shuhei", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Yasuda Shuhei", 2, Rule::Exact),
            },
            Row {
                text: "Illus. A B C\n",
                votes: &[("C B A", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "A B C"),
            },
        ]);
    }

    /// A card is cut at its own name and at nothing else from the run: another card of the
    /// same batch whose name is one of this credit's words does not shorten this credit's
    /// head, so a card is decided the same way alone as inside a batch.
    #[test]
    fn a_batch_changes_nothing_about_a_credit() {
        fn card(ct_id: i64, name: &str) -> crate::worklist::Candidate {
            crate::worklist::Candidate {
                ct_id,
                card_id: ct_id,
                name: name.to_string(),
                set_name: "Test Set".to_string(),
                num: "1".to_string(),
                expansion_id: 1,
                code: String::new(),
                nationality: "w".to_string(),
                object_key: Some(format!("/art/{ct_id}.png")),
            }
        }
        let mut texts = HashMap::new();
        texts.insert(
            7,
            OcrText {
                text: "Illus. Hachinana Purrloin eats its prey\n".to_string(),
                ok: true,
            },
        );
        let known = book(&[("Hitonari Furuoya", ACCEPT_VOTES)]);
        let alone = decide_all(vec![card(7, "Mewtwo")], &texts, &known);
        let batched = decide_all(vec![card(7, "Mewtwo"), card(8, "Purrloin")], &texts, &known);
        let seen = |plan: &Plan| {
            let accepted = plan
                .accepted
                .iter()
                .find(|(ct_id, _)| *ct_id == 7)
                .map(|(_, hit)| hit.clone());
            let note = plan
                .notes
                .iter()
                .find(|note| note.blueprint_id == 7)
                .cloned();
            (accepted, note)
        };
        let only = seen(&alone);
        let with_the_other_card = seen(&batched);
        assert_eq!(only, with_the_other_card, "the batch changed the credit");
        assert_eq!(only.0, None, "the credit names nobody in the book");
        let note = only.1.expect("a credit that names nobody is noted");
        assert_eq!(note.reason, notes::REASON_UNKNOWN_NAME);
        assert_eq!(note.detail, "Hachinana Purrloin");
    }

    /// Every accepted row says which rule wrote it: one `match_reason` per rule, and a
    /// confidence below the exact one wherever a rule had to guess.
    #[test]
    fn every_rule_records_its_own_reason() {
        let rules = [
            Rule::Exact,
            Rule::Solo,
            Rule::Flip,
            Rule::UniqueToken,
            Rule::Near,
        ];
        let reasons: BTreeSet<&str> = rules.iter().map(|rule| rule.match_reason()).collect();
        assert_eq!(reasons.len(), rules.len(), "reasons: {reasons:?}");
        for rule in rules {
            let sql = insert_sql("public.marketplace_blueprint_artists", rule);
            let reason = format!("'{}'", rule.match_reason());
            assert!(sql.contains(&reason), "sql {sql}");
            let cast = format!("cast({} as numeric)", rule.confidence());
            assert!(sql.contains(&cast), "sql {sql}");
            for param in ["$1", "$2", "$3", "$4"] {
                assert!(sql.contains(param), "sql {sql}");
            }
            assert!(!sql.contains("$5"), "the row carries four binds: {sql}");
        }
        let raw = raw_metadata("Ken Sugimori", 2);
        assert_eq!(raw["tokens_used"], serde_json::json!(2));
        assert_eq!(raw["source"], serde_json::json!("newset-rust"));

        check(&[
            Row {
                text: "Illus. Ken Sugimori\n",
                votes: &[("Ken Sugimori", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Ken Sugimori", 2, Rule::Exact),
            },
            Row {
                text: "Illus. Ken Sugimo\n",
                votes: &[("Ken Sugimori", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Ken Sugimori", 2, Rule::Near),
            },
            Row {
                text: "Illus. Yasuda Shuhei\n",
                votes: &[("Shuhei Yasuda", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Shuhei Yasuda", 2, Rule::Flip),
            },
            Row {
                text: "Illus. Kouki\n",
                votes: &[("Kouki Saitou", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Kouki Saitou", 1, Rule::UniqueToken),
            },
            Row {
                text: "Illus. Fuzichoco\n",
                votes: &[("Fuzichoco", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Fuzichoco", 1, Rule::Solo),
            },
            // The tie between two spellings of one key is counted in characters.
            Row {
                text: "Illus. Kouki Saitou\n",
                votes: &[
                    ("Kouki  Saitou", ACCEPT_VOTES),
                    ("Kouki Saitou", ACCEPT_VOTES),
                ],
                card: "",
                expected: Expected::Hit("Kouki Saitou", 2, Rule::Exact),
            },
        ]);
        // Only a name read straight out of the credit is trusted outright. Every rule that
        // guesses is written under the review bar, and each one says which it was.
        assert_eq!(Rule::Exact.confidence(), CONFIDENCE);
        for rule in [Rule::Solo, Rule::Flip, Rule::UniqueToken, Rule::Near] {
            assert_eq!(rule.confidence(), CONFIDENCE_NEAR, "rule {rule:?}");
            assert_ne!(rule.match_reason(), Rule::Exact.match_reason());
        }
    }

    /// The credits the pipeline actually produced, and what this change owes each of
    /// them.
    #[test]
    fn the_credits_seen_in_production_resolve_as_expected() {
        check(&[
            Row {
                text: "Illus. Kanami Ogata\nit stores in the fruit on its head. It can easily go\nDLR EN",
                votes: &[("Kanami Ogata", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Kanami Ogata", 2, Rule::Exact),
            },
            Row {
                text: "Illus. Kazuki Minami Pokémon eX is Knocked Out",
                votes: &[("Kazuki Minami", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Kazuki Minami", 2, Rule::Exact),
            },
            Row {
                text: "Illus. Yuta Kawazu Always holding a pendulum that it swings at a steady J DLR EN",
                votes: &[("Yuta Kawazu", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Yuta Kawazu", 2, Rule::Exact),
            },
            Row {
                text: "Illus. Fuzichoco PROMO",
                votes: &[("Fuzichoco", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Fuzichoco", 1, Rule::Solo),
            },
            Row {
                text: "Illus. Ken Sugimo",
                votes: &[("Ken Sugimori", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Ken Sugimori", 2, Rule::Near),
            },
            Row {
                text: "Illus. Akira Komayoma",
                votes: &[("Akira Komayama", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Akira Komayama", 2, Rule::Near),
            },
            Row {
                text: "Illus. Yasuda Shuhei",
                votes: &[("Shuhei Yasuda", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Hit("Shuhei Yasuda", 2, Rule::Flip),
            },
            Row {
                text: "Illus. the Active Spot",
                votes: &[("Ken Sugimori", ACCEPT_VOTES)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "the Active Spot"),
            },
            Row {
                text: "Illus. Hachinana Purrloin steals from people for fun",
                votes: &[],
                card: "Purrloin",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Hachinana"),
            },
            Row {
                text: "Illus. tayu",
                votes: &[("tayu", 1)],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "tayu"),
            },
            Row {
                text: "Illus. Ken Sugimo",
                votes: &[
                    ("Ken Sugimori", ACCEPT_VOTES),
                    ("Ken Sugimoto", ACCEPT_VOTES),
                ],
                card: "",
                expected: Expected::Miss(notes::REASON_UNKNOWN_NAME, "Ken Sugimo"),
            },
        ]);
    }
}
