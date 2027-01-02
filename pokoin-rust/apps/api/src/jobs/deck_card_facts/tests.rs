use std::collections::{BTreeMap, HashMap};

use anyhow::Result;
use serde_json::json;

use super::csv::{load_categories, parse_csv, Product};
use super::mapping::map_product;
use super::matching::{
    normalize_name, normalize_number, CatalogCard, MatchedFact, Matcher, Source,
};
use super::pack::{self, name_key, CardList};
use super::{passes_safety_floor, process_game, scope, Store};

fn prod(id: i64, name: &str, ext: &[(&str, &str)]) -> Product {
    Product {
        product_id: id,
        category_id: 0,
        name: name.to_string(),
        clean_name: name.to_string(),
        ext: ext
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
    }
}

#[derive(Default)]
struct FakeStore {
    stored: i64,
    calls: std::cell::Cell<usize>,
}

/// A store whose count cannot be read.
struct BlindStore;

impl Store for BlindStore {
    async fn stored_count(&self, _game: &str) -> Result<i64> {
        anyhow::bail!("no answer")
    }

    async fn apply(&self, _game: &str, _list: &CardList) -> Result<bool> {
        panic!("wrote without knowing the stored count")
    }
}

#[tokio::test]
async fn an_unreadable_stored_count_stops_a_write_but_not_a_dry_run() {
    let (links, products) = (HashMap::new(), BTreeMap::new());
    let run = |apply| process_game(&BlindStore, "one_piece", &[], &links, &products, apply);
    assert!(run(true).await.is_err());
    let dry = run(false).await.expect("dry run");
    assert_eq!(dry["stored"], json!(0));
}

impl Store for FakeStore {
    async fn stored_count(&self, _game: &str) -> Result<i64> {
        Ok(self.stored)
    }

    async fn apply(&self, _game: &str, _list: &CardList) -> Result<bool> {
        self.calls.set(self.calls.get() + 1);
        Ok(true)
    }
}

#[test]
fn cleans_trailing_card_numbers_from_names_without_hurting_titles() {
    use super::matching::clean_card_name;

    for (raw, ext, want) in [
        ("Yanma - 002/182", "002/182", "Yanma"),
        (
            "Trafalgar Law - OP14-001 (Alternate Art)",
            "OP14-001",
            "Trafalgar Law",
        ),
        ("Impmon - BT2-068", "BT2-068", "Impmon"),
        (
            "Majin Buu : Pure Evil - SB01-040",
            "SB01-040",
            "Majin Buu : Pure Evil",
        ),
        ("Might - FAB205", "FAB205", "Might"),
        ("Squall - PR-108 (Full Art)", "PR-108", "Squall"),
        ("Charizard - 4", "004/102", "Charizard"),
        ("Bonding - H2O", "099/120", "Bonding - H2O"),
        ("Ariel - On Human Legs", "001/204", "Ariel - On Human Legs"),
        (
            "Luke Skywalker - Faithful Friend",
            "005/252",
            "Luke Skywalker - Faithful Friend",
        ),
    ] {
        assert_eq!(clean_card_name(raw, ext), want, "{raw}");
    }

    let mut products = BTreeMap::new();
    products.insert(
        501,
        prod(
            501,
            "Trafalgar Law - OP14-001 (Alternate Art)",
            &[
                ("extNumber", "OP14-001"),
                ("extCardType", "Leader"),
                ("extColor", "Red"),
                ("extCost", "0"),
            ],
        ),
    );
    let matcher = Matcher::new("one_piece", &products);
    let matched = matcher
        .match_card(
            &CatalogCard {
                card_id: 501,
                name: "Trafalgar Law".into(),
                card_number: "OP14-001".into(),
                set_name: "Test".into(),
                ..Default::default()
            },
            &HashMap::new(),
        )
        .expect("product name with trailing number should match catalog name");
    assert_eq!(matched.source, Source::NumberName);
    assert_eq!(matched.fact.rule_name, "Trafalgar Law");
}

#[test]
fn maps_pokemon_energy_types_trainers_and_rules_keys() {
    let charizard_a = prod(
        1,
        "Charizard ex (Full Art)",
        &[
            ("extCardType", "Fire"),
            ("extStage", "Stage 2"),
            ("extHP", "330"),
            ("extNumber", "125/197"),
            ("extAttack1", "Burning Darkness 180+"),
        ],
    );
    let charizard_a_alt = prod(
        2,
        "Charizard ex (Special Illustration Rare)",
        &[
            ("extCardType", "Fire"),
            ("extStage", "Stage 2"),
            ("extHP", "330"),
            ("extNumber", "223/197"),
            ("extAttack1", "Burning Darkness 180+"),
        ],
    );
    let charizard_b = prod(
        3,
        "Charizard ex",
        &[
            ("extCardType", "Fire"),
            ("extStage", "Stage 2"),
            ("extHP", "330"),
            ("extNumber", "006/165"),
            ("extAttack1", "Explosive Vortex 330"),
        ],
    );
    let supporter = prod(4, "Iono", &[("extCardType", "Supporter")]);
    let energy = prod(5, "Basic Fire Energy", &[("extCardType", "Energy")]);

    let fa = map_product("pokemon", &charizard_a, "125/197");
    let fa_alt = map_product("pokemon", &charizard_a_alt, "223/197");
    let fb = map_product("pokemon", &charizard_b, "006/165");
    assert_eq!(fa.rule_name, "Charizard ex");
    assert_eq!(fa_alt.rule_name, "Charizard ex");
    assert_eq!(fb.rule_name, "Charizard ex");
    assert_eq!(fa.rule_key, fa_alt.rule_key, "same attacks share a key");
    assert_ne!(fa.rule_key, fb.rule_key, "other attacks split the key");
    assert_eq!(fa.kind, "pokemon");
    assert_eq!(fa.colors, vec!["Fire"]);
    assert_eq!(fa.stats["hp"], json!(330));
    assert_eq!(fa.stats["stage"], json!("Stage 2"));

    let fs = map_product("pokemon", &supporter, "");
    assert_eq!(fs.kind, "trainer");
    assert_eq!(fs.stats["subtype"], json!("supporter"));

    let fe = map_product("pokemon", &energy, "");
    assert_eq!(fe.kind, "energy");
}

#[test]
fn pokemon_rules_key_uses_attack_headers_and_tags_special_cards() {
    let iono_a = prod(
        60,
        "Iono",
        &[
            ("extCardType", "Trainer - Supporter"),
            ("extCardText", "Each player shuffles their hand."),
        ],
    );
    let iono_b = prod(
        61,
        "Iono",
        &[
            ("extCardType", "Supporter"),
            ("extCardText", "Different reprint wording here."),
        ],
    );
    let fi_a = map_product("pokemon", &iono_a, "");
    let fi_b = map_product("pokemon", &iono_b, "");
    assert_eq!(fi_a.kind, "trainer");
    assert_eq!(fi_a.stats["subtype"], json!("supporter"));
    assert_eq!(fi_a.rule_key, fi_b.rule_key, "trainer reprints share key");

    let bare_trainer = map_product(
        "pokemon",
        &prod(
            62,
            "Prime Catcher",
            &[("extCardType", "Trainer"), ("extRarity", "ACE SPEC Rare")],
        ),
        "",
    );
    assert_eq!(bare_trainer.kind, "trainer");
    assert_eq!(bare_trainer.stats["tags"], json!(["ace spec"]));

    let basic_e = map_product(
        "pokemon",
        &prod(63, "Basic Fire Energy", &[("extCardType", "Basic Energy")]),
        "",
    );
    assert_eq!(basic_e.kind, "energy");
    assert_eq!(basic_e.stats["basic"], json!(true));

    let special_e = map_product(
        "pokemon",
        &prod(
            64,
            "Jet Energy",
            &[("extCardType", "Special Energy"), ("extCardText", "Text A")],
        ),
        "",
    );
    let special_e_reprint = map_product(
        "pokemon",
        &prod(
            65,
            "Jet Energy",
            &[("extCardType", "Special Energy"), ("extCardText", "Text B")],
        ),
        "",
    );
    assert_eq!(special_e.kind, "energy");
    assert!(special_e.stats.get("basic").is_none());
    assert_eq!(special_e.rule_key, special_e_reprint.rule_key);

    let radiant = map_product(
        "pokemon",
        &prod(
            66,
            "Radiant Greninja",
            &[
                ("extCardType", "Water"),
                ("extStage", "Basic"),
                ("extHP", "130"),
                ("extAttack1", "[2W] Moonlight Shuriken<br>Discard 2 Energy."),
                ("extWeakness", "Lightning"),
                ("extRetreatCost", "1"),
                ("extCardText", "Flavor text one."),
            ],
        ),
        "",
    );
    let radiant_other_print = map_product(
        "pokemon",
        &prod(
            67,
            "Radiant Greninja",
            &[
                ("extCardType", "Water"),
                ("extStage", "Basic"),
                ("extHP", "130"),
                ("extAttack1", "[2W]  Moonlight Shuriken\nOther text."),
                ("extWeakness", "Grass"),
                ("extRetreatCost", "2"),
                ("extCardText", "Different card text."),
                ("extRarity", "Radiant Rare"),
            ],
        ),
        "",
    );
    assert_eq!(radiant.rule_key, radiant_other_print.rule_key);
    assert_eq!(radiant.stats["tags"], json!(["radiant"]));
}

#[test]
fn maps_one_piece_riftbound_lorcana_digimon() {
    let op = prod(
        10,
        "Nami (Parallel)",
        &[
            ("extNumber", "OP01-016"),
            ("extCardType", "Character"),
            ("extColor", "Red;Green"),
            ("extCost", "1"),
            ("extPower", "2000"),
            ("extLife", "0"),
            ("extCounterplus", "1000"),
        ],
    );
    let fop = map_product("one_piece", &op, "OP01-016");
    assert_eq!(fop.rule_key, "OP01-016");
    assert_eq!(fop.rule_name, "Nami");
    assert_eq!(fop.kind, "character");
    assert_eq!(fop.cost.as_deref(), Some("1"));
    assert_eq!(fop.colors, vec!["Red", "Green"]);
    assert_eq!(fop.stats["power"], json!(2000));
    assert_eq!(fop.stats["counter"], json!(1000));

    let rb = prod(
        11,
        "Kai'Sa, Survivor",
        &[
            ("extCardType", "Champion"),
            ("extDomain", "Fury;Mind"),
            ("extEnergyCost", "3"),
            ("extPowerCost", "1"),
            ("extMight", "4"),
            ("extTag", "Void;Signature"),
        ],
    );
    let frb = map_product("riftbound", &rb, "");
    assert_eq!(frb.kind, "champion");
    assert_eq!(frb.cost.as_deref(), Some("3"));
    assert_eq!(frb.colors, vec!["Fury", "Mind"]);
    assert_eq!(frb.stats["powerCost"], json!(1));
    assert_eq!(frb.stats["might"], json!(4));
    assert_eq!(frb.stats["tags"], json!(["void", "signature"]));

    let lor = prod(
        12,
        "Aladdin",
        &[
            ("extCardType", "Character"),
            ("extInkType", "Ruby;Steel"),
            ("extCostInk", "3"),
            ("extInkwellIcononCard", "Yes"),
            ("extCharacterVersion", "Street Rat"),
        ],
    );
    let flor = map_product("lorcana", &lor, "");
    assert_eq!(flor.rule_name, "Aladdin - Street Rat");
    assert_eq!(flor.kind, "character");
    assert_eq!(flor.cost.as_deref(), Some("3"));
    assert_eq!(flor.colors, vec!["Ruby", "Steel"]);
    assert_eq!(flor.stats["ink"], json!(true));
    assert_eq!(flor.stats["version"], json!("Street Rat"));

    let dig = prod(
        13,
        "Agumon",
        &[
            ("extNumber", "BT1-010"),
            ("extCardType", "Digimon"),
            ("extColor", "Red"),
            ("extPlayCost", "3"),
            ("extLevelLv", "Lv.3"),
            ("extDigimonPowerDP", "2000"),
        ],
    );
    let fdig = map_product("digimon", &dig, "BT1-010");
    assert_eq!(fdig.rule_key, "BT1-010");
    assert_eq!(fdig.kind, "digimon");
    assert_eq!(fdig.cost.as_deref(), Some("3"));
    assert_eq!(fdig.stats["level"], json!(3));
    assert_eq!(fdig.stats["dp"], json!(2000));
}

#[test]
fn maps_magic_yugioh_fab_star_wars_gundam_sorcery() {
    let mtg = prod(
        20,
        "Ragavan, Nimble Pilferer",
        &[("extSubType", "Legendary Creature — Monkey Pirate")],
    );
    let fmtg = map_product("magic", &mtg, "");
    assert_eq!(fmtg.kind, "creature");
    assert_eq!(fmtg.stats["supertypes"], json!(["Legendary"]));
    assert_eq!(fmtg.stats["subtypes"], json!("Monkey Pirate"));

    let ygo = prod(
        21,
        "Accesscode Talker",
        &[
            ("extCardType", "Link Monster"),
            ("extAttribute", "DARK"),
            ("extMonsterType", "Cyberse / Link / Effect"),
            ("extLinkRating", "4"),
        ],
    );
    let fygo = map_product("yugioh", &ygo, "");
    assert_eq!(fygo.kind, "link");
    assert_eq!(fygo.colors, vec!["Dark"]);
    assert_eq!(fygo.stats["linkRating"], json!(4));

    let fab = prod(
        22,
        "Command and Conquer",
        &[
            ("extCardType", "Action"),
            ("extClass", "Generic"),
            ("extPitchValue", "1"),
            ("extCost", "2"),
        ],
    );
    let ffab = map_product("flesh_and_blood", &fab, "");
    assert_eq!(ffab.rule_key, "commandandconquer:1");
    assert_eq!(ffab.colors, vec!["Red"]);
    assert_eq!(ffab.cost.as_deref(), Some("2"));
    assert_eq!(ffab.stats["class"], json!(["Generic"]));

    let sw = prod(
        23,
        "Han Solo",
        &[
            ("extCardType", "Leader"),
            ("extSubtitle", "Audacious Smuggler"),
            ("extAspect", "Cunning;Heroism"),
            ("extCost", "6"),
            ("extHP", "6"),
            ("extPower", "4"),
        ],
    );
    let fsw = map_product("star_wars", &sw, "");
    assert_eq!(fsw.rule_name, "Han Solo - Audacious Smuggler");
    assert_eq!(fsw.colors, vec!["Cunning", "Heroism"]);
    assert_eq!(fsw.stats["hp"], json!(6));
    assert_eq!(fsw.stats["power"], json!(4));

    let gun = prod(
        24,
        "Gundam",
        &[
            ("extNumber", "ST01-001"),
            ("extCardType", "Unit"),
            ("extColor", "Blue"),
            ("extCost", "3"),
            ("extLevel", "4"),
        ],
    );
    let fgun = map_product("gundam", &gun, "ST01-001");
    assert_eq!(fgun.rule_key, "ST01-001");
    assert_eq!(fgun.stats["level"], json!(4));

    let sor = prod(
        25,
        "Avatar of Earth",
        &[
            ("extCardType", "Avatar"),
            ("extElement", "Earth"),
            ("extCost", "0"),
            ("extRarity", "Unique"),
        ],
    );
    let fsor = map_product("sorcery", &sor, "");
    assert_eq!(fsor.kind, "avatar");
    assert_eq!(fsor.colors, vec!["Earth"]);
    assert_eq!(fsor.stats["rarity"], json!("Unique"));
}

#[test]
fn maps_vanguard_union_arena_dbs_ff_sve_ga_and_generic() {
    let vg = prod(
        30,
        "Blaster Blade",
        &[
            ("extUnit", "Normal Unit"),
            ("extGrade", "2"),
            ("extNation", "Keter Sanctuary"),
            ("extTrigger", "None"),
        ],
    );
    let fvg = map_product("vanguard", &vg, "");
    assert_eq!(fvg.kind, "normal unit");
    assert_eq!(fvg.cost.as_deref(), Some("2"));
    assert_eq!(fvg.colors, vec!["Keter Sanctuary"]);

    let ua = prod(
        31,
        "Gon Freecss",
        &[
            ("extNumber", "HXH-1-001"),
            ("extCardType", "Character"),
            ("extRequiredEnergy", "3"),
            ("extActionPointCost", "1"),
            ("extTrigger", "Color"),
            ("extSeriesName", "Hunter x Hunter"),
        ],
    );
    let fua = map_product("union_arena", &ua, "HXH-1-001");
    assert_eq!(fua.rule_key, "HXH-1-001");
    assert_eq!(fua.cost.as_deref(), Some("3"));
    assert_eq!(fua.stats["ap"], json!(1));
    assert_eq!(fua.stats["trigger"], json!("color"));

    let dbs = prod(
        32,
        "Son Goku",
        &[
            ("extNumber", "FB01-001"),
            ("extCardType", "Leader"),
            ("extColor", "Red"),
            ("extCost", "0"),
            ("extEnergyColorCost", "1R"),
        ],
    );
    let fdbs = map_product("dragon_ball_super", &dbs, "FB01-001");
    assert_eq!(fdbs.rule_key, "FB01-001");
    assert_eq!(fdbs.stats["energyColorCost"], json!("1R"));

    let ff = map_product(
        "final_fantasy",
        &prod(
            33,
            "Cloud",
            &[
                ("extNumber", "1-182L"),
                ("extCardType", "Forward"),
                ("extElement", "Fire"),
                ("extCost", "4"),
            ],
        ),
        "",
    );
    assert_eq!(ff.rule_key, "1-182L");
    assert_eq!(ff.colors, vec!["Fire"]);

    let sve = map_product(
        "shadowverse_evolve",
        &prod(
            34,
            "Forte",
            &[
                ("extCardType", "Follower"),
                ("extClass", "Dragoncraft"),
                ("extCost", "6"),
            ],
        ),
        "",
    );
    assert_eq!(sve.colors, vec!["Dragoncraft"]);
    assert_eq!(sve.stats["class"], json!("Dragoncraft"));

    let ga = map_product(
        "grand_archive",
        &prod(
            35,
            "Fireball",
            &[
                ("extCardType", "Action"),
                ("extElement", "Fire"),
                ("extReserveCost", "2"),
                ("extMemoryCost", "1"),
            ],
        ),
        "",
    );
    assert_eq!(ga.cost.as_deref(), Some("2"));
    assert_eq!(ga.stats["memoryCost"], json!(1));

    let gen = map_product(
        "metazoo",
        &prod(
            36,
            "Mothman",
            &[
                ("extCardType", "Beastie"),
                ("extColor", "Dark"),
                ("extCost", "4"),
            ],
        ),
        "",
    );
    assert_eq!(gen.kind, "beastie");
    assert_eq!(gen.cost.as_deref(), Some("4"));
    assert_eq!(gen.colors, vec!["Dark"]);
}

#[test]
fn matches_by_link_then_number_and_name_then_unambiguous_name() {
    let mut products = BTreeMap::new();
    products.insert(
        101,
        prod(
            101,
            "Nami (Alt Art)",
            &[
                ("extNumber", "OP01-016"),
                ("extCardType", "Character"),
                ("extColor", "Red"),
                ("extCost", "1"),
            ],
        ),
    );
    products.insert(
        102,
        prod(
            102,
            "Gum-Gum Jet Pistol",
            &[
                ("extNumber", "ST01-015"),
                ("extCardType", "Event"),
                ("extColor", "Red"),
                ("extCost", "4"),
            ],
        ),
    );
    products.insert(
        103,
        prod(
            103,
            "Gum-Gum Jet Pistol (Reprint)",
            &[
                ("extNumber", "PRB01-002"),
                ("extCardType", "Event"),
                ("extColor", "Red"),
                ("extCost", "4"),
            ],
        ),
    );
    products.insert(
        104,
        prod(
            104,
            "Luffy",
            &[
                ("extNumber", "OP01-003"),
                ("extCardType", "Leader"),
                ("extColor", "Red"),
                ("extCost", "0"),
            ],
        ),
    );
    products.insert(
        105,
        prod(
            105,
            "Luffy",
            &[
                ("extNumber", "OP05-060"),
                ("extCardType", "Character"),
                ("extColor", "Purple"),
                ("extCost", "4"),
            ],
        ),
    );

    let matcher = Matcher::new("one_piece", &products);
    let mut links = HashMap::new();
    links.insert(1, 101);

    let by_link = matcher
        .match_card(
            &CatalogCard {
                card_id: 1,
                name: "Wrong Name".into(),
                card_number: "ZZZ".into(),
                set_name: "Test".into(),
                ..Default::default()
            },
            &links,
        )
        .expect("matched by link");
    assert_eq!(by_link.source, Source::Link);

    let by_num_name = matcher
        .match_card(
            &CatalogCard {
                card_id: 2,
                name: "Nami [Promo]".into(),
                card_number: "Rare | OP01-16/121".into(),
                set_name: "Test".into(),
                ..Default::default()
            },
            &links,
        )
        .expect("matched by number+name");
    assert_eq!(by_num_name.source, Source::NumberName);

    let by_name = matcher
        .match_card(
            &CatalogCard {
                card_id: 3,
                name: "Gum-Gum Jet Pistol".into(),
                card_number: "".into(),
                set_name: "Test".into(),
                ..Default::default()
            },
            &links,
        )
        .expect("matched by agreeing name");
    assert_eq!(by_name.source, Source::Name);

    let ambiguous = matcher.match_card(
        &CatalogCard {
            card_id: 4,
            name: "Luffy".into(),
            card_number: "".into(),
            set_name: "Test".into(),
            ..Default::default()
        },
        &links,
    );
    assert!(
        ambiguous.is_none(),
        "disagreeing products must not match by name"
    );

    assert_eq!(normalize_number("Holo | 004/165"), "4");
    assert_eq!(normalize_number("OP01-016_p2"), "OP1-16");
    assert_eq!(normalize_name("Nami (Full Art) [SP]"), "nami");
}

#[test]
fn parses_csv_with_quotes_and_merges_duplicate_finish_rows() {
    let csv = "\
productId,name,cleanName,extNumber,extCardType,extColor,extCost
42,\"Nami, Navigator\",Nami Navigator,OP01-016,Character,,1
42,\"Nami, Navigator\",Nami Navigator,OP01-016,,Red,1
";
    let parsed = parse_csv(csv).expect("parse csv");
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].name, "Nami, Navigator");
    assert_eq!(parsed[0].ext_str("extCardType"), "Character");
    assert_eq!(parsed[0].ext_str("extColor"), "Red");
}

#[tokio::test]
async fn safety_floor_refuses_drops_under_eighty_percent() {
    assert!(passes_safety_floor(0, 0));
    assert!(passes_safety_floor(100, 80));
    assert!(!passes_safety_floor(100, 79));

    let mut products = BTreeMap::new();
    products.insert(
        1,
        prod(
            1,
            "Nami",
            &[("extNumber", "OP01-016"), ("extCardType", "Character")],
        ),
    );
    let cards = vec![CatalogCard {
        card_id: 1,
        name: "Nami".into(),
        card_number: "OP01-016".into(),
        set_name: "Test".into(),
        ..Default::default()
    }];
    let store = FakeStore {
        stored: 10,
        ..Default::default()
    };

    let refused = process_game(
        &store,
        "one_piece",
        &cards,
        &HashMap::new(),
        &products,
        true,
    )
    .await
    .expect("process game");
    assert_eq!(refused["refused"], json!(true));
    assert_eq!(store.calls.get(), 0);

    let dry = process_game(
        &store,
        "one_piece",
        &cards,
        &HashMap::new(),
        &products,
        false,
    )
    .await
    .expect("dry run");
    assert_eq!(dry["apply"], json!(false));
    assert_eq!(dry["matched"], json!(1));
    assert_eq!(dry["bySource"]["number_name"], json!(1));
    assert_eq!(dry["kinds"]["character"], json!(1));

    assert!(scope("one_piece").is_some());
    assert!(scope("all").is_some_and(|g| g.len() == 28));
    assert!(scope("unknown_game").is_none());
}

#[tokio::test]
async fn filters_non_deck_cards_magic_typos_and_marks_unknown_kinds() {
    use super::mapping::is_not_deck_card;

    for (game, ext) in [
        ("one_piece", &[("extCardType", "DON!!")][..]),
        ("gundam", &[("extCardType", "EX Base")][..]),
        ("gundam", &[("extCardType", "EX Resource")][..]),
        ("vanguard", &[("extUnit", "Imaginary Gift")][..]),
        ("vanguard", &[("extUnit", "Marker")][..]),
        ("yugioh", &[("extCardType", "Token")][..]),
        ("flesh_and_blood", &[("extCardType", "Macro")][..]),
        (
            "shadowverse_evolve",
            &[("extCardType", "Evolution Point")][..],
        ),
        ("vanguard", &[("extUnit", "Crest")][..]),
        ("sorcery", &[("extCardType", "Lesser Boon")][..]),
        ("magic", &[("extSubType", "Plane — Dominaria")][..]),
        ("magic", &[("extSubType", "Scheme")][..]),
        ("magic", &[("extSubType", "Phenomenon")][..]),
        ("magic", &[("extSubType", "Dungeon")][..]),
        ("magic", &[("extSubType", "Emblem — Jace")][..]),
        ("magic", &[("extSubType", "Token Creature — Goblin")][..]),
    ] {
        let p = prod(70, "Non-deck card", ext);
        assert!(is_not_deck_card(game, &p), "{game} {ext:?}");
    }

    let jace = prod(
        71,
        "Jace, the Mind Sculptor",
        &[("extSubType", "Legendary Planeswalker — Jace")],
    );
    assert!(!is_not_deck_card("magic", &jace));
    assert_eq!(map_product("magic", &jace, "").kind, "planeswalker");

    let typo = prod(72, "Broken Relic", &[("extSubType", "aritfact")]);
    let ftypo = map_product("magic", &typo, "");
    assert_eq!(ftypo.kind, "");
    assert_eq!(ftypo.stats["unknown"], json!(true));

    let empty_kind = map_product(
        "one_piece",
        &prod(73, "Mystery", &[("extNumber", "OP09-099")]),
        "",
    );
    assert_eq!(empty_kind.kind, "");
    assert_eq!(empty_kind.stats["unknown"], json!(true));

    let mut products = BTreeMap::new();
    products.insert(
        1,
        prod(
            1,
            "Nami",
            &[("extNumber", "OP01-016"), ("extCardType", "Character")],
        ),
    );
    products.insert(
        2,
        prod(
            2,
            "DON!!",
            &[("extNumber", "DON-01"), ("extCardType", "DON!!")],
        ),
    );
    let cards = vec![
        CatalogCard {
            card_id: 1,
            name: "Nami".into(),
            card_number: "OP01-016".into(),
            set_name: "Test".into(),
            ..Default::default()
        },
        CatalogCard {
            card_id: 2,
            name: "DON!!".into(),
            card_number: "DON-01".into(),
            set_name: "Test".into(),
            ..Default::default()
        },
    ];
    let store = FakeStore {
        stored: 1,
        ..Default::default()
    };
    let report = process_game(
        &store,
        "one_piece",
        &cards,
        &HashMap::new(),
        &products,
        false,
    )
    .await
    .expect("process game");
    assert_eq!(report["matched"], json!(1));
    assert_eq!(report["notDeckCards"], json!(1));
}

#[test]
fn splits_compound_kinds_into_tags_and_normalizes_triggers() {
    let rb_champ = map_product(
        "riftbound",
        &prod(80, "Vi", &[("extCardType", "Champion Unit")]),
        "",
    );
    assert_eq!(rb_champ.kind, "unit");
    assert_eq!(rb_champ.stats["tags"], json!(["champion"]));

    let rb_sig = map_product(
        "riftbound",
        &prod(81, "Blast", &[("extCardType", "Signature Spell")]),
        "",
    );
    assert_eq!(rb_sig.kind, "spell");
    assert_eq!(rb_sig.stats["tags"], json!(["signature"]));

    let ga_reg = map_product(
        "grand_archive",
        &prod(
            82,
            "Spirit of Fire",
            &[
                ("extCardType", "Unique;Regalia;Weapon"),
                ("extReserveCost", "5"),
                ("extMemoryCost", "1"),
            ],
        ),
        "",
    );
    assert_eq!(ga_reg.kind, "weapon");
    assert_eq!(ga_reg.stats["material"], json!(true));
    assert_eq!(ga_reg.cost.as_deref(), Some("1"));
    assert_eq!(ga_reg.stats["tags"], json!(["unique", "regalia"]));

    let ga_champ = map_product(
        "grand_archive",
        &prod(
            83,
            "Lorraine",
            &[
                ("extCardType", "Champion"),
                ("extReserveCost", "4"),
                ("extMemoryCost", "2"),
            ],
        ),
        "",
    );
    assert_eq!(ga_champ.kind, "champion");
    assert_eq!(ga_champ.stats["material"], json!(true));
    assert_eq!(ga_champ.cost.as_deref(), Some("2"));

    let sv_base = map_product(
        "shadowverse_evolve",
        &prod(84, "Robofalcon", &[("extCardType", "Follower")]),
        "",
    );
    let sv_evo = map_product(
        "shadowverse_evolve",
        &prod(
            85,
            "Robofalcon (Evolved)",
            &[("extCardType", "Evolved Follower")],
        ),
        "",
    );
    assert_eq!(sv_base.kind, "follower");
    assert!(sv_base.stats.get("evolved").is_none());
    assert_eq!(sv_evo.kind, "follower");
    assert_eq!(sv_evo.stats["evolved"], json!(true));
    assert_ne!(sv_base.rule_key, sv_evo.rule_key);

    let fab_hw = map_product(
        "flesh_and_blood",
        &prod(
            86,
            "Dorinthea",
            &[
                ("extCardType", "Hero;Weapon"),
                ("extClass", "Warrior"),
                ("extTalent", "Light"),
            ],
        ),
        "",
    );
    assert_eq!(fab_hw.kind, "hero");
    assert_eq!(fab_hw.stats["class"], json!(["Warrior", "Light"]));

    let fab_ae = map_product(
        "flesh_and_blood",
        &prod(
            87,
            "Snapdragon",
            &[("extCardType", "Action;Equipment"), ("extClass", "Generic")],
        ),
        "",
    );
    assert_eq!(fab_ae.kind, "action");
    assert_eq!(fab_ae.stats["tags"], json!(["equipment"]));

    let dig = map_product(
        "digimon",
        &prod(88, "Omnimon", &[("extCardType", "Digimon/Option")]),
        "BT5-086",
    );
    assert_eq!(dig.kind, "digimon");

    assert_eq!(
        map_product("vanguard", &prod(89, "A", &[("extUnit", "Normal")]), "").kind,
        "normal unit"
    );
    assert_eq!(
        map_product("vanguard", &prod(90, "B", &[("extUnit", "Trigger")]), "").kind,
        "trigger unit"
    );
    assert_eq!(
        map_product("vanguard", &prod(91, "C", &[("extUnit", "G")]), "").kind,
        "g unit"
    );
    assert_eq!(
        map_product("vanguard", &prod(92, "D", &[("extUnit", "None")]), "").kind,
        ""
    );
    let vg_trig = map_product(
        "vanguard",
        &prod(
            93,
            "PG",
            &[
                ("extUnit", "Normal Unit"),
                ("extTrigger", "Heal Trigger"),
                ("extDescription", "Sentinel (You may only have four...)"),
            ],
        ),
        "",
    );
    assert_eq!(vg_trig.stats["trigger"], json!("heal"));
    assert_eq!(vg_trig.stats["sentinel"], json!(true));
    let vg_none = map_product(
        "vanguard",
        &prod(
            94,
            "Vanilla",
            &[("extUnit", "Normal Unit"), ("extTrigger", "None")],
        ),
        "",
    );
    assert!(vg_none.stats.get("trigger").is_none());

    let ua_trig = map_product(
        "union_arena",
        &prod(
            95,
            "Kick",
            &[
                ("extCardType", "Event"),
                (
                    "extTrigger",
                    "[Special] Choose one character and sideline it.",
                ),
            ],
        ),
        "UA-001",
    );
    assert_eq!(ua_trig.stats["trigger"], json!("special"));

    let ygo_syn = map_product(
        "yugioh",
        &prod(
            96,
            "Formula Synchron",
            &[
                ("extCardType", "Synchro Tuner Effect Monster"),
                ("extMonsterType", "Machine / Synchro / Tuner / Effect"),
            ],
        ),
        "",
    );
    assert_eq!(ygo_syn.kind, "synchro");
    let tags = ygo_syn.stats["tags"].as_array().expect("tags array");
    assert!(tags.contains(&json!("tuner")));
    assert!(tags.contains(&json!("effect")));

    let ygo_qp = map_product(
        "yugioh",
        &prod(
            97,
            "Called by the Grave",
            &[("extCardType", "Quick-Play Spell")],
        ),
        "",
    );
    assert_eq!(ygo_qp.kind, "spell");
    assert_eq!(ygo_qp.stats["tags"], json!(["quick-play"]));
}

#[test]
fn separates_dbs_lines_adds_power_stats_and_folds_catalog_suffixes() {
    let mut fw = prod(
        100,
        "Son Goku",
        &[
            ("extNumber", "FB01-001"),
            ("extCardType", "Battle"),
            ("extComboPower", "10000"),
            ("extDescription", "[Super Combo] Draw 1 card."),
        ],
    );
    fw.category_id = 80;
    let mut ma = prod(
        101,
        "Son Goku",
        &[
            ("extNumber", "FB01-001"),
            ("extCardType", "Battle"),
            ("extDescription", "[Ultimate] [Dragon Ball] Triple Strike."),
        ],
    );
    ma.category_id = 27;

    let ffw = map_product("dragon_ball_super", &fw, "FB01-001");
    let fma = map_product("dragon_ball_super", &ma, "FB01-001");
    assert_eq!(ffw.stats["line"], json!("fusion_world"));
    assert_eq!(fma.stats["line"], json!("masters"));
    assert_ne!(ffw.rule_key, fma.rule_key, "DBS lines must not mix");
    assert_eq!(ffw.stats["comboPower"], json!(10000));
    assert_eq!(ffw.stats["tags"], json!(["super combo"]));
    let ma_tags = fma.stats["tags"].as_array().expect("masters tags");
    assert!(ma_tags.contains(&json!("ultimate")));
    assert!(ma_tags.contains(&json!("dragon ball")));

    let ff = map_product(
        "final_fantasy",
        &prod(
            102,
            "Cloud",
            &[
                ("extNumber", "1-182L"),
                ("extCardType", "Forward"),
                ("extPower", "9000"),
                ("extDescription", "Limit Break -- 3 Haste."),
            ],
        ),
        "",
    );
    assert_eq!(ff.stats["power"], json!(9000));
    assert_eq!(ff.stats["tags"], json!(["limit break"]));

    let gun = map_product(
        "gundam",
        &prod(
            103,
            "Gundam",
            &[
                ("extNumber", "ST01-001"),
                ("extCardType", "Unit"),
                ("extAttackPoints", "4"),
                ("extHitPoints", "5"),
            ],
        ),
        "",
    );
    assert_eq!(gun.stats["ap"], json!(4));
    assert_eq!(gun.stats["hp"], json!(5));

    let lor = map_product(
        "lorcana",
        &prod(
            104,
            "Elsa",
            &[
                ("extCardType", "Character"),
                ("extStrength", "4"),
                ("extWillpower", "6"),
                ("extLoreValue", "3"),
            ],
        ),
        "",
    );
    assert_eq!(lor.stats["strength"], json!(4));
    assert_eq!(lor.stats["willpower"], json!(6));
    assert_eq!(lor.stats["lore"], json!(3));

    let ua = map_product(
        "union_arena",
        &prod(
            105,
            "Killua",
            &[
                ("extNumber", "HXH-1-002"),
                ("extCardType", "Character"),
                ("extBattlePointBP", "4000"),
            ],
        ),
        "",
    );
    assert_eq!(ua.stats["bp"], json!(4000));

    let ws = map_product(
        "weiss_schwarz",
        &prod(
            106,
            "Asuna",
            &[
                ("extCardType", "Character"),
                ("extColor", "Yellow"),
                ("extCost", "2"),
                ("extLevel", "3"),
                ("extPower", "10000"),
                ("extSoul", "2"),
            ],
        ),
        "",
    );
    assert_eq!(ws.stats["level"], json!(3));
    assert_eq!(ws.stats["power"], json!(10000));
    assert_eq!(ws.stats["soul"], json!(2));

    // Special printing endings stripped only on catalog fallback.
    let no_ext = prod(107, "Nami", &[("extCardType", "Character")]);
    for (raw, want) in [
        ("OP01-016a", "OP01-016"),
        ("OP01-016αa", "OP01-016"),
        ("EB04-058a", "EB04-058"),
        ("OP01-016-s", "OP01-016"),
    ] {
        let f = map_product("one_piece", &no_ext, raw);
        assert_eq!(f.rule_key, want, "{raw}");
    }
    let ff_no_ext = prod(108, "Cloud", &[("extCardType", "Forward")]);
    assert_eq!(
        map_product("final_fantasy", &ff_no_ext, "12-120C").rule_key,
        "12-120"
    );
    let with_ext = prod(
        109,
        "Cloud",
        &[("extNumber", "12-120L"), ("extCardType", "Forward")],
    );
    assert_eq!(
        map_product("final_fantasy", &with_ext, "12-120C").rule_key,
        "12-120L"
    );
}

/// A printing of `rule_key` with a picture under `folder`.
fn printing(
    card_id: i64,
    number: &str,
    set: &str,
    variant: &str,
    image: &str,
) -> (MatchedFact, CatalogCard) {
    let fact = map_product(
        "one_piece",
        &prod(
            card_id,
            "Nami",
            &[
                ("extNumber", "OP01-016"),
                ("extCardType", "Character"),
                ("extColor", "Red"),
                ("extCost", "1"),
            ],
        ),
        number,
    );
    let card = CatalogCard {
        card_id,
        name: "Nami".into(),
        card_number: number.into(),
        set_name: set.into(),
        product_variant: variant.into(),
        image_url: image.into(),
    };
    let source = Source::Link;
    (
        MatchedFact {
            card_id,
            source,
            fact,
        },
        card,
    )
}

#[test]
fn a_list_says_each_thing_once_and_the_plain_newest_printing_leads() {
    let cdn = "https://cdn.pokoin.com/one-piece/";
    let (matched, catalog): (Vec<_>, Vec<_>) = [
        printing(
            10,
            "OP01-016",
            "Romance Dawn",
            "",
            &format!("{cdn}5_nami_homepage.webp"),
        ),
        printing(
            20,
            "OP01-016",
            "Romance Dawn",
            "",
            &format!("{cdn}10_nami-foil_homepage.webp"),
        ),
        printing(
            30,
            "OP01-016",
            "Promos",
            "Alternate Art",
            &format!("{cdn}15_cat-burglar_homepage.webp"),
        ),
        printing(
            40,
            "Holo | OP01-016",
            "Romance Dawn",
            "",
            "https://elsewhere.test/a.png",
        ),
        printing(50, "OP01-016", "Romance Dawn", "", ""),
    ]
    .into_iter()
    .unzip();

    let list = pack::document("one_piece", &matched, &catalog);
    assert_eq!(list["count"], json!(1));
    assert_eq!(list["images"], json!("one-piece/"));
    assert_eq!(
        list["cards"],
        json!([{"name": "Nami", "key": "OP01-016", "kind": "character", "cost": 1, "colors": ["Red"], "n": 5}])
    );
    assert_eq!(
        list["printings"],
        json!({
            "id": [20, 10, 50, 40, 30],
            "number": ["OP01-016", null, null, "Holo | OP01-016", "OP01-016"],
            "set": ["Romance Dawn", "Romance Dawn", "Romance Dawn", "Romance Dawn", "Promos"],
            "image": ["~-foil", "~", "", "=https://elsewhere.test/a.png", "-cat-burglar"],
        })
    );

    let again = pack::document("one_piece", &matched, &catalog);
    assert_eq!(again["version"], list["version"]);
    let fewer = pack::document("one_piece", &matched[1..], &catalog);
    assert_ne!(fewer["version"], list["version"]);
}

#[test]
fn a_cost_is_the_smallest_number_that_says_it() {
    for (stored, sent) in [
        (Some("3"), json!(3)),
        (Some("2.0"), json!(2)),
        (Some("1.5"), json!(1.5)),
        (Some(""), json!(null)),
        (Some("X"), json!(null)),
        (None, json!(null)),
    ] {
        let (mut row, card) = printing(10, "OP01-016", "Romance Dawn", "", "");
        row.fact.cost = stored.map(str::to_owned);
        let list = pack::document("one_piece", &[row], &[card]);
        assert_eq!(list["cards"][0]["cost"], sent, "{stored:?}");
    }
}

/// The same sample is read by `market/src/decks/deck-pack.test.js`, so the writer and the reader cannot part.
#[test]
fn the_readers_sample_is_what_the_packer_writes() {
    let cdn = "https://cdn.pokoin.com/one-piece/";
    let mut rows = vec![
        printing(
            10,
            "OP01-016",
            "Romance Dawn",
            "",
            &format!("{cdn}5_nami_homepage.webp"),
        ),
        printing(
            20,
            "OP01-016",
            "Romance Dawn",
            "",
            &format!("{cdn}10_nami-foil_homepage.webp"),
        ),
        printing(
            30,
            "",
            "Promos",
            "Alternate Art",
            &format!("{cdn}15_cat-burglar_homepage.webp"),
        ),
        printing(
            12,
            "ST01-001",
            "Starter",
            "",
            "https://elsewhere.test/a.png",
        ),
    ];
    rows[3].0.fact = super::mapping::Fact {
        rule_key: "monkeydluffy".into(),
        rule_name: "Monkey.D.Luffy".into(),
        kind: "leader".into(),
        stats: json!({"power": 5000, "empty": ""}),
        ..Default::default()
    };
    // Enough rows for the coder to make columns of them.
    for i in 1..=12 {
        let number = format!("OP02-{i:03}");
        let image = format!("{cdn}{}_crew-{i}_homepage.webp", 50 + i);
        let mut row = printing(100 + i * 2, &number, "Paramount War", "", &image);
        row.0.fact.rule_key = format!("crew{i}");
        row.0.fact.rule_name = format!("Crew {i}");
        rows.push(row);
    }
    let (matched, catalog): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    let list = pack::pack("one_piece", &matched, &catalog).expect("pack");
    let mut plain = Vec::new();
    brotli::BrotliDecompress(&mut list.body.as_slice(), &mut plain).expect("brotli");
    let sample = include_str!("../../../../../../market/src/decks/deck-pack.sample.json");
    assert_eq!(String::from_utf8_lossy(&plain), sample.trim());
}

#[test]
fn a_packed_list_reads_back_and_stays_small() {
    let (matched, catalog): (Vec<_>, Vec<_>) = (1..=30)
        .map(|i| {
            let image = format!("one-piece/{i}_nami_homepage.webp");
            printing(i * 2, "OP01-016", "Romance Dawn", "", &image)
        })
        .unzip();
    let list = pack::pack("one_piece", &matched, &catalog).expect("pack");
    assert_eq!((list.printings, list.cards), (30, 1));

    let mut plain = Vec::new();
    brotli::BrotliDecompress(&mut list.body.as_slice(), &mut plain).expect("brotli");
    let coded = serde_json::from_slice(&plain).expect("json");
    let back = pokoin_api_common::compact::decode::decode(&coded).expect("c1");
    assert_eq!(back, pack::document("one_piece", &matched, &catalog));
    assert_eq!(back["version"], json!(list.version));
    assert_eq!(
        back["cards"][0]["n"],
        json!(24),
        "a card shows 24 printings"
    );
    assert!(list.body.len() < 400, "{} bytes", list.body.len());
}

#[test]
fn a_key_is_left_out_only_where_the_name_gives_it() {
    assert_eq!(name_key("Lightning Bolt"), "lightningbolt");
    assert_eq!(name_key("Jace, the Mind Sculptor"), "jacethemindsculptor");
    // The reader drops the accent too, so the key of such a card is sent.
    assert_eq!(name_key("Pok\u{e9}mon Catcher"), "pokmoncatcher");
    assert_ne!(
        name_key("Pok\u{e9}mon Catcher"),
        normalize_name("Pok\u{e9}mon Catcher")
    );
}

#[test]
fn colours_come_in_one_spelling_and_only_colours() {
    let colors = |game, ext: &[(&str, &str)]| map_product(game, &prod(1, "X", ext), "1").colors;
    let pokemon = |raw| colors("pokemon", &[("extCardType", raw), ("extHP", "60")]);
    assert_eq!(pokemon("Darkness Fire"), ["Darkness", "Fire"]);
    assert_eq!(pokemon("Dark"), ["Darkness"]);
    assert_eq!(pokemon("Electric"), ["Lightning"]);
    assert!(pokemon("Special").is_empty());
    let yugioh = |raw| colors("yugioh", &[("extAttribute", raw)]);
    assert_eq!(yugioh("EARTh"), ["Earth"]);
    assert_eq!(yugioh("DIVINE"), ["Divine"]);
    assert!(yugioh("SPELL").is_empty());
}

/// The container of the nightly run has no `gzip`, so a snapshot file is unpacked by the program.
#[test]
fn a_snapshot_file_is_unpacked_without_another_program() {
    use std::io::Write;

    let root = std::env::temp_dir().join(format!("deck-facts-gz-{}", std::process::id()));
    let group = root.join("raw/68/1");
    std::fs::create_dir_all(&group).expect("folder");
    let file = std::fs::File::create(group.join("ProductsAndPrices.csv.gz")).expect("file");
    let mut packed = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
    packed
        .write_all("productId,name,cleanName,extNumber\n7,Nami,Nami,OP01-016\n".as_bytes())
        .expect("write");
    packed.finish().expect("close");

    let products = load_categories(&root, &[68]);
    std::fs::write(group.join("ProductsAndPrices.csv.gz"), b"not packed").expect("broken file");
    let broken = load_categories(&root, &[68]);
    std::fs::remove_dir_all(&root).expect("clean up");

    assert_eq!(products.expect("products")[&7].name, "Nami");
    assert!(broken.is_err());
}
