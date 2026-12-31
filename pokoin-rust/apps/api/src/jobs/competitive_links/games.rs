//! `job competitive-link-cards --game=<id> [--apply]` for the eight games whose
//! deck cards are matched in a catalog of their own.
//!
//! The deck pages take a card's name, picture and price link from
//! `limitless_public_cards`, which the tournament scraper fills with what the list
//! writes. For One Piece that is the code of the card — `EB04-058` where the card
//! is Borsalino — and whole sets are missing, so the page shows a code and no
//! picture. The card itself is in the game's own database (`pokoin_one_piece`),
//! reached the way `cardtrader-net-prices` reaches a game's prices.
//!
//! A card is found by its code: `OP11-041`, `op11-41` and `OP11-041_p2` are one
//! card, and of several printings the plain one of the card's own set, not a promo.
//! Lorcana, Star Wars and Riftbound catalogs write only the number: there the name
//! and the number say it together. A name alone finds a card without a number, and
//! only when the printings that answer to it are one card. A row that is missing is
//! inserted, a row that is there gets what it lacks, a row named after its code
//! gets its name, and a link that names another code is corrected. A number that is
//! a word (`THE`) is not a card. A dry run unless `--apply`, then one transaction.
use super::LISTED;
use crate::jobs::text;
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The games whose deck cards come from a catalog of their own, in the order a
/// run takes them.
pub(super) const GAMES: [&str; 8] = [
    "one_piece",
    "digimon",
    "gundam",
    "dragon_ball_super",
    "lorcana",
    "star_wars",
    "battle_spirits_saga",
    "riftbound",
];

/// One (set, number) or one name the deck pages of a game ask about, as often as
/// they ask. The joined keys are the page's own: capitals, no zeros in front. A card
/// without a code has no key of its own, so no row can answer for it.
const DECK_SQL: &str = "
  with wanted as (
    select set_code, collector_number, card_name as name
    from public.limitless_public_decklist_cards where game_id = $1
    union all
    select set_code, collector_number, display_name
    from public.limitless_public_deck_core_cards where game_id = $1
  )
  select upper(coalesce(set_code, '')) as set_code,
         regexp_replace(coalesce(collector_number, ''), '^0+', '') as number,
         min(nullif(coalesce(collector_number, ''), '')) as raw_number,
         min(nullif(coalesce(name, ''), '')) as name, count(*)::bigint as uses
  from wanted
  where coalesce(set_code, '') <> '' and coalesce(collector_number, '') <> ''
  group by 1, 2";

/// Every row of the game in the table the deck pages read.
const ROWS_SQL: &str = "
  select card_id as id, upper(coalesce(set_code, '')) as set_code,
         coalesce(nullif(normalized_number, ''),
                  regexp_replace(coalesce(collector_number, ''), '^0+', '')) as number,
         coalesce(name, '') as name, coalesce(image_url, '') as image,
         coalesce(marketplace_path, '') as path, marketplace_card_id as linked
  from public.limitless_public_cards where game_id = $1 order by card_id";

/// The game's own catalog, the columns and the order the sets are read in.
const CATALOG_SQL: &str = "
  select u.card_id as id, u.name, u.card_number as number, u.set_name, u.canonical_path as path,
         coalesce(nullif(c.cdn_image_url, ''), nullif(c.preview_image_url, ''),
                  nullif(c.homepage_image_url, ''), '') as image
  from public.marketplace_card_urls u
  left join public.marketplace_search_candidates c on c.card_id = u.card_id
  where u.item_kind = 'single'
  order by (u.card_number ~ '[a-zA-Z]$') asc, u.card_id asc";

const INSERT_SQL: &str = "
  insert into public.limitless_public_cards
    (card_id, set_code, collector_number, normalized_number, name, marketplace_card_id,
     marketplace_path, image_url, raw, game_id)
  values ($1, $2, $3, $4, $5, $6, nullif($7, ''), nullif($8, ''),
          '{\"linkedBy\":\"competitive-link-cards\"}'::jsonb, $9)
  on conflict (card_id) do nothing";

/// An existing row, and only while it still holds what the run read. An empty path
/// clears it, so the page takes the link of the card it now names.
const FILL_SQL: &str = "
  update public.limitless_public_cards
     set name = coalesce($3::text, name),
         marketplace_card_id = coalesce($4::bigint, marketplace_card_id),
         marketplace_path = case when $5::text is null then marketplace_path
                                 when $5 = '' then null else $5 end,
         image_url = coalesce($6::text, image_url),
         updated_at = now()
   where game_id = $7 and card_id = $1
     and coalesce(name, '') = $2
     and marketplace_card_id is not distinct from $8
     and coalesce(marketplace_path, '') = $9
     and coalesce(image_url, '') = $10";

/// A (set, number) or a name the decks of a game play.
#[derive(Clone, Debug, Default, PartialEq)]
struct Asked {
    set: String,
    number: String,
    /// The number as the list writes it, for a row to insert.
    raw: String,
    name: String,
    uses: i64,
}

/// A row of the game in `limitless_public_cards`.
#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    id: String,
    set: String,
    number: String,
    name: String,
    image: String,
    path: String,
    /// The catalog card it is linked to now.
    linked: Option<i64>,
}

/// A card of the game's own catalog.
#[derive(Clone, Debug, Default, PartialEq)]
struct Printing {
    id: i64,
    /// The card number as the catalog writes it: `Holo Rare | OP11-041`.
    number: String,
    /// The same number as a code: `OP11-41`.
    code: String,
    set: String,
    name: String,
    path: String,
    image: String,
}

/// One card a run answers for: what the pages write for it and how often, and the
/// row it has in `limitless_public_cards` when it has one.
#[derive(Clone, Debug)]
struct Card {
    set: String,
    number: String,
    raw: String,
    name: String,
    uses: i64,
    row: Option<Row>,
}

/// One row a run writes.
#[derive(Clone, Debug, PartialEq)]
enum Fix {
    /// A (set, number) the decks play that the game's rows do not have.
    Insert {
        id: String,
        set: String,
        collector: String,
        number: String,
        name: String,
        card: Printing,
    },
    /// What a row that is there lacks.
    Fill {
        row: Row,
        name: Option<String>,
        card: Option<i64>,
        path: Option<String>,
        image: Option<String>,
    },
}

/// What one wanted card answers with.
struct Answer<'a> {
    kind: &'static str,
    fix: Option<Fix>,
    /// The card its link names now, when its catalog knows it.
    linked: Option<&'a Printing>,
    /// The card it should have.
    found: Option<&'a Printing>,
}

/// The part of a catalog number that is the number: `Holo Rare | OP11-041` and
/// `123 | Alt Art` write something else beside it.
fn numeral(text: &str) -> &str {
    let mut parts = text.rsplit('|').map(str::trim);
    parts
        .find(|part| part.contains(|c: char| c.is_ascii_digit()))
        .unwrap_or(text.trim())
}

/// The digits a number starts with, without zeros in front, and what follows them.
fn digits(number: &str) -> (&str, &str) {
    let end = number
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(number.len());
    (number[..end].trim_start_matches('0'), &number[end..])
}

/// The code of a card, however each side writes it: no `_p2`, `s` or `P2` of a
/// special printing behind the number, no zeros in front, no size of the set.
fn code(text: &str) -> String {
    let part = numeral(text).to_uppercase();
    let (set, number) = part
        .rsplit_once('-')
        .map_or(("", part.as_str()), |(set, number)| (set, number));
    if !number.starts_with(|c: char| c.is_ascii_digit()) {
        return part;
    }
    let number = digits(number).0;
    if set.is_empty() {
        number.to_string()
    } else {
        format!("{set}-{number}")
    }
}

/// What a list writes for a card: `OP11` and `041` make `OP11-041`, and a number
/// that carries its set already stands alone.
fn written(set: &str, number: &str) -> String {
    let number = number.trim();
    let set = set.trim();
    if number.is_empty() {
        return String::new();
    }
    if set.is_empty() || number.to_uppercase().starts_with(&format!("{set}-")) {
        number.to_uppercase()
    } else {
        format!("{set}-{number}")
    }
}

/// A plain printing: nothing written before or behind the number.
fn plain(number: &str) -> bool {
    let last = number.rsplit('-').next().unwrap_or(number);
    let rest = digits(last.trim()).1;
    !number.contains('|') && (rest.is_empty() || rest.starts_with('/'))
}

/// Words in the name of a set that is not where the card first came out.
const PROMOS: [&str; 10] = [
    "promo",
    "release",
    "tournament",
    "championship",
    "event",
    "anniversary",
    "demo",
    "winner",
    "judge",
    "variant",
];

/// How far a printing is from the normal one: a special print, a promo, a set that
/// is not the code's own (`OP-05: Awakening` for `OP05-047`), then the id.
fn rank(card: &Printing) -> (bool, bool, bool, i64) {
    let set = card.set.to_lowercase();
    let own = card.code.rsplit_once('-').is_some_and(|(code, _)| {
        let (set, code) = (squashed(&set), squashed(code));
        set.strip_prefix(code.as_str())
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_digit()))
    });
    (
        !plain(&card.number),
        PROMOS.iter().any(|word| set.contains(word)),
        !own,
        card.id,
    )
}

/// `EX-06`, `EX06` and `EX6` are one set.
fn squashed(set: &str) -> String {
    let mut out = String::new();
    for c in set
        .to_lowercase()
        .chars()
        .filter(char::is_ascii_alphanumeric)
    {
        if c != '0' || out.ends_with(|last: char| last.is_ascii_digit()) {
            out.push(c);
        }
    }
    out
}

/// A name with its case, its accents and its signs gone, so `Alura,
/// Ever-Surprising` and `Alura, Ever Surprising` are one name.
fn folded(name: &str) -> String {
    name.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ą' => 'a',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ė' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' => 'i',
            'ò' | 'ó' | 'ô' | 'ö' | 'ø' | 'ō' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ų' => 'u',
            'ç' | 'ć' | 'č' => 'c',
            'ñ' | 'ń' | 'ň' => 'n',
            'ś' | 'š' | 'ş' => 's',
            'ż' | 'ź' | 'ž' => 'z',
            'ý' | 'ÿ' => 'y',
            c => c,
        })
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// The name says which card it is not: empty, or only its set, or only its number,
/// or only the code the row carries (`EB04-058`, `eb04-58`).
fn no_name(name: &str, set: &str, number: &str) -> bool {
    let given = name.trim();
    if given.is_empty() {
        return true;
    }
    let own = code_of(set, number);
    given.eq_ignore_ascii_case(set.trim())
        || given.eq_ignore_ascii_case(number.trim())
        || (!own.is_empty() && code(given) == own)
}

fn code_of(set: &str, number: &str) -> String {
    code(&written(set, number))
}

impl Card {
    /// The card as the catalog writes it.
    fn code(&self) -> String {
        code_of(&self.set, &self.number)
    }

    /// Only a code says which card this is. Without one the name has to do, which
    /// is how the Lorcana, Star Wars and Battle Spirits lists arrive.
    fn has_code(&self) -> bool {
        self.code().contains('-')
    }

    /// A number without a digit is a word from a menu link (`OP18` / `THE`).
    fn is_word(&self) -> bool {
        !self.number.is_empty() && !self.number.chars().any(|c| c.is_ascii_digit())
    }
}

/// The game's cards, ready to be asked for a code or for a name.
struct Catalog {
    codes: HashMap<String, Printing>,
    /// Name and number, where the catalog writes no set in front of the number.
    numbered: HashMap<(String, String), Printing>,
    names: HashMap<String, Printing>,
    ids: HashMap<i64, Printing>,
}

impl Catalog {
    fn new(printings: Vec<Printing>) -> Self {
        let mut ids = HashMap::new();
        let mut codes: HashMap<String, Vec<Printing>> = HashMap::new();
        let mut names: HashMap<String, Vec<Printing>> = HashMap::new();
        let mut numbered: HashMap<(String, String), Vec<Printing>> = HashMap::new();
        for printing in printings {
            ids.insert(printing.id, printing.clone());
            if !printing.code.is_empty() {
                codes
                    .entry(printing.code.clone())
                    .or_default()
                    .push(printing.clone());
            }
            let name = folded(&printing.name);
            if name.is_empty() {
                continue;
            }
            if !printing.code.is_empty() && !printing.code.contains('-') {
                let key = (name.clone(), printing.code.clone());
                numbered.entry(key).or_default().push(printing.clone());
            }
            names.entry(name).or_default().push(printing);
        }
        let codes = codes
            .into_iter()
            .filter_map(|(code, mut rows)| first(&mut rows).map(|card| (code, card)))
            .collect();
        let numbered = numbered
            .into_iter()
            .filter_map(|(key, mut rows)| first(&mut rows).map(|card| (key, card)))
            .collect();
        let names = names
            .into_iter()
            .filter_map(|(name, mut rows)| {
                one_card(&rows)
                    .then(|| first(&mut rows))
                    .flatten()
                    .map(|card| (name, card))
            })
            .collect();
        Self {
            codes,
            numbered,
            names,
            ids,
        }
    }

    fn find(&self, card: &Card) -> Option<&Printing> {
        if card.has_code() {
            let number = digits(&card.number).0.to_string();
            return self
                .codes
                .get(&card.code())
                .or_else(|| self.numbered.get(&(folded(&card.name), number)));
        }
        self.names.get(&folded(&card.name))
    }
}

/// The printing a code or a name answers with: the nearest to the normal one.
fn first(rows: &mut [Printing]) -> Option<Printing> {
    rows.sort_by_key(rank);
    rows.first().cloned()
}

/// Printings under one name are one card only when they all carry one code: the
/// same character in two sets is two cards, and a name may not pick between them.
fn one_card(rows: &[Printing]) -> bool {
    rows.iter()
        .map(|row| row.code.as_str())
        .collect::<HashSet<&str>>()
        .len()
        == 1
}

/// The cards a run answers for: every row of the game, and every (set, number) the
/// decks play that no row has. Those in most decks come first.
fn wanted(asked: Vec<Asked>, rows: Vec<Row>) -> Vec<Card> {
    let played: HashMap<(String, String), Asked> = asked
        .into_iter()
        .map(|ask| ((ask.set.clone(), ask.number.clone()), ask))
        .collect();
    let mut cards: Vec<Card> = Vec::new();
    let mut keys = HashSet::new();
    for row in rows {
        let ask = played.get(&(row.set.clone(), row.number.clone()));
        let name = named(
            ask.map_or("", |ask| &ask.name),
            &row.name,
            &row.set,
            &row.number,
        );
        keys.insert((row.set.clone(), row.number.clone()));
        cards.push(Card {
            set: row.set.clone(),
            number: row.number.clone(),
            raw: String::new(),
            name,
            uses: ask.map_or(0, |ask| ask.uses),
            row: Some(row),
        });
    }
    for key in played.keys() {
        if keys.contains(key) {
            continue;
        }
        let ask = &played[key];
        keys.insert(key.clone());
        cards.push(Card {
            set: ask.set.clone(),
            number: ask.number.clone(),
            raw: ask.raw.clone(),
            name: ask.name.clone(),
            uses: ask.uses,
            row: None,
        });
    }
    cards.sort_by(|a, b| {
        b.uses
            .cmp(&a.uses)
            .then_with(|| (&a.set, &a.number).cmp(&(&b.set, &b.number)))
    });
    cards
}

/// The name a card answers with: what the row has, unless it is no name, then what
/// the decks write.
fn named(deck: &str, row: &str, set: &str, number: &str) -> String {
    if !row.is_empty() && !no_name(row, set, number) {
        return row.to_string();
    }
    if !deck.is_empty() {
        return deck.to_string();
    }
    row.to_string()
}

/// What a card is worth to the pages, and what to write for it.
fn decide<'a>(
    card: &Card,
    catalog: &'a Catalog,
    known: &HashSet<String>,
    ids: &[String],
    game: &str,
) -> Answer<'a> {
    if card.is_word() {
        return Answer {
            kind: "word",
            fix: None,
            linked: None,
            found: None,
        };
    }
    let found = catalog.find(card);
    let linked = card
        .row
        .as_ref()
        .and_then(|row| row.linked)
        .and_then(|id| catalog.ids.get(&id));
    let answer = |kind: &'static str, fix: Option<Fix>| Answer {
        kind,
        fix,
        linked,
        found,
    };
    match (&card.row, found) {
        (Some(row), None) => answer(if open(row, card) { "notFound" } else { "stays" }, None),
        (Some(row), Some(found)) => match fill(row, card, found, linked) {
            Some((kind, fix)) => answer(kind, Some(fix)),
            None => answer("stays", None),
        },
        (None, None) => answer("notFound", None),
        (None, Some(found)) if card.code().is_empty() && found.code.is_empty() => {
            answer("notFound", None)
        }
        (None, Some(_)) if known.contains(&card.code()) => answer("otherRow", None),
        (None, Some(found)) => answer("inserted", Some(insert(card, found, ids, game))),
    }
}

/// The row still shows the pages too little.
fn open(row: &Row, card: &Card) -> bool {
    row.linked.is_none()
        || row.image.is_empty()
        || row.path.is_empty()
        || no_name(&row.name, &card.set, &card.number)
}

/// The two codes name two cards. A catalog number without a set says only its number.
fn other_card(was: &Printing, found: &Printing) -> bool {
    match (was.code.rsplit_once('-'), found.code.rsplit_once('-')) {
        (Some(_), Some(_)) | (None, None) => was.code != found.code,
        (was_code, found_code) => {
            was_code.map_or(was.code.as_str(), |code| code.1)
                != found_code.map_or(found.code.as_str(), |code| code.1)
        }
    }
}

/// Where the pictures copied from Limitless are.
const LIMITLESS_PICTURES: &str = "/card-images/competitive/";

/// What an existing row lacks, and whether its link names another code.
fn fill(
    row: &Row,
    card: &Card,
    found: &Printing,
    linked: Option<&Printing>,
) -> Option<(&'static str, Fix)> {
    let name = (no_name(&row.name, &card.set, &card.number) && !found.name.is_empty())
        .then(|| found.name.clone());
    let card_id = if row.linked == Some(found.id) {
        None
    } else if row.linked.is_none() || linked.is_some_and(|was| other_card(was, found)) {
        Some(found.id)
    } else {
        None
    };
    let shown = if card_id.is_some() || row.linked == Some(found.id) {
        Some(found)
    } else {
        linked
    };
    let shown_path = shown.map_or("", |card| card.path.as_str());
    let path = match (card_id, row.path.is_empty(), shown_path.is_empty()) {
        (Some(_), _, _) => Some(found.path.clone()),
        (None, true, false) => Some(shown_path.to_string()),
        _ => None,
    };
    // Our own picture goes before a copy of Limitless'.
    let borrowed = row.image.is_empty() || row.image.starts_with(LIMITLESS_PICTURES);
    let image = shown
        .map(|card| card.image.as_str())
        .filter(|ours| borrowed && !ours.is_empty() && *ours != row.image)
        .map(str::to_string);
    if name.is_none() && card_id.is_none() && path.is_none() && image.is_none() {
        return None;
    }
    let kind = match (card_id, row.linked) {
        (Some(_), Some(_)) => "corrected",
        (Some(_), None) => "linked",
        (None, _) if name.is_some() => "named",
        (None, _) => "filled",
    };
    let fix = Fix::Fill {
        row: row.clone(),
        name,
        card: card_id,
        path,
        image,
    };
    Some((kind, fix))
}

/// A row the game does not have yet, with an id like the ids of its other rows.
fn insert(card: &Card, found: &Printing, ids: &[String], game: &str) -> Fix {
    let name = if found.name.is_empty() {
        card.name.clone()
    } else {
        found.name.clone()
    };
    let collector = if card.raw.is_empty() {
        card.number.clone()
    } else {
        card.raw.clone()
    };
    Fix::Insert {
        id: row_id(ids, game, card, found),
        set: card.set.clone(),
        collector,
        number: card.number.clone(),
        name,
        card: found.clone(),
    }
}

/// The id of a row to insert, as the game's other rows have theirs: the name space
/// in front and the letters they write it in.
fn row_id(ids: &[String], game: &str, card: &Card, found: &Printing) -> String {
    let prefix = ids
        .iter()
        .find_map(|id| id.split_once(':').map(|(head, _)| format!("{head}:")))
        .unwrap_or_else(|| format!("{game}:"));
    let body = written(
        &card.set,
        if card.raw.is_empty() {
            &card.number
        } else {
            &card.raw
        },
    );
    let body = if body.is_empty() {
        found.code.clone()
    } else {
        body
    };
    let lower = ids.iter().all(|id| id.to_lowercase() == *id);
    let body = if lower {
        body.to_lowercase()
    } else {
        body.to_uppercase()
    };
    format!("{prefix}{body}")
}

/// What a run found, per kind: cards, and how often decks play them.
#[derive(Default)]
struct Report {
    counts: BTreeMap<&'static str, [i64; 2]>,
    open: Vec<Value>,
    corrected: Vec<Value>,
    fixes: Vec<Fix>,
}

impl Report {
    fn add(&mut self, card: &Card, answer: Answer<'_>) {
        let Answer {
            kind,
            fix,
            linked,
            found,
        } = answer;
        let count = self.counts.entry(kind).or_default();
        count[0] += 1;
        count[1] += card.uses;
        if let Some(fix) = fix {
            self.fixes.push(fix);
        }
        let mut line =
            json!({ "set": card.set, "number": card.number, "name": card.name, "uses": card.uses });
        match kind {
            "notFound" | "otherRow" if self.open.len() < LISTED => {
                if let Some(row) = card.row.as_ref() {
                    line["id"] = json!(row.id);
                }
                self.open.push(line);
            }
            "corrected" if self.corrected.len() < LISTED => {
                line["from"] = json!(linked.map(describe));
                line["to"] = json!(found.map(describe));
                self.corrected.push(line);
            }
            _ => {}
        }
    }

    fn json(&self, game: &str, cards: usize, apply: bool, written: u64) -> Value {
        let counts: BTreeMap<&str, Value> = self
            .counts
            .iter()
            .map(|(kind, [cards, uses])| (*kind, json!({ "cards": cards, "uses": uses })))
            .collect();
        json!({
            "job": "competitive-link-cards", "game": game, "apply": apply, "cards": cards,
            "counts": counts, "written": written,
            "openCards": self.open, "correctedCards": self.corrected,
        })
    }
}

fn describe(card: &Printing) -> String {
    format!("{} ({})", card.name, card.number)
}

/// Where a run reads and writes. The tests answer from made-up cards.
trait Backend {
    async fn deck(&mut self, game: &str) -> Result<Vec<Asked>>;
    async fn rows(&mut self, game: &str) -> Result<Vec<Row>>;
    /// The game's own catalog; an error means the game cannot be answered.
    async fn catalog(&mut self, game: &str) -> Result<Vec<Printing>>;
    /// The fixes of one game, in one transaction.
    async fn apply(&mut self, game: &str, fixes: &[Fix]) -> Result<u64>;
}

async fn pass(backend: &mut impl Backend, game: &str, apply: bool) -> Result<Value> {
    let catalog = Catalog::new(backend.catalog(game).await?);
    let cards = wanted(backend.deck(game).await?, backend.rows(game).await?);
    let ids: Vec<String> = cards
        .iter()
        .filter_map(|card| card.row.as_ref().map(|row| row.id.clone()))
        .collect();
    let known: HashSet<String> = cards
        .iter()
        .filter(|card| card.row.is_some())
        .map(Card::code)
        .filter(|code| !code.is_empty())
        .collect();
    let mut report = Report::default();
    for card in &cards {
        report.add(card, decide(card, &catalog, &known, &ids, game));
    }
    let fixes = std::mem::take(&mut report.fixes);
    let written = if apply && !fixes.is_empty() {
        backend.apply(game, &fixes).await?
    } else {
        0
    };
    Ok(report.json(game, cards.len(), apply, written))
}

/// The marketplace database holds the deck cards, the game's own holds its catalog.
struct Live {
    db: pokoin_external::db::DbPools,
}

impl Backend for Live {
    async fn deck(&mut self, game: &str) -> Result<Vec<Asked>> {
        let rows = self.db.query("pokemon", DECK_SQL, &[json!(game)]).await?;
        Ok(rows.iter().map(read_asked).collect())
    }

    async fn rows(&mut self, game: &str) -> Result<Vec<Row>> {
        let rows = self.db.query("pokemon", ROWS_SQL, &[json!(game)]).await?;
        Ok(rows.iter().map(read_row).collect())
    }

    async fn catalog(&mut self, game: &str) -> Result<Vec<Printing>> {
        let rows = self.db.query(game, CATALOG_SQL, &[]).await?;
        Ok(rows.iter().filter_map(read_printing).collect())
    }

    async fn apply(&mut self, game: &str, fixes: &[Fix]) -> Result<u64> {
        let mut tx = self.db.writer()?.begin().await?;
        let mut written = 0;
        for fix in fixes {
            written += write(&mut tx, game, fix).await?;
        }
        tx.commit().await?;
        Ok(written)
    }
}

/// A bigint, which the pool answers as text.
fn whole(value: Option<&Value>) -> Option<i64> {
    text(value).parse().ok()
}

fn read_asked(row: &Value) -> Asked {
    Asked {
        set: text(row.get("set_code")),
        number: text(row.get("number")),
        raw: text(row.get("raw_number")),
        name: text(row.get("name")),
        uses: whole(row.get("uses")).unwrap_or(0),
    }
}

fn read_row(row: &Value) -> Row {
    Row {
        id: text(row.get("id")),
        set: text(row.get("set_code")),
        number: text(row.get("number")),
        name: text(row.get("name")),
        image: text(row.get("image")),
        path: text(row.get("path")),
        linked: whole(row.get("linked")),
    }
}

/// A catalog card; one whose id cannot be read is no card.
fn read_printing(row: &Value) -> Option<Printing> {
    let number = text(row.get("number"));
    let code = code(&number);
    Some(Printing {
        id: whole(row.get("id")).filter(|id| *id > 0)?,
        number,
        code,
        set: text(row.get("set_name")),
        name: text(row.get("name")),
        path: text(row.get("path")),
        image: text(row.get("image")),
    })
}

async fn write(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    game: &str,
    fix: &Fix,
) -> Result<u64> {
    match fix {
        Fix::Insert {
            id,
            set,
            collector,
            number,
            name,
            card,
        } => Ok(sqlx::query(INSERT_SQL)
            .bind(id)
            .bind(set)
            .bind(collector)
            .bind(number)
            .bind(name)
            .bind(card.id)
            .bind(&card.path)
            .bind(&card.image)
            .bind(game)
            .execute(&mut **tx)
            .await?
            .rows_affected()),
        Fix::Fill {
            row,
            name,
            card,
            path,
            image,
        } => Ok(sqlx::query(FILL_SQL)
            .bind(&row.id)
            .bind(&row.name)
            .bind(name)
            .bind(card)
            .bind(path)
            .bind(image)
            .bind(game)
            .bind(row.linked)
            .bind(&row.path)
            .bind(&row.image)
            .execute(&mut **tx)
            .await?
            .rows_affected()),
    }
}

/// One game, answered on one line. An error says its catalog cannot be read, which
/// is for the caller to report before it goes on with the next game.
pub(super) async fn run(
    db: &pokoin_external::db::DbPools,
    game: &str,
    apply: bool,
) -> Result<Value> {
    pass(&mut Live { db: db.clone() }, game, apply).await
}

#[cfg(test)]
mod tests {
    use super::super::scope;
    use super::*;
    use anyhow::bail;

    fn printing(id: i64, name: &str, number: &str) -> Printing {
        Printing {
            id,
            number: number.into(),
            code: code(number),
            set: String::new(),
            name: name.into(),
            path: format!("/one-piece/cards/{id}"),
            image: format!("https://cdn.pokoin.com/{id}.webp"),
        }
    }

    fn ask(set: &str, number: &str, name: &str, uses: i64) -> Asked {
        Asked {
            set: set.into(),
            number: number.trim_start_matches('0').into(),
            raw: number.into(),
            name: name.into(),
            uses,
        }
    }

    fn row(id: &str, set: &str, number: &str, name: &str) -> Row {
        Row {
            id: id.into(),
            set: set.into(),
            number: number.into(),
            name: name.into(),
            ..Default::default()
        }
    }

    fn card(set: &str, number: &str, name: &str) -> Card {
        Card {
            set: set.into(),
            number: number.into(),
            raw: number.into(),
            name: name.into(),
            uses: 1,
            row: None,
        }
    }

    fn fake(printings: Vec<Printing>) -> Fake {
        Fake {
            printings,
            ..Default::default()
        }
    }

    /// A game's tables the tests write to and read from.
    #[derive(Default)]
    struct Fake {
        asked: Vec<Asked>,
        rows: Vec<Row>,
        printings: Vec<Printing>,
        /// The catalog that cannot be read, for the game named so.
        broken: bool,
        transactions: usize,
        fixes: Vec<Fix>,
    }

    impl Backend for Fake {
        async fn deck(&mut self, _: &str) -> Result<Vec<Asked>> {
            Ok(self.asked.clone())
        }

        async fn rows(&mut self, _: &str) -> Result<Vec<Row>> {
            Ok(self.rows.clone())
        }

        async fn catalog(&mut self, _: &str) -> Result<Vec<Printing>> {
            if self.broken {
                bail!("marketplace database is not configured.");
            }
            Ok(self.printings.clone())
        }

        async fn apply(&mut self, _: &str, fixes: &[Fix]) -> Result<u64> {
            self.transactions += 1;
            self.fixes = fixes.to_vec();
            let mut written = 0;
            for fix in fixes {
                match fix {
                    Fix::Insert {
                        id,
                        set,
                        collector: _,
                        number,
                        name,
                        card,
                    } => {
                        if self.rows.iter().any(|row| row.id == *id) {
                            continue;
                        }
                        self.rows.push(Row {
                            id: id.clone(),
                            set: set.clone(),
                            number: number.clone(),
                            name: name.clone(),
                            image: card.image.clone(),
                            path: card.path.clone(),
                            linked: Some(card.id),
                        });
                        written += 1;
                    }
                    Fix::Fill {
                        row,
                        name,
                        card,
                        path,
                        image,
                    } => {
                        let Some(held) = self.rows.iter_mut().find(|held| held.id == row.id) else {
                            continue;
                        };
                        if held.name != row.name || held.linked != row.linked {
                            continue;
                        }
                        *held = Row {
                            name: name.clone().unwrap_or_else(|| held.name.clone()),
                            linked: card.or(held.linked),
                            path: match path {
                                Some(text) if text.is_empty() => String::new(),
                                Some(text) => text.clone(),
                                None => held.path.clone(),
                            },
                            image: image.clone().unwrap_or_else(|| held.image.clone()),
                            ..held.clone()
                        };
                        written += 1;
                    }
                }
            }
            Ok(written)
        }
    }

    const BORSALINO: &str = "one_piece:EB04-058";

    #[test]
    fn a_code_says_one_card_however_it_is_written() {
        for (a, b) in [
            ("OP11-041", "op11-41"),
            ("OP11-041", "OP11-041_p2"),
            ("OP11-041", "Alt Art | OP11-041"),
            ("EB04-058", "EB04-58"),
        ] {
            assert_eq!(code(a), code(b), "{a} / {b}");
        }
        assert_eq!(code("OP11-041"), "OP11-41");
        assert_eq!(code("THE"), "THE");
        assert_eq!(code_of("OP11", "041"), code_of("op11", "41"));
        assert_eq!(
            code_of("EB04", "EB04-058"),
            "EB04-58",
            "a number that carries its set"
        );
    }

    #[test]
    fn the_plain_printing_of_a_code_wins() {
        let catalog = Catalog::new(vec![
            printing(9, "Borsalino", "Holo Parallel | EB04-058"),
            printing(4, "Borsalino", "EB04-058_p2"),
            printing(7, "Borsalino", "EB04-058"),
            printing(3, "Borsalino", "eb04-58"),
        ]);
        let found = catalog
            .find(&card("EB04", "058", "Borsalino"))
            .expect("the code is there");
        assert_eq!(found.id, 3, "plain, then the lowest id");
    }

    #[test]
    fn the_card_of_its_own_set_goes_before_a_promo_or_a_special_print() {
        let of = |id, number: &str, set: &str| Printing {
            set: set.into(),
            ..printing(id, "Basil Hawkins", number)
        };
        let catalog = Catalog::new(vec![
            of(1, "OP05-047s", "OP-05: 1st Anniversary Tournament Cards"),
            of(2, "OP05-047", "Winner Pack"),
            of(3, "OP05-047", "Some Starter"),
            of(4, "OP05-047", "OP-05: Awakening of the New Era"),
        ]);
        assert_eq!(
            catalog.find(&card("OP05", "47", "")).map(|card| card.id),
            Some(4)
        );
        assert_eq!(code("P-006P2"), "P-6");
        assert_eq!(code("BT19-098sp"), "BT19-98");
        assert_eq!(
            (squashed("EX06"), squashed("BT-10")),
            ("ex6".to_string(), "bt10".to_string())
        );
    }

    #[test]
    fn a_catalog_without_set_codes_needs_the_name_and_the_number() {
        let catalog = Catalog::new(vec![
            printing(5, "Vi - Peacekeeper", "176a"),
            printing(6, "Vi - Peacekeeper", "176/221"),
            printing(7, "Vi - Peacekeeper", "012"),
        ]);
        assert_eq!(
            catalog
                .find(&card("UNL", "176", "Vi, Peacekeeper"))
                .map(|card| card.id),
            Some(6)
        );
        assert_eq!(
            catalog.find(&card("UNL", "176", "Jinx")),
            None,
            "the number alone is not enough"
        );
        assert_eq!(
            catalog.find(&card("UNL", "99", "Vi, Peacekeeper")),
            None,
            "nor is the name"
        );
    }

    #[test]
    fn a_new_row_keeps_the_zeros_of_its_number() {
        let found = printing(12, "Borsalino", "EB04-058");
        let asked = Card {
            raw: "058".into(),
            ..card("EB04", "58", "Borsalino")
        };
        assert_eq!(
            row_id(&["one_piece:op01-001".into()], "one_piece", &asked, &found),
            "one_piece:eb04-058"
        );
    }

    #[test]
    fn a_name_never_finds_a_card_that_has_a_code() {
        let catalog = Catalog::new(vec![
            printing(5, "Zoro", "OP09-025"),
            printing(6, "Zoro", "OP01-025"),
        ]);
        let coded = card("OP11", "041", "Zoro");
        assert_eq!(
            catalog.find(&coded),
            None,
            "the name of a coded card answers nothing"
        );
        assert_eq!(
            catalog.find(&card("", "", "Zoro")),
            None,
            "two cards wear the name"
        );
    }

    #[test]
    fn a_list_without_a_code_matches_one_name() {
        let catalog = Catalog::new(vec![
            printing(8, "Ruko, Restless", "123 | Alt Art"),
            printing(2, "Ruko Restless", "123"),
            printing(4, "Mushu", "77"),
            printing(9, "Mushu", "78"),
        ]);
        assert_eq!(
            catalog
                .find(&card("", "", "Ruko, ever restless"))
                .map(|card| card.id),
            None,
            "the name is not it"
        );
        assert_eq!(
            catalog
                .find(&card("", "", "Ruko, Restless"))
                .map(|card| card.id),
            Some(2),
            "one card, two printings"
        );
        assert_eq!(
            catalog.find(&card("", "", "mushu")),
            None,
            "two cards wear the name"
        );
        assert_eq!(
            catalog.find(&card("", "", "Galeem")).map(|card| card.id),
            None,
            "a name with nothing"
        );
    }

    #[test]
    fn a_missing_row_is_inserted_as_the_game_writes_its_ids() {
        let catalog = Catalog::new(vec![printing(12, "Borsalino", "EB04-058")]);
        let asked = ask("EB04", "058", "Borsalino", 4);
        let cards = wanted(vec![asked], Vec::new());
        let answer = decide(
            &cards[0],
            &catalog,
            &HashSet::new(),
            &["one_piece:op01-001".to_string()],
            "one_piece",
        );
        assert_eq!(answer.kind, "inserted");
        let Some(Fix::Insert {
            id,
            set,
            collector,
            number,
            name,
            card,
        }) = answer.fix
        else {
            panic!("a row to insert");
        };
        assert_eq!(id, "one_piece:eb04-058");
        assert_eq!(
            (set.as_str(), collector.as_str(), number.as_str()),
            ("EB04", "058", "58")
        );
        assert_eq!((name.as_str(), card.id), ("Borsalino", 12));
        assert_eq!(card.path, "/one-piece/cards/12");
        assert_eq!(card.image, "https://cdn.pokoin.com/12.webp");
    }

    #[test]
    fn a_row_of_the_game_keeps_its_id_shape() {
        let found = printing(12, "Borsalino", "EB04-058");
        let ids = ["lorcana:123".to_string(), "lorcana:124".to_string()];
        assert_eq!(
            row_id(&ids, "lorcana", &card("", "123", "Alura"), &found),
            "lorcana:123"
        );
        assert_eq!(
            row_id(
                &["STAR_WARS:SWW-001".to_string()],
                "star_wars",
                &card("SWW", "001", ""),
                &found
            ),
            "STAR_WARS:SWW-001",
            "capitals as the rows have them"
        );
        assert_eq!(
            row_id(&[], "digimon", &card("", "", "Agumon"), &found),
            "digimon:eb04-58",
            "no row to look at"
        );
    }

    #[test]
    fn an_existing_row_gets_only_what_it_lacks() {
        let catalog = Catalog::new(vec![printing(12, "Borsalino", "EB04-058")]);
        let held = row(BORSALINO, "EB04", "58", "Borsalino");
        let cards = wanted(vec![ask("EB04", "058", "Borsalino", 1)], vec![held.clone()]);
        let answer = decide(
            &cards[0],
            &catalog,
            &HashSet::new(),
            &[BORSALINO.into()],
            "one_piece",
        );
        assert_eq!(answer.kind, "linked");
        let Some(Fix::Fill {
            name,
            card,
            path,
            image,
            ..
        }) = answer.fix
        else {
            panic!("a row to fill")
        };
        assert_eq!(name, None, "its name is a name");
        assert_eq!(card, Some(12));
        assert_eq!(path.as_deref(), Some("/one-piece/cards/12"));
        assert_eq!(image.as_deref(), Some("https://cdn.pokoin.com/12.webp"));

        let whole = Row {
            id: BORSALINO.into(),
            set: "EB04".into(),
            number: "58".into(),
            name: "Borsalino".into(),
            image: "https://cdn.pokoin.com/old.webp".into(),
            path: "/one-piece/cards/9".into(),
            linked: Some(12),
        };
        let cards = wanted(Vec::new(), vec![whole.clone()]);
        let answer = decide(
            &cards[0],
            &catalog,
            &HashSet::new(),
            &[BORSALINO.into()],
            "one_piece",
        );
        assert_eq!(
            (answer.kind, &answer.fix),
            ("stays", &None),
            "a row that has all of it"
        );
    }

    #[test]
    fn a_name_that_is_only_the_code_is_replaced() {
        let catalog = Catalog::new(vec![printing(12, "Borsalino", "EB04-058")]);
        let cards = wanted(
            Vec::new(),
            vec![Row {
                linked: Some(12),
                ..row(BORSALINO, "EB04", "58", "eb04-58")
            }],
        );
        let answer = decide(
            &cards[0],
            &catalog,
            &HashSet::new(),
            &[BORSALINO.into()],
            "one_piece",
        );
        assert_eq!(answer.kind, "named", "the name written with the zeros back");
        let Some(Fix::Fill { name, .. }) = &answer.fix else {
            panic!("a name to write")
        };
        assert_eq!(name.as_deref(), Some("Borsalino"));
        assert!(no_name("OP18", "OP18", "THE"), "a set as a name");
        assert!(!no_name("Borsalino", "EB04", "58"));
        assert!(!no_name("Kaido", "OP01", "001"));
    }

    #[test]
    fn a_link_to_another_code_is_corrected() {
        let catalog = Catalog::new(vec![
            printing(12, "Borsalino", "EB04-058"),
            printing(13, "Kuzan", "EB04-059"),
            printing(14, "Borsalino", "Holo Parallel | EB04-058"),
        ]);
        let wrong = Row {
            linked: Some(13),
            ..row(BORSALINO, "EB04", "58", "Borsalino")
        };
        let cards = wanted(Vec::new(), vec![wrong]);
        let answer = decide(
            &cards[0],
            &catalog,
            &HashSet::new(),
            &[BORSALINO.into()],
            "one_piece",
        );
        assert_eq!(answer.kind, "corrected");
        let Some(Fix::Fill {
            card: Some(id),
            path,
            ..
        }) = &answer.fix
        else {
            panic!("a link to write")
        };
        assert_eq!(
            (*id, path.as_deref()),
            (12, Some("/one-piece/cards/12")),
            "and its path with it"
        );

        let pattern = Row {
            linked: Some(14),
            path: "/p".into(),
            image: "i".into(),
            ..row(BORSALINO, "EB04", "58", "Borsalino")
        };
        let cards = wanted(Vec::new(), vec![pattern]);
        let answer = decide(
            &cards[0],
            &catalog,
            &HashSet::new(),
            &[BORSALINO.into()],
            "one_piece",
        );
        assert_eq!(
            (answer.kind, &answer.fix),
            ("stays", &None),
            "another printing of the same code"
        );

        let gone = Row {
            linked: Some(999),
            path: "/p".into(),
            image: "i".into(),
            ..row(BORSALINO, "EB04", "58", "Borsalino")
        };
        let cards = wanted(Vec::new(), vec![gone]);
        let answer = decide(
            &cards[0],
            &catalog,
            &HashSet::new(),
            &[BORSALINO.into()],
            "one_piece",
        );
        assert_eq!(
            (answer.kind, &answer.fix),
            ("stays", &None),
            "nothing proves the link wrong"
        );
    }

    #[test]
    fn our_picture_replaces_a_copy_from_limitless() {
        let catalog = Catalog::new(vec![printing(12, "Borsalino", "EB04-058")]);
        let held = |image: &str| Row {
            linked: Some(12),
            path: "/p".into(),
            image: image.into(),
            ..row(BORSALINO, "EB04", "58", "Borsalino")
        };
        let fix = |image: &str| {
            let cards = wanted(Vec::new(), vec![held(image)]);
            decide(&cards[0], &catalog, &HashSet::new(), &[], "one_piece").fix
        };
        let Some(Fix::Fill { image, .. }) =
            fix("/card-images/competitive/one-piece/EB04/EB04-058_EN.webp")
        else {
            panic!("a picture to write");
        };
        assert_eq!(image.as_deref(), Some("https://cdn.pokoin.com/12.webp"));
        assert_eq!(
            fix("https://cdn.pokoin.com/other.webp"),
            None,
            "a picture of ours stays"
        );
    }

    #[test]
    fn a_number_without_a_set_does_not_make_a_link_wrong() {
        let bare = printing(1, "Pan", "008");
        assert!(!other_card(&bare, &printing(2, "Pan", "BT3-008l2")));
        assert!(other_card(&bare, &printing(2, "Pan", "BT3-009")));
        assert!(other_card(
            &printing(1, "Vi", "013"),
            &printing(2, "Vi", "151")
        ));
        assert!(other_card(
            &printing(1, "Pan", "BT3-008"),
            &printing(2, "Pan", "BT4-008")
        ));
    }

    #[test]
    fn a_number_that_is_a_word_is_not_a_card() {
        let catalog = Catalog::new(vec![
            printing(12, "Borsalino", "EB04-058"),
            printing(15, "The New Era", "THE"),
        ]);
        let rows = vec![
            row("one_piece:OP18-THE", "OP18", "THE", "THE"),
            Row {
                linked: Some(12),
                ..row(BORSALINO, "EB04", "58", "EB04-058")
            },
        ];
        let cards = wanted(Vec::new(), rows);
        let of = |set: &str| cards.iter().find(|card| card.set == set).expect("the row");
        let known: HashSet<String> = cards
            .iter()
            .map(Card::code)
            .filter(|code| !code.is_empty())
            .collect();
        let word = decide(of("OP18"), &catalog, &known, &[], "one_piece");
        assert_eq!(
            (word.kind, &word.fix),
            ("word", &None),
            "a menu link, not a card"
        );
        assert_eq!(
            decide(of("EB04"), &catalog, &known, &[], "one_piece").kind,
            "named"
        );
        assert!(card("OP18", "THE", "THE").is_word());
        assert!(
            !card("", "", "Ruko").is_word(),
            "a name without a number is a card"
        );
    }

    #[test]
    fn a_special_print_of_a_card_that_has_a_row_is_not_written() {
        let rows = vec![row("one_piece:OP11-41", "OP11", "41", "Zoro")];
        let cards = wanted(vec![ask("OP11", "041a", "Zoro", 1)], rows);
        let catalog = Catalog::new(vec![printing(20, "Zoro", "OP11-041")]);
        let known: HashSet<String> = cards
            .iter()
            .map(Card::code)
            .filter(|code| !code.is_empty())
            .collect();
        let open = cards
            .iter()
            .find(|card| card.row.is_none())
            .expect("the deck asks for it");
        let answer = decide(open, &catalog, &known, &[], "one_piece");
        assert_eq!(
            (answer.kind, &answer.fix),
            ("otherRow", &None),
            "its code has a row already"
        );
    }

    #[test]
    fn pokemon_keeps_its_own_rules() {
        assert_eq!(scope("pokemon"), Some((true, Vec::new())));
        assert_eq!(scope("all"), Some((true, GAMES.to_vec())));
        assert_eq!(scope("one_piece"), Some((false, vec!["one_piece"])));
        assert_eq!(scope("magic"), None);
        assert!(
            GAMES.iter().all(|game| *game != "pokemon"),
            "these rules never read Pokémon"
        );
    }

    #[test]
    fn a_bigint_is_read_as_text_or_as_a_number() {
        assert_eq!(whole(Some(&json!("752152"))), Some(752152));
        assert_eq!(whole(Some(&json!(752152))), Some(752152));
        assert_eq!((whole(Some(&json!(null))), whole(None)), (None, None));
        let row = |id: Value| json!({ "id": id, "number": "EB04-058", "name": "Borsalino" });
        assert_eq!(
            read_printing(&row(json!("12"))).map(|card| card.id),
            Some(12)
        );
        assert!(read_printing(&row(json!(null))).is_none(), "never card 0");
    }

    #[tokio::test]
    async fn written_once_and_then_nothing() {
        let mut backend = fake(vec![printing(12, "Borsalino", "EB04-058")]);
        backend.asked = vec![ask("EB04", "058", "EB04-058", 4)];
        backend.rows = vec![row(BORSALINO, "EB04", "58", "EB04-058")];

        let dry = pass(&mut backend, "one_piece", false)
            .await
            .expect("a dry run");
        assert_eq!(dry["apply"], json!(false));
        assert_eq!(dry["written"], json!(0));
        assert_eq!(dry["counts"]["linked"]["cards"], json!(1));
        assert_eq!(dry["cards"], json!(1));
        assert_eq!(backend.transactions, 0, "nothing to write without --apply");
        assert_eq!(backend.rows[0].name, "EB04-058");
        assert_eq!(backend.rows[0].linked, None);

        let once = pass(&mut backend, "one_piece", true)
            .await
            .expect("the first pass");
        assert_eq!(once["written"], json!(1));
        assert_eq!(
            once["counts"]["linked"]["uses"],
            json!(4),
            "the decks that play it"
        );
        assert_eq!(backend.transactions, 1, "one transaction");
        assert_eq!(backend.rows[0].name, "Borsalino");
        assert_eq!(backend.rows[0].image, "https://cdn.pokoin.com/12.webp");

        let twice = pass(&mut backend, "one_piece", true)
            .await
            .expect("the pass after it");
        assert_eq!(twice["written"], json!(0));
        assert_eq!(twice["counts"]["stays"]["cards"], json!(1));
        assert_eq!(twice["openCards"].as_array().map(Vec::len), Some(0));
    }

    #[tokio::test]
    async fn a_missing_row_is_written_and_found_again() {
        let mut backend = fake(vec![printing(12, "Borsalino", "EB04-058")]);
        backend.asked = vec![ask("EB04", "058", "Borsalino", 2)];
        let once = pass(&mut backend, "one_piece", true)
            .await
            .expect("a row to insert");
        assert_eq!(once["counts"]["inserted"]["cards"], json!(1));
        assert_eq!(backend.rows.len(), 1);
        assert_eq!(backend.rows[0].id, "one_piece:eb04-058");
        let twice = pass(&mut backend, "one_piece", true)
            .await
            .expect("the row is there");
        assert_eq!(twice["counts"]["stays"]["cards"], json!(1));
        assert_eq!(twice["written"], json!(0));
    }

    #[tokio::test]
    async fn a_catalog_that_cannot_be_read_answers_for_its_game_only() {
        let mut backend = fake(Vec::new());
        backend.broken = true;
        let error = pass(&mut backend, "one_piece", true)
            .await
            .expect_err("the catalog is gone");
        assert!(error.to_string().contains("not configured"), "{error}");
        assert_eq!(backend.transactions, 0);
    }

    #[tokio::test]
    async fn the_line_lists_open_cards_of_the_most_played() {
        let mut backend = fake(vec![printing(12, "Borsalino", "EB04-058")]);
        backend.asked = vec![
            ask("EB04", "058", "Borsalino", 9),
            ask("OP14", "020", "Who", 3),
        ];
        let line = pass(&mut backend, "one_piece", false)
            .await
            .expect("a dry run");
        assert_eq!(line["game"], json!("one_piece"));
        assert_eq!(line["cards"], json!(2));
        assert_eq!(line["counts"]["notFound"]["cards"], json!(1));
        assert_eq!(
            line["openCards"][0]["set"],
            json!("OP14"),
            "the card no catalog has"
        );
        assert_eq!(line["correctedCards"].as_array().map(Vec::len), Some(0));
    }
}
