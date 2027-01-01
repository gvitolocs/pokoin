//! Per-game mapping from TCGCSV `ext*` columns to `deck_card_facts` rows.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::csv::Product;
use super::matching::{
    base_number, catalog_base_number, clean_card_name, normalize_name, product_display_name,
};

/// Normalized playable card facts for one row of `deck_card_facts`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fact {
    pub rule_key: String,
    pub rule_name: String,
    pub kind: String,
    /// Decimal text stored into PostgreSQL `numeric`, `None` when absent.
    pub cost: Option<String>,
    pub colors: Vec<String>,
    pub stats: Value,
}

/// Cards that never belong in a deck (tokens, markers, DON!!, planes, etc.).
pub fn is_not_deck_card(game: &str, product: &Product) -> bool {
    let raw = if game == "magic" {
        product.ext_str("extSubType")
    } else if game == "vanguard" && !product.ext_str("extUnit").is_empty() {
        product.ext_str("extUnit")
    } else {
        product.ext_str("extCardType")
    };
    let lower = raw.to_ascii_lowercase();
    if [
        "token",
        "marker",
        "don!!",
        "ex base",
        "ex resource",
        "crest",
        "evolution point",
        "imaginary gift",
        "macro",
        "boon",
    ]
    .iter()
    .any(|word| lower.contains(word))
    {
        return true;
    }
    if game == "magic" {
        return lower.split(|c: char| !c.is_ascii_alphabetic()).any(|w| {
            matches!(
                w,
                "plane" | "scheme" | "phenomenon" | "dungeon" | "emblem" | "token"
            )
        });
    }
    false
}

/// Dispatch to the mapping function for `game`.
pub fn map_product(game: &str, product: &Product, fallback_number: &str) -> Fact {
    let mut fact = match game {
        "pokemon" => map_pokemon(product),
        "one_piece" => map_one_piece(product, fallback_number),
        "riftbound" => map_riftbound(product),
        "magic" => map_magic(product),
        "yugioh" => map_yugioh(product),
        "lorcana" => map_lorcana(product),
        "flesh_and_blood" => map_flesh_and_blood(product),
        "digimon" => map_digimon(product, fallback_number),
        "dragon_ball_super" => map_dragon_ball_super(product, fallback_number),
        "vanguard" => map_vanguard(product),
        "star_wars" => map_star_wars(product),
        "union_arena" => map_union_arena(product, fallback_number),
        "gundam" => map_gundam(product, fallback_number),
        "sorcery" => map_sorcery(product),
        "final_fantasy" => map_final_fantasy(product, fallback_number),
        "shadowverse_evolve" => map_shadowverse_evolve(product),
        "grand_archive" => map_grand_archive(product),
        "weiss_schwarz" => map_weiss_schwarz(product),
        _ => map_generic(product),
    };
    if fact.kind.is_empty() {
        if let Value::Object(map) = &mut fact.stats {
            map.insert("unknown".to_string(), Value::Bool(true));
        }
    }
    fact
}

fn clean_rule_name(product: &Product) -> String {
    let raw = clean_card_name(product_display_name(product), product.ext_str("extNumber"));
    if raw.is_empty() {
        product_display_name(product).trim().to_string()
    } else {
        raw
    }
}

fn rule_key_number(product: &Product, fallback_number: &str, rule_name: &str) -> String {
    let from_ext = base_number(product.ext_str("extNumber"));
    if !from_ext.is_empty() {
        return from_ext;
    }
    let from_catalog = catalog_base_number(fallback_number);
    if !from_catalog.is_empty() {
        return from_catalog;
    }
    normalize_name(rule_name)
}

fn split_list(raw: &str) -> Vec<String> {
    raw.split([';', ',', '/'])
        .map(str::trim)
        .filter(|s| !s.is_empty() && !is_placeholder(s))
        .map(ToOwned::to_owned)
        .collect()
}

const POKEMON_TYPES: [&str; 11] = [
    "Colorless",
    "Darkness",
    "Dragon",
    "Fairy",
    "Fighting",
    "Fire",
    "Grass",
    "Lightning",
    "Metal",
    "Psychic",
    "Water",
];

/// The energy types of a Pokemon card. Two types may stand in one cell with only a space between them, older rows use other
/// words for the same type, and words that are no type are left out.
fn pokemon_types(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in raw.split(|c: char| !c.is_alphabetic()) {
        let word = match word {
            "Dark" => "Darkness",
            "Electric" => "Lightning",
            other => other,
        };
        if POKEMON_TYPES.contains(&word) && !out.iter().any(|t| t == word) {
            out.push(word.to_string());
        }
    }
    out
}

/// The attribute of a Yu-Gi-Oh! monster in one spelling. Spell and Trap stand in the same column but are kinds, not attributes.
fn yugioh_attributes(raw: &str) -> Vec<String> {
    const ATTRIBUTES: [&str; 7] = ["Dark", "Divine", "Earth", "Fire", "Light", "Water", "Wind"];
    split_list(raw)
        .iter()
        .filter_map(|word| ATTRIBUTES.iter().find(|a| a.eq_ignore_ascii_case(word)))
        .map(|a| (*a).to_string())
        .collect()
}

fn is_placeholder(s: &str) -> bool {
    let lower = s.trim().to_ascii_lowercase();
    lower.is_empty() || matches!(lower.as_str(), "-" | "n/a" | "none" | "null")
}

/// Extract a numeric decimal string suitable for Postgres `numeric`.
fn parse_numeric(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if is_placeholder(trimmed) {
        return None;
    }
    if let Ok(val) = trimmed.parse::<f64>() {
        if val.is_finite() {
            return Some(format_clean_num(val, trimmed));
        }
    }
    let extracted: String = trimmed
        .chars()
        .skip_while(|c| !c.is_ascii_digit() && *c != '-')
        .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-')
        .collect();
    if extracted.is_empty() || extracted == "-" || extracted == "." {
        return None;
    }
    let val = extracted.parse::<f64>().ok()?;
    val.is_finite().then(|| format_clean_num(val, &extracted))
}

fn format_clean_num(val: f64, raw: &str) -> String {
    if raw.contains('.') && val.fract() != 0.0 {
        raw.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        format!("{}", val.trunc() as i64)
    }
}

fn parse_int(raw: &str) -> Option<i64> {
    let trimmed = raw.trim();
    if is_placeholder(trimmed) {
        return None;
    }
    let extracted: String = trimmed
        .chars()
        .skip_while(|c| !c.is_ascii_digit() && *c != '-')
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    if extracted.is_empty() || extracted == "-" {
        return None;
    }
    extracted.parse::<i64>().ok()
}

fn insert_int(map: &mut Map<String, Value>, key: &str, raw: &str) {
    if let Some(n) = parse_int(raw) {
        map.insert(key.to_string(), Value::from(n));
    }
}

fn insert_str(map: &mut Map<String, Value>, key: &str, raw: &str) {
    let trimmed = raw.trim();
    if !is_placeholder(trimmed) {
        map.insert(key.to_string(), Value::from(trimmed));
    }
}

fn pokemon_rule_key(rule_name: &str, kind: &str, product: &Product) -> String {
    let norm = normalize_name(rule_name);
    // Trainer and Energy reprints can differ in wording and still count as one card.
    if kind == "trainer" || kind == "energy" {
        return norm;
    }
    let mut hasher = Sha256::new();
    hasher.update(norm.as_bytes());
    let hp = product.ext_str("extHP").trim().to_ascii_lowercase();
    let stage = collapse_ws(product.ext_str("extStage")).to_ascii_lowercase();
    hasher.update(b"\nhp=");
    hasher.update(hp.as_bytes());
    hasher.update(b"\nstage=");
    hasher.update(stage.as_bytes());
    for (k, v) in &product.ext {
        if !k.to_ascii_lowercase().starts_with("extattack") {
            continue;
        }
        // Only the attack header before `<` or a line break identifies the attack.
        let head = v.split(['<', '\n', '\r']).next().unwrap_or(v);
        let folded = collapse_ws(head).to_ascii_lowercase();
        if !folded.is_empty() {
            hasher.update(b"\n");
            hasher.update(k.to_ascii_lowercase().as_bytes());
            hasher.update(b"=");
            hasher.update(folded.as_bytes());
        }
    }
    let digest = hasher.finalize();
    format!("pkm:{}", hex::encode(&digest[..8]))
}

fn collapse_ws(input: &str) -> String {
    input.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn map_pokemon(product: &Product) -> Fact {
    let rule_name = clean_rule_name(product);
    let raw_type = product.ext_str("extCardType").trim();
    let lower_type = raw_type.to_ascii_lowercase();
    let mut stats = Map::new();
    let mut colors = Vec::new();
    let mut tags: Vec<String> = Vec::new();
    let kind;

    if lower_type.is_empty() {
        kind = String::new();
    } else if lower_type.contains("energy") {
        kind = "energy".to_string();
        if lower_type.contains("basic") || rule_name.to_ascii_lowercase().starts_with("basic ") {
            stats.insert("basic".to_string(), Value::Bool(true));
        }
        if lower_type != "energy" && lower_type != "basic energy" {
            insert_str(&mut stats, "subtype", raw_type);
        }
    } else if matches!(
        lower_type.as_str(),
        "supporter" | "item" | "stadium" | "tool" | "pokemon tool" | "trainer"
    ) || lower_type.starts_with("trainer")
    {
        kind = "trainer".to_string();
        if let Some((_, sub)) = raw_type.split_once('-') {
            insert_str(&mut stats, "subtype", &sub.trim().to_ascii_lowercase());
        } else if lower_type != "trainer" {
            insert_str(&mut stats, "subtype", &lower_type);
        }
    } else {
        kind = "pokemon".to_string();
        insert_str(&mut stats, "type", raw_type);
        colors = pokemon_types(raw_type);
    }
    insert_str(&mut stats, "stage", product.ext_str("extStage"));
    insert_int(&mut stats, "hp", product.ext_str("extHP"));

    if product
        .ext_str("extRarity")
        .to_ascii_lowercase()
        .contains("ace spec")
    {
        tags.push("ace spec".to_string());
    }
    if rule_name.to_ascii_lowercase().starts_with("radiant ") {
        tags.push("radiant".to_string());
    }
    push_tags(&mut stats, tags);

    let rule_key = pokemon_rule_key(&rule_name, &kind, product);
    Fact {
        rule_key,
        rule_name,
        kind,
        cost: None,
        colors,
        stats: Value::Object(stats),
    }
}

fn push_tags(stats: &mut Map<String, Value>, mut tags: Vec<String>) {
    tags.retain(|t| !t.trim().is_empty());
    let mut seen = Vec::new();
    for tag in tags {
        let lower = tag.trim().to_ascii_lowercase();
        if !seen.contains(&lower) {
            seen.push(lower);
        }
    }
    if seen.is_empty() {
        return;
    }
    if let Some(Value::Array(existing)) = stats.get_mut("tags") {
        for tag in seen {
            if !existing.iter().any(|v| v.as_str() == Some(tag.as_str())) {
                existing.push(Value::String(tag));
            }
        }
    } else {
        stats.insert(
            "tags".to_string(),
            Value::Array(seen.into_iter().map(Value::String).collect()),
        );
    }
}

fn map_one_piece(product: &Product, fallback_number: &str) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = rule_key_number(product, fallback_number, &rule_name);
    let mut stats = Map::new();
    insert_int(&mut stats, "power", product.ext_str("extPower"));
    insert_int(&mut stats, "life", product.ext_str("extLife"));
    insert_int(&mut stats, "counter", product.ext_str("extCounterplus"));

    Fact {
        rule_key,
        rule_name,
        kind: product.ext_str("extCardType").trim().to_ascii_lowercase(),
        cost: parse_numeric(product.ext_str("extCost")),
        colors: product
            .ext_str("extColor")
            .split(';')
            .map(str::trim)
            .filter(|s| !is_placeholder(s))
            .map(ToOwned::to_owned)
            .collect(),
        stats: Value::Object(stats),
    }
}

fn map_riftbound(product: &Product) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = normalize_name(&rule_name);
    let mut stats = Map::new();
    let mut tags = split_list(product.ext_str("extTag"));
    let mut kind = String::new();

    for part in product.ext_str("extCardType").split([';', '/']) {
        let lower = collapse_ws(part).to_ascii_lowercase();
        if is_placeholder(&lower) {
            continue;
        }
        if let Some(rest) = lower.strip_prefix("champion ") {
            tags.push("champion".to_string());
            if kind.is_empty() {
                kind = rest.trim().to_string();
            }
        } else if let Some(rest) = lower.strip_prefix("signature ") {
            tags.push("signature".to_string());
            if kind.is_empty() {
                kind = rest.trim().to_string();
            }
        } else if kind.is_empty() {
            kind = lower;
        } else {
            tags.push(lower);
        }
    }

    insert_int(&mut stats, "powerCost", product.ext_str("extPowerCost"));
    insert_int(&mut stats, "might", product.ext_str("extMight"));
    push_tags(&mut stats, tags);

    Fact {
        rule_key,
        rule_name,
        kind,
        cost: parse_numeric(product.ext_str("extEnergyCost")),
        colors: split_list(product.ext_str("extDomain")),
        stats: Value::Object(stats),
    }
}

fn map_magic(product: &Product) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = normalize_name(&rule_name);
    let type_line = product.ext_str("extSubType").trim();
    let mut stats = Map::new();
    insert_str(&mut stats, "typeLine", type_line);

    let (left, right) = if let Some(pair) = type_line.split_once('—') {
        (pair.0.trim(), Some(pair.1.trim()))
    } else if let Some(pair) = type_line.split_once('–') {
        (pair.0.trim(), Some(pair.1.trim()))
    } else if let Some(pair) = type_line.split_once(" - ") {
        (pair.0.trim(), Some(pair.1.trim()))
    } else {
        (type_line, None)
    };

    let known_supertypes = ["basic", "legendary", "snow", "world", "ongoing"];
    let priority_types = [
        "planeswalker",
        "battle",
        "creature",
        "instant",
        "sorcery",
        "artifact",
        "enchantment",
        "land",
        "kindred",
        "conspiracy",
        "plane",
        "phenomenon",
        "scheme",
        "vanguard",
        "dungeon",
    ];
    let mut supertypes = Vec::new();
    let mut types = Vec::new();
    for word in left.split_whitespace() {
        let lower = word.to_ascii_lowercase();
        if known_supertypes.contains(&lower.as_str()) {
            supertypes.push(word.to_string());
        } else {
            types.push(lower);
        }
    }
    if !supertypes.is_empty() {
        stats.insert(
            "supertypes".to_string(),
            Value::Array(supertypes.into_iter().map(Value::String).collect()),
        );
    }
    if let Some(sub) = right.filter(|s| !is_placeholder(s)) {
        stats.insert("subtypes".to_string(), Value::from(sub));
    }
    let kind = priority_types
        .iter()
        .find(|t| types.iter().any(|found| found == *t))
        .map(|t| (*t).to_string())
        .unwrap_or_default();

    Fact {
        rule_key,
        rule_name,
        kind,
        cost: parse_numeric(product.ext_str("extCost")),
        colors: split_list(product.ext_str("extColor")),
        stats: Value::Object(stats),
    }
}

fn map_yugioh(product: &Product) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = normalize_name(&rule_name);
    let card_type = product.ext_str("extCardType").trim();
    let monster_type = product.ext_str("extMonsterType").trim();
    let combined = format!("{} {}", card_type, monster_type).to_ascii_lowercase();

    let kind = if combined.contains("fusion") {
        "fusion"
    } else if combined.contains("synchro") {
        "synchro"
    } else if combined.contains("xyz") {
        "xyz"
    } else if combined.contains("link") {
        "link"
    } else if card_type.to_ascii_lowercase().contains("spell") {
        "spell"
    } else if card_type.to_ascii_lowercase().contains("trap") {
        "trap"
    } else if card_type.to_ascii_lowercase().contains("token") {
        "token"
    } else if !card_type.is_empty() {
        "monster"
    } else {
        ""
    }
    .to_string();

    let mut stats = Map::new();
    insert_str(&mut stats, "cardType", card_type);
    insert_str(&mut stats, "monsterType", monster_type);
    insert_int(&mut stats, "linkRating", product.ext_str("extLinkRating"));

    let mut tags = Vec::new();
    for kw in [
        "tuner",
        "pendulum",
        "effect",
        "normal",
        "continuous",
        "quick-play",
        "field",
        "equip",
        "counter",
        "ritual",
    ] {
        if has_keyword_word(&combined, kw) {
            tags.push(kw.to_string());
        }
    }
    push_tags(&mut stats, tags);

    Fact {
        rule_key,
        rule_name,
        kind,
        cost: None,
        colors: yugioh_attributes(product.ext_str("extAttribute")),
        stats: Value::Object(stats),
    }
}

fn map_lorcana(product: &Product) -> Fact {
    let base_name = clean_rule_name(product);
    let version = product.ext_str("extCharacterVersion").trim();
    let rule_name = if !version.is_empty()
        && !base_name
            .to_ascii_lowercase()
            .contains(&version.to_ascii_lowercase())
    {
        format!("{base_name} - {version}")
    } else {
        base_name
    };
    let rule_key = normalize_name(&rule_name);
    let mut stats = Map::new();
    let ink_raw = product
        .ext_str("extInkwellIcononCard")
        .trim()
        .to_ascii_lowercase();
    if !ink_raw.is_empty() {
        let inkable = matches!(ink_raw.as_str(), "yes" | "true" | "1" | "inkable");
        stats.insert("ink".to_string(), Value::Bool(inkable));
    }
    insert_str(&mut stats, "version", version);
    insert_int(&mut stats, "strength", product.ext_str("extStrength"));
    insert_int(&mut stats, "willpower", product.ext_str("extWillpower"));
    insert_int(&mut stats, "lore", product.ext_str("extLoreValue"));

    Fact {
        rule_key,
        rule_name,
        kind: product.ext_str("extCardType").trim().to_ascii_lowercase(),
        cost: parse_numeric(product.ext_str("extCostInk")),
        colors: split_list(product.ext_str("extInkType")),
        stats: Value::Object(stats),
    }
}

fn map_flesh_and_blood(product: &Product) -> Fact {
    let rule_name = clean_rule_name(product);
    let pitch_raw = product.ext_str("extPitchValue").trim();
    let pitch = parse_int(pitch_raw);
    let rule_key = match pitch {
        Some(p) => format!("{}:{p}", normalize_name(&rule_name)),
        None => normalize_name(&rule_name),
    };
    let colors = match pitch {
        Some(1) => vec!["Red".to_string()],
        Some(2) => vec!["Yellow".to_string()],
        Some(3) => vec!["Blue".to_string()],
        _ => Vec::new(),
    };
    let parts: Vec<String> = product
        .ext_str("extCardType")
        .split([';', '/'])
        .map(str::trim)
        .filter(|s| !is_placeholder(s))
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let kind = parts.first().cloned().unwrap_or_default();
    let extra_tags: Vec<String> = parts.into_iter().skip(1).collect();

    let mut classes = Vec::new();
    for raw in [product.ext_str("extClass"), product.ext_str("extTalent")] {
        for item in split_list(raw) {
            if !classes.contains(&item) {
                classes.push(item);
            }
        }
    }
    let mut stats = Map::new();
    if !classes.is_empty() {
        stats.insert(
            "class".to_string(),
            Value::Array(classes.into_iter().map(Value::String).collect()),
        );
    }
    if let Some(p) = pitch {
        stats.insert("pitch".to_string(), Value::from(p));
    }
    push_tags(&mut stats, extra_tags);

    Fact {
        rule_key,
        rule_name,
        kind,
        cost: parse_numeric(product.ext_str("extCost")),
        colors,
        stats: Value::Object(stats),
    }
}

fn map_digimon(product: &Product, fallback_number: &str) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = rule_key_number(product, fallback_number, &rule_name);
    let parts: Vec<String> = product
        .ext_str("extCardType")
        .split([';', '/'])
        .map(str::trim)
        .filter(|s| !is_placeholder(s))
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let kind = parts.first().cloned().unwrap_or_default();
    let mut stats = Map::new();
    insert_int(&mut stats, "level", product.ext_str("extLevelLv"));
    insert_int(&mut stats, "dp", product.ext_str("extDigimonPowerDP"));
    push_tags(&mut stats, parts.into_iter().skip(1).collect());

    Fact {
        rule_key,
        rule_name,
        kind,
        cost: parse_numeric(product.ext_str("extPlayCost")),
        colors: split_list(product.ext_str("extColor")),
        stats: Value::Object(stats),
    }
}

fn map_dragon_ball_super(product: &Product, fallback_number: &str) -> Fact {
    let rule_name = clean_rule_name(product);
    let base_key = rule_key_number(product, fallback_number, &rule_name);
    let mut stats = Map::new();
    let rule_key = match product.category_id {
        80 => {
            stats.insert("line".to_string(), Value::from("fusion_world"));
            format!("fw:{base_key}")
        }
        27 => {
            stats.insert("line".to_string(), Value::from("masters"));
            format!("ma:{base_key}")
        }
        _ => base_key,
    };
    insert_str(
        &mut stats,
        "energyColorCost",
        product.ext_str("extEnergyColorCost"),
    );
    insert_int(&mut stats, "comboPower", product.ext_str("extComboPower"));

    let mut tags = Vec::new();
    let texts = all_ext_text(product);
    for kw in ["super combo", "ultimate", "dragon ball"] {
        let needle = format!("[{kw}]");
        if texts
            .iter()
            .any(|t| t.to_ascii_lowercase().contains(&needle))
        {
            tags.push(kw.to_string());
        }
    }
    push_tags(&mut stats, tags);

    Fact {
        rule_key,
        rule_name,
        kind: product.ext_str("extCardType").trim().to_ascii_lowercase(),
        cost: parse_numeric(product.ext_str("extCost")),
        colors: split_list(product.ext_str("extColor")),
        stats: Value::Object(stats),
    }
}

fn map_vanguard(product: &Product) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = normalize_name(&rule_name);
    let raw_kind = if !product.ext_str("extUnit").is_empty() {
        product.ext_str("extUnit")
    } else {
        product.ext_str("extCardType")
    };
    let kind = match raw_kind.trim().to_ascii_lowercase().as_str() {
        "normal" | "normal unit" => "normal unit".to_string(),
        "trigger" | "trigger unit" => "trigger unit".to_string(),
        "g" | "g unit" => "g unit".to_string(),
        "none" | "" | "-" | "n/a" => String::new(),
        other => other.to_string(),
    };
    let mut stats = Map::new();
    insert_int(&mut stats, "grade", product.ext_str("extGrade"));
    let trigger = normalize_trigger_word(
        product.ext_str("extTrigger"),
        &["heal", "critical", "draw", "front", "stand", "over"],
    );
    if let Some(word) = trigger {
        stats.insert("trigger".to_string(), Value::String(word.to_string()));
    }
    if all_ext_text(product)
        .iter()
        .any(|t| has_keyword_word(&t.to_ascii_lowercase(), "sentinel"))
    {
        stats.insert("sentinel".to_string(), Value::Bool(true));
    }

    Fact {
        rule_key,
        rule_name,
        kind,
        cost: parse_numeric(product.ext_str("extGrade")),
        colors: split_list(
            &product
                .ext_str("extNation")
                .replace("Sanctary", "Sanctuary"),
        ),
        stats: Value::Object(stats),
    }
}

fn map_star_wars(product: &Product) -> Fact {
    let base_name = clean_rule_name(product);
    let subtitle = product.ext_str("extSubtitle").trim();
    let rule_name = if !subtitle.is_empty()
        && !base_name
            .to_ascii_lowercase()
            .contains(&subtitle.to_ascii_lowercase())
    {
        format!("{base_name} - {subtitle}")
    } else {
        base_name
    };
    let rule_key = normalize_name(&rule_name);
    let mut stats = Map::new();
    insert_int(&mut stats, "hp", product.ext_str("extHP"));
    insert_int(&mut stats, "power", product.ext_str("extPower"));

    Fact {
        rule_key,
        rule_name,
        kind: product.ext_str("extCardType").trim().to_ascii_lowercase(),
        cost: parse_numeric(product.ext_str("extCost")),
        colors: split_list(product.ext_str("extAspect")),
        stats: Value::Object(stats),
    }
}

fn map_union_arena(product: &Product, fallback_number: &str) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = rule_key_number(product, fallback_number, &rule_name);
    let mut stats = Map::new();
    insert_int(&mut stats, "ap", product.ext_str("extActionPointCost"));
    insert_int(&mut stats, "bp", product.ext_str("extBattlePointBP"));
    if let Some(word) = normalize_trigger_word(
        product.ext_str("extTrigger"),
        &["special", "color", "final", "raid", "draw", "active", "get"],
    ) {
        stats.insert("trigger".to_string(), Value::String(word.to_string()));
    }
    insert_str(&mut stats, "series", product.ext_str("extSeriesName"));

    Fact {
        rule_key,
        rule_name,
        kind: product.ext_str("extCardType").trim().to_ascii_lowercase(),
        cost: parse_numeric(product.ext_str("extRequiredEnergy")),
        colors: split_list(product.ext_str("extColor")),
        stats: Value::Object(stats),
    }
}

fn map_gundam(product: &Product, fallback_number: &str) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = rule_key_number(product, fallback_number, &rule_name);
    let mut stats = Map::new();
    insert_int(&mut stats, "level", product.ext_str("extLevel"));
    insert_int(&mut stats, "ap", product.ext_str("extAttackPoints"));
    insert_int(&mut stats, "hp", product.ext_str("extHitPoints"));

    Fact {
        rule_key,
        rule_name,
        kind: product.ext_str("extCardType").trim().to_ascii_lowercase(),
        cost: parse_numeric(product.ext_str("extCost")),
        colors: split_list(product.ext_str("extColor")),
        stats: Value::Object(stats),
    }
}

fn map_sorcery(product: &Product) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = normalize_name(&rule_name);
    let mut stats = Map::new();
    insert_str(&mut stats, "rarity", product.ext_str("extRarity"));

    Fact {
        rule_key,
        rule_name,
        kind: product.ext_str("extCardType").trim().to_ascii_lowercase(),
        cost: parse_numeric(product.ext_str("extCost")),
        colors: split_list(product.ext_str("extElement")),
        stats: Value::Object(stats),
    }
}

fn map_final_fantasy(product: &Product, fallback_number: &str) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = rule_key_number(product, fallback_number, &rule_name);
    let mut stats = Map::new();
    insert_int(&mut stats, "power", product.ext_str("extPower"));
    if all_ext_text(product)
        .iter()
        .any(|t| t.to_ascii_lowercase().contains("limit break --"))
    {
        push_tags(&mut stats, vec!["limit break".to_string()]);
    }

    Fact {
        rule_key,
        rule_name,
        kind: product.ext_str("extCardType").trim().to_ascii_lowercase(),
        cost: parse_numeric(product.ext_str("extCost")),
        colors: split_list(product.ext_str("extElement")),
        stats: Value::Object(stats),
    }
}

fn map_weiss_schwarz(product: &Product) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = normalize_name(&rule_name);
    let mut stats = Map::new();
    insert_int(&mut stats, "level", product.ext_str("extLevel"));
    insert_int(&mut stats, "power", product.ext_str("extPower"));
    insert_int(&mut stats, "soul", product.ext_str("extSoul"));

    Fact {
        rule_key,
        rule_name,
        kind: product.ext_str("extCardType").trim().to_ascii_lowercase(),
        cost: parse_numeric(product.ext_str("extCost")),
        colors: split_list(product.ext_str("extColor")),
        stats: Value::Object(stats),
    }
}

fn map_shadowverse_evolve(product: &Product) -> Fact {
    let rule_name = clean_rule_name(product);
    let raw_type = product.ext_str("extCardType").to_ascii_lowercase();
    let raw_name = product_display_name(product).to_ascii_lowercase();
    let evolved = raw_type.contains("evolved")
        || raw_type.contains("advanced")
        || raw_name.contains("(evolved)")
        || raw_name.contains("(advanced)");
    let norm = normalize_name(&rule_name);
    let rule_key = if evolved {
        format!("{norm}:evolved")
    } else {
        norm
    };
    let kind = ["follower", "spell", "amulet", "leader", "equipment"]
        .iter()
        .find(|k| has_keyword_word(&raw_type, k))
        .map(|k| (*k).to_string())
        .unwrap_or_default();
    let mut stats = Map::new();
    insert_str(&mut stats, "class", product.ext_str("extClass"));
    if evolved {
        stats.insert("evolved".to_string(), Value::Bool(true));
    }

    Fact {
        rule_key,
        rule_name,
        kind,
        cost: parse_numeric(product.ext_str("extCost")),
        colors: split_list(product.ext_str("extClass")),
        stats: Value::Object(stats),
    }
}

fn map_grand_archive(product: &Product) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = normalize_name(&rule_name);
    let mut kind = String::new();
    let mut tags = Vec::new();
    for part in product.ext_str("extCardType").split([';', '/']) {
        let lower = part.trim().to_ascii_lowercase();
        if is_placeholder(&lower) {
            continue;
        }
        if matches!(lower.as_str(), "unique" | "regalia") {
            tags.push(lower);
        } else if kind.is_empty() {
            kind = lower;
        } else {
            tags.push(lower);
        }
    }
    let material = kind == "champion" || tags.iter().any(|t| t == "regalia");
    let mut stats = Map::new();
    insert_int(&mut stats, "reserveCost", product.ext_str("extReserveCost"));
    insert_int(&mut stats, "memoryCost", product.ext_str("extMemoryCost"));
    if material {
        stats.insert("material".to_string(), Value::Bool(true));
    }
    push_tags(&mut stats, tags);
    let cost = if material {
        parse_numeric(product.ext_str("extMemoryCost"))
            .or_else(|| parse_numeric(product.ext_str("extReserveCost")))
    } else {
        parse_numeric(product.ext_str("extReserveCost"))
            .or_else(|| parse_numeric(product.ext_str("extMemoryCost")))
    };

    Fact {
        rule_key,
        rule_name,
        kind,
        cost,
        colors: split_list(product.ext_str("extElement")),
        stats: Value::Object(stats),
    }
}

fn normalize_trigger_word<'a>(raw: &str, allowed: &[&'a str]) -> Option<&'a str> {
    let lower = raw.trim().to_ascii_lowercase();
    if is_placeholder(&lower) {
        return None;
    }
    if let Some(bracketed) = lower.strip_prefix('[').and_then(|s| s.split(']').next()) {
        if let Some(found) = allowed.iter().find(|w| bracketed.trim() == **w) {
            return Some(*found);
        }
    }
    allowed
        .iter()
        .find(|w| has_keyword_word(&lower, w))
        .copied()
}

fn has_keyword_word(haystack_lower: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack_lower[start..].find(word) {
        let abs = start + pos;
        let before_ok = haystack_lower[..abs]
            .chars()
            .next_back()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        let after = abs + word.len();
        let after_ok = haystack_lower[after..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        start = after;
    }
    false
}

fn all_ext_text(product: &Product) -> Vec<&str> {
    product
        .ext
        .iter()
        .filter(|(k, _)| {
            let l = k.to_ascii_lowercase();
            l.contains("text")
                || l.contains("description")
                || l.contains("ability")
                || l.contains("effect")
                || l.contains("skill")
        })
        .map(|(_, v)| v.as_str())
        .collect()
}

fn map_generic(product: &Product) -> Fact {
    let rule_name = clean_rule_name(product);
    let rule_key = normalize_name(&rule_name);

    Fact {
        rule_key,
        rule_name,
        kind: product.ext_str("extCardType").trim().to_ascii_lowercase(),
        cost: parse_numeric(product.ext_str("extCost")),
        colors: split_list(product.ext_str("extColor")),
        stats: Value::Object(Map::new()),
    }
}
