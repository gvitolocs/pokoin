//! `job competitive-link-cards [--game=<id>|all] [--apply]`
//!
//! The rules below are Pokémon's; the other games have theirs in `games`.
//!
//! Gives every card of a tournament deck its card in the catalog. A deck names
//! a card by set code and number; `limitless_public_cards` carries the link,
//! and a card without one shows no price and asks the seller for a match. The
//! job finds the catalog card with the same set and number, and links it only
//! when the names say the same card, whatever way each side writes it. A basic
//! energy is the same card in every set, so one we do not have gets the newest
//! plain printing. The scraper links by name with the set or the number, so a
//! link can name another printing (Lumineon V 40 as the ultra rare 156): such a
//! link is corrected when the right card is there, and every other link stays.
//! What stays open is listed. A dry run unless `--apply`.
mod games;

use super::{read_pool, writer_pool, Options};
use anyhow::{bail, Result};
use serde_json::json;
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap};

/// Set codes of the decks whose set has another code with us, no code, or whose
/// code names another product with us (`XY`, `SF`). These go first.
const DECK_SETS: [(&str, &str); 21] = [
    ("30c", "30th Celebration"),
    ("asr", "Astral Radiance"),
    ("bwp", "BW Black Star Promos"),
    ("cel", "Celebrations"),
    ("cin", "Crimson Invasion"),
    ("cl", "Call of Legends"),
    ("dlr", "Delta Reign"),
    ("e2", "Aquapolis"),
    ("hs", "HeartGold & SoulSilver"),
    ("lor", "Lost Origin"),
    ("mep", "MEP Black Star Promos"),
    ("pgo", "Pokémon TCG: Pokémon GO"),
    ("sf", "Stormfront"),
    ("smp", "SM Black Star Promos"),
    ("sp", "SWSH Black Star Promos"),
    ("svp", "SV Black Star Promos"),
    ("tm", "Triumphant"),
    ("ud", "Undaunted"),
    ("xy", "XY"),
    ("xyp", "XY Black Star Promos"),
    ("dpp", "DP Black Star Promos"),
];
/// Promo sets write their letters into the number (`Holo Promo | SM43`, `SVP 182`).
const PROMOS: &str = "Black Star Promos";
/// Where the newest plain basic energies are.
const ENERGY_SET: &str = "Mega Evolution Energies";
/// Energy types and the letter some names have instead.
const TYPES: [(&str, &str); 9] = [
    ("grass", "g"),
    ("fire", "r"),
    ("water", "w"),
    ("lightning", "l"),
    ("psychic", "p"),
    ("fighting", "f"),
    ("darkness", "d"),
    ("metal", "m"),
    ("fairy", "y"),
];
/// How many open cards a run lists, those in most decks first.
const LISTED: usize = 40;

/// The set and number as the deck page joins them (`market/competitive.rs`):
/// capitals, and no zeros in front. An archetype card without a name has its set
/// and number as the name.
const DECK_CARDS_SQL: &str = "
  with wanted as (
    select set_code, collector_number, card_name as name
    from public.limitless_public_decklist_cards where game_id = 'pokemon'
    union all
    select set_code, collector_number, display_name
    from public.limitless_public_deck_core_cards where game_id = 'pokemon'
  ), cards as (
    select upper(set_code) as set_code, regexp_replace(collector_number, '^0+', '') as collector_number,
           coalesce(min(name) filter (where name <> set_code || ' ' || collector_number), '') as name,
           count(*) as uses
    from wanted where set_code <> '' and collector_number <> ''
    group by 1, 2
  )
  select cards.*, linked.marketplace_card_id as current from cards
  left join (
    select upper(set_code) as set_code, normalized_number, max(marketplace_card_id) as marketplace_card_id
    from public.limitless_public_cards where game_id = 'pokemon' group by 1, 2
  ) linked on linked.set_code = cards.set_code and linked.normalized_number = cards.collector_number
  order by cards.uses desc, cards.set_code, cards.collector_number";

const SETS_SQL: &str = "
  select lower(code) as code, name from public.cardtrader_pokemon_expansions
  where kind = 'official' and lower(code) = any($1) order by expansion_id";

const CARDS_SQL: &str = "
  select card_id, name, set_name, card_number, coalesce(version, '') as version
  from public.marketplace_cards where set_name = any($1) or card_id = any($2) order by card_id";

const UPDATE_SQL: &str = "
  update public.limitless_public_cards
  set marketplace_card_id = $3, marketplace_path = null, updated_at = now()
  where game_id = 'pokemon' and upper(set_code) = $1 and normalized_number = $2
    and marketplace_card_id is not distinct from $4";

const INSERT_SQL: &str = "
  insert into public.limitless_public_cards
    (card_id, set_code, collector_number, normalized_number, name, marketplace_card_id, raw, game_id)
  values (lower($1 || '-' || $2), $1, $2, $2, $4, $3,
          '{\"linkedBy\":\"competitive-link-cards\"}'::jsonb, 'pokemon')
  on conflict (card_id) do nothing";

#[derive(Debug, sqlx::FromRow)]
struct DeckCard {
    set_code: String,
    collector_number: String,
    name: String,
    uses: i64,
    /// The catalog card it is linked to now.
    current: Option<i64>,
}

#[derive(Clone, Debug, sqlx::FromRow)]
struct Card {
    card_id: i64,
    name: String,
    set_name: String,
    card_number: String,
    version: String,
}

impl Card {
    /// Neither a holo pattern nor a promo of the same number.
    fn is_plain(&self) -> bool {
        !self.card_number.contains('|')
            && (self.version.is_empty() || self.version == self.card_number)
    }
}

#[derive(Debug, PartialEq)]
enum Found {
    /// The link it has is right, or nothing proves it wrong.
    Stays,
    Card(i64),
    NameDiffers(String),
    Nothing,
}

/// `Holo Rare | 004/165` and `4` are one number: what stands after the last bar
/// and before the slash, without leading zeros.
fn number(text: &str) -> String {
    let part = text.rsplit('|').next().unwrap_or(text);
    let part = part.split('/').next().unwrap_or(part).trim().to_uppercase();
    let digits = part.trim_start_matches(|c: char| !c.is_ascii_digit());
    let prefix = &part[..part.len() - digits.len()];
    let short = digits.trim_start_matches('0');
    if digits.is_empty() || !short.starts_with(|c: char| c.is_ascii_digit()) {
        return part;
    }
    format!("{}{short}", prefix.trim())
}

/// The words that say which card it is: no signs, no accents, no level, no
/// "Prism Star" (written `◇` too), and energy types as their letter.
fn name_words(name: &str) -> Vec<String> {
    let plain: String = name
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'é' | 'è' | 'ê' => 'e',
            'á' | 'à' => 'a',
            'ü' => 'u',
            'ö' => 'o',
            c if c.is_alphanumeric() => c,
            '\'' | '’' => '\u{0}',
            _ => ' ',
        })
        .filter(|c| *c != '\u{0}')
        .collect();
    let mut words: Vec<String> = Vec::new();
    let mut parts = plain.split_whitespace().peekable();
    while let Some(word) = parts.next() {
        let level = word
            .strip_prefix("lv")
            .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()));
        if level {
            if word == "lv"
                && parts
                    .peek()
                    .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
            {
                parts.next();
            }
            continue;
        }
        if word == "prism" {
            parts.next_if(|next| *next == "star");
            continue;
        }
        let letter = TYPES.iter().find(|(name, _)| *name == word);
        words.push(letter.map_or(word, |(_, letter)| letter).to_string());
    }
    words
}

/// Both names say the same card. The catalog may add who is on it: `Boss's Orders - Ghetsis`.
fn same_name(deck: &str, catalog: &str) -> bool {
    let wanted = name_words(deck).concat();
    let bare = catalog.split(" - ").next().unwrap_or(catalog);
    !wanted.is_empty()
        && (name_words(catalog).concat() == wanted || name_words(bare).concat() == wanted)
}

/// `Fire Energy` and `Basic Fire Energy` as the catalog's `Basic Fire Energy`.
fn basic_energy(name: &str) -> Option<String> {
    let words = name.to_lowercase();
    let kind = words
        .strip_prefix("basic ")
        .unwrap_or(&words)
        .strip_suffix(" energy")?;
    TYPES
        .iter()
        .any(|(name, _)| *name == kind)
        .then(|| format!("basic {kind} energy"))
}

/// The number of a catalog card as a deck writes it: a promo loses its letters.
fn card_number(card: &Card) -> String {
    let number = number(&card.card_number);
    if !card.set_name.ends_with(PROMOS) {
        return number;
    }
    let digits = number.trim_start_matches(|c: char| !c.is_ascii_digit());
    match digits.trim_start_matches('0') {
        "" => number,
        short => short.to_string(),
    }
}

struct Catalog {
    /// Set names per lower-case deck code.
    sets: HashMap<String, Vec<String>>,
    cards: HashMap<(String, String), Vec<Card>>,
    by_id: HashMap<i64, Card>,
}

impl Catalog {
    fn new(sets: HashMap<String, Vec<String>>, cards: Vec<Card>) -> Self {
        let by_id = cards
            .iter()
            .map(|card| (card.card_id, card.clone()))
            .collect();
        let mut by_number: HashMap<(String, String), Vec<Card>> = HashMap::new();
        for card in cards {
            let key = (card.set_name.clone(), card_number(&card));
            by_number.entry(key).or_default().push(card);
        }
        for cards in by_number.values_mut() {
            cards.sort_by_key(|card| (!card.is_plain(), card.card_id));
        }
        Self {
            sets,
            cards: by_number,
            by_id,
        }
    }

    fn find(&self, deck: &DeckCard) -> Found {
        let number = number(&deck.collector_number);
        let code = deck.set_code.to_lowercase();
        let sets = self.sets.get(&code).map(Vec::as_slice).unwrap_or_default();
        let printings = || {
            sets.iter()
                .filter_map(|set| self.cards.get(&(set.clone(), number.clone())))
                .flatten()
        };
        let same: Vec<i64> = printings()
            .filter(|card| same_name(&deck.name, &card.name))
            .map(|card| card.card_id)
            .collect();
        if deck.current.is_some_and(|current| same.contains(&current)) {
            return Found::Stays;
        }
        if let Some(card) = same.first() {
            return Found::Card(*card);
        }
        if let Some(energy) = basic_energy(&deck.name).and_then(|name| self.newest_energy(&name)) {
            let current = deck.current.and_then(|current| self.by_id.get(&current));
            let fine = current.is_some_and(|card| {
                card.is_plain() && sets.contains(&card.set_name) || card.card_id == energy
            });
            return if fine {
                Found::Stays
            } else {
                Found::Card(energy)
            };
        }
        if deck.current.is_some() {
            return Found::Stays;
        }
        let other = printings().next();
        other.map_or(Found::Nothing, |card| Found::NameDiffers(card.name.clone()))
    }

    /// The first plain printing of a basic energy in the newest energy set.
    fn newest_energy(&self, name: &str) -> Option<i64> {
        self.by_id
            .values()
            .filter(|card| card.set_name == ENERGY_SET && card.is_plain())
            .filter(|card| card.name.to_lowercase() == name)
            .map(|card| card.card_id)
            .min()
    }
}

async fn catalog(pool: &PgPool, deck: &[DeckCard]) -> Result<Catalog> {
    let codes: Vec<String> = deck
        .iter()
        .map(|card| card.set_code.to_lowercase())
        .collect();
    let mut sets: HashMap<String, Vec<String>> = HashMap::new();
    for (code, name) in DECK_SETS {
        sets.insert(code.to_string(), vec![name.to_string()]);
    }
    let rows: Vec<(String, String)> = sqlx::query_as(SETS_SQL)
        .bind(&codes)
        .fetch_all(pool)
        .await?;
    for (code, name) in rows {
        if !DECK_SETS.iter().any(|(own, _)| *own == code) {
            sets.entry(code).or_default().push(name);
        }
    }
    let mut names: Vec<String> = sets.values().flatten().cloned().collect();
    names.push(ENERGY_SET.to_string());
    let linked: Vec<i64> = deck.iter().filter_map(|card| card.current).collect();
    let cards = sqlx::query_as(CARDS_SQL)
        .bind(&names)
        .bind(&linked)
        .fetch_all(pool)
        .await?;
    Ok(Catalog::new(sets, cards))
}

/// Writes the links in one transaction and answers how many rows changed. A row
/// whose link changed since the job read it is left alone.
async fn write(pool: &PgPool, links: &[(&DeckCard, i64)]) -> Result<u64> {
    let mut tx = pool.begin().await?;
    let mut written = 0;
    for (deck, card) in links {
        let updated = sqlx::query(UPDATE_SQL)
            .bind(&deck.set_code)
            .bind(&deck.collector_number)
            .bind(card)
            .bind(deck.current)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        written += updated;
        if updated == 0 && deck.current.is_none() {
            written += sqlx::query(INSERT_SQL)
                .bind(&deck.set_code)
                .bind(&deck.collector_number)
                .bind(card)
                .bind(&deck.name)
                .execute(&mut *tx)
                .await?
                .rows_affected();
        }
    }
    tx.commit().await?;
    Ok(written)
}

/// What a run found, per kind: cards, and how often decks play them.
#[derive(Default)]
struct Report {
    counts: BTreeMap<&'static str, [i64; 2]>,
    open: Vec<serde_json::Value>,
    corrected: Vec<serde_json::Value>,
}

impl Report {
    fn add(&mut self, deck: &DeckCard, found: &Found, catalog: &Catalog) {
        let kind = match found {
            Found::Stays => "stays",
            Found::Card(_) if deck.current.is_some() => "corrected",
            Found::Card(_) => "linked",
            Found::NameDiffers(_) => "nameDiffers",
            Found::Nothing => "notFound",
        };
        let count = self.counts.entry(kind).or_default();
        count[0] += 1;
        count[1] += deck.uses;
        let card = |id: Option<i64>| {
            id.and_then(|id| catalog.by_id.get(&id))
                .map(|card| format!("{} ({}, {})", card.name, card.set_name, card.card_number))
        };
        let mut line = json!({
            "set": deck.set_code, "number": deck.collector_number, "name": deck.name, "uses": deck.uses,
        });
        match found {
            Found::Card(id) if deck.current.is_some() && self.corrected.len() < LISTED => {
                line["from"] = json!(card(deck.current));
                line["to"] = json!(card(Some(*id)));
                self.corrected.push(line);
            }
            Found::NameDiffers(name) if self.open.len() < LISTED => {
                line["catalogName"] = json!(name);
                self.open.push(line);
            }
            Found::Nothing if self.open.len() < LISTED => self.open.push(line),
            _ => {}
        }
    }
}

/// What `--game` asks for: whether Pokémon is in it, and which other games.
fn scope(game: &str) -> Option<(bool, Vec<&'static str>)> {
    match game {
        "pokemon" => Some((true, Vec::new())),
        "all" => Some((true, games::GAMES.to_vec())),
        other => {
            let game = games::GAMES.iter().find(|game| **game == other)?;
            Some((false, vec![*game]))
        }
    }
}

pub(super) async fn run(options: &Options) -> Result<()> {
    let asked = options.game.as_deref().unwrap_or("pokemon");
    let Some((with_pokemon, others)) = scope(asked) else {
        bail!(
            "no deck cards for {asked}; --game=all, pokemon or one of {}",
            games::GAMES.join(", ")
        );
    };
    if with_pokemon {
        pokemon(options).await?;
    }
    if others.is_empty() {
        return Ok(());
    }
    let db = pokoin_external::db::DbPools::from_env(2).await?;
    let mut failed = Vec::new();
    for game in others {
        match games::run(&db, game, options.apply).await {
            Ok(line) => println!("{line}"),
            Err(error) => {
                println!(
                    "{}",
                    json!({ "job": "competitive-link-cards", "game": game, "error": error.to_string() })
                );
                failed.push(game);
            }
        }
    }
    if !failed.is_empty() {
        bail!("no answer for {}", failed.join(", "));
    }
    Ok(())
}

async fn pokemon(options: &Options) -> Result<()> {
    let read = read_pool().await?;
    let deck: Vec<DeckCard> = sqlx::query_as(DECK_CARDS_SQL).fetch_all(&read).await?;
    let catalog = catalog(&read, &deck).await?;
    let mut links: Vec<(&DeckCard, i64)> = Vec::new();
    let mut report = Report::default();
    for card in &deck {
        let found = catalog.find(card);
        report.add(card, &found, &catalog);
        if let Found::Card(id) = found {
            links.push((card, id));
        }
    }
    let written = if options.apply && !links.is_empty() {
        write(&writer_pool(&read).await?, &links).await?
    } else {
        0
    };
    let counts: BTreeMap<&str, serde_json::Value> = report
        .counts
        .iter()
        .map(|(kind, [cards, uses])| (*kind, json!({ "cards": cards, "uses": uses })))
        .collect();
    println!(
        "{}",
        json!({
            "job": "competitive-link-cards", "apply": options.apply, "cards": deck.len(),
            "counts": counts, "written": written,
            "openCards": report.open, "correctedCards": report.corrected,
        })
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(card_id: i64, name: &str, set: &str, number: &str) -> Card {
        Card {
            card_id,
            name: name.into(),
            set_name: set.into(),
            card_number: number.into(),
            version: number.into(),
        }
    }

    fn deck(set: &str, number: &str, name: &str, current: Option<i64>) -> DeckCard {
        DeckCard {
            set_code: set.into(),
            collector_number: number.into(),
            name: name.into(),
            uses: 1,
            current,
        }
    }

    #[test]
    fn numbers_of_both_sides_read_the_same() {
        for (text, want) in [
            ("127/131", "127"),
            ("Holo Rare | 004/165", "4"),
            ("4", "4"),
            ("160/SV-P", "160"),
            ("RC24", "RC24"),
            ("TG05/TG30", "TG5"),
            ("Cosmos Holo | SVE003", "SVE3"),
            ("L", "L"),
            ("000", "000"),
        ] {
            assert_eq!(number(text), want, "{text}");
        }
    }

    #[test]
    fn names_written_in_two_ways_are_one_card() {
        for (deck, catalog) in [
            ("Boss's Orders", "Boss's Orders - Ghetsis"),
            ("Ditto Prism Star", "Ditto ◇ Prism Star"),
            ("Beast Energy Prism Star", "Beast Energy ◇ Prism"),
            (
                "Super Boost Energy Prism Star",
                "Super Boost Energy◇ Prism Star",
            ),
            ("Speed Lightning Energy", "Speed (L) Energy"),
            ("Fairy Charm Psychic", "Fairy Charm P"),
            ("Uxie", "Uxie Lv.55"),
            ("Celebi & Venusaur-GX", "Celebi & Venusaur GX"),
            ("Pokemon Catcher", "Pokémon Catcher"),
        ] {
            assert!(same_name(deck, catalog), "{deck} / {catalog}");
        }
        for (deck, catalog) in [
            ("Solgaleo-GX", "M Mawile EX"),
            ("Unit Energy GRW", "Unit Energy GFW"),
            ("Xerneas-EX", "Xerneas BREAK"),
            ("Mew", "Mewtwo"),
            ("Mew", "Mew ex"),
        ] {
            assert!(!same_name(deck, catalog), "{deck} / {catalog}");
        }
    }

    fn catalog() -> Catalog {
        let sets = [
            ("pal", "Paldea Evolved"),
            ("smp", "SM Black Star Promos"),
            ("sum", "Sun & Moon"),
        ];
        Catalog::new(
            sets.iter()
                .map(|(code, name)| (code.to_string(), vec![name.to_string()]))
                .collect(),
            vec![
                card(1, "Iono", "Paldea Evolved", "Cosmos Holo | 185/193"),
                card(9, "Iono", "Paldea Evolved", "185/193"),
                card(
                    8,
                    "Iono",
                    "Paldea Evolved",
                    "Special Illustration Rare | 269/193",
                ),
                card(3, "Tapu Koko", "SM Black Star Promos", "Holo Promo | SM30"),
                card(7, "Basic Fire Energy", ENERGY_SET, "MEE 002"),
                card(6, "Basic Fire Energy", ENERGY_SET, "Reverse Holo | MEE 002"),
                card(4, "Fire Energy", "Sun & Moon", "2017"),
                card(5, "Fire Energy", "Sun & Moon", "Gold Secret Rare | 162/149"),
            ],
        )
    }

    #[test]
    fn a_deck_card_finds_its_plain_printing() {
        let find = |set, number, name| catalog().find(&deck(set, number, name, None));
        assert_eq!(find("PAL", "185", "Iono"), Found::Card(9));
        assert_eq!(find("SMP", "30", "Tapu Koko"), Found::Card(3));
        assert_eq!(find("SVE", "2", "Fire Energy"), Found::Card(7));
        assert_eq!(
            find("PAL", "185", "Judge"),
            Found::NameDiffers("Iono".into())
        );
        assert_eq!(find("PAL", "185", ""), Found::NameDiffers("Iono".into()));
        assert_eq!(find("PAL", "1", "Judge"), Found::Nothing);
        assert_eq!(find("XXX", "1", "Double Turbo Energy"), Found::Nothing);
    }

    #[test]
    fn only_a_link_proven_wrong_is_corrected() {
        let find =
            |set, number, name, current| catalog().find(&deck(set, number, name, Some(current)));
        assert_eq!(
            find("PAL", "185", "Iono", 8),
            Found::Card(9),
            "the other printing"
        );
        assert_eq!(
            find("PAL", "185", "Iono", 1),
            Found::Stays,
            "a pattern of the same number"
        );
        assert_eq!(
            find("PAL", "77", "Judge", 1),
            Found::Stays,
            "no right card to name"
        );
        assert_eq!(find("XXX", "77", "Judge", 1), Found::Stays);
        assert_eq!(
            find("SUM", "R", "Fire Energy", 4),
            Found::Stays,
            "plain, and of its set"
        );
        assert_eq!(
            find("SUM", "R", "Fire Energy", 5),
            Found::Card(7),
            "the gold one"
        );
        assert_eq!(find("MEE", "10", "Fire Energy", 7), Found::Stays);
    }
}
