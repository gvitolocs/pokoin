//! Marketplace game scoping, ported from `_marketplace_game.js`.
//!
//! Pokémon lives in the shared marketplace database
//! (`MARKETPLACE_DATABASE_URL` read / `MARKETPLACE_WRITER_DATABASE_URL` write).
//! Every satellite TCG has its own database selected by a per-game URL, exactly
//! like the Node `INGEST_GAMES[].databaseUrlEnv`. When a satellite URL is not
//! configured the catalog is simply not mounted in this deployment, and callers
//! report that instead of silently reading the wrong game's rows.

/// `(game id, database URL env var)` — the Node `INGEST_GAMES` env contract.
pub const SATELLITE_GAMES: [(&str, &str); 53] = [
    ("magic", "MAGIC_MARKETPLACE_DATABASE_URL"),
    ("yugioh", "YUGIOH_MARKETPLACE_DATABASE_URL"),
    (
        "flesh_and_blood",
        "FLESH_AND_BLOOD_MARKETPLACE_DATABASE_URL",
    ),
    ("digimon", "DIGIMON_MARKETPLACE_DATABASE_URL"),
    (
        "dragon_ball_super",
        "DRAGON_BALL_SUPER_MARKETPLACE_DATABASE_URL",
    ),
    ("vanguard", "VANGUARD_MARKETPLACE_DATABASE_URL"),
    ("one_piece", "ONE_PIECE_MARKETPLACE_DATABASE_URL"),
    ("lorcana", "LORCANA_MARKETPLACE_DATABASE_URL"),
    ("star_wars", "STAR_WARS_MARKETPLACE_DATABASE_URL"),
    ("union_arena", "UNION_ARENA_MARKETPLACE_DATABASE_URL"),
    ("riftbound", "RIFTBOUND_MARKETPLACE_DATABASE_URL"),
    ("gundam", "GUNDAM_MARKETPLACE_DATABASE_URL"),
    ("sorcery", "SORCERY_MARKETPLACE_DATABASE_URL"),
    ("palworld", "PALWORLD_MARKETPLACE_DATABASE_URL"),
    ("cyberpunk", "CYBERPUNK_MARKETPLACE_DATABASE_URL"),
    ("weiss_schwarz", "WEISS_SCHWARZ_MARKETPLACE_DATABASE_URL"),
    ("final_fantasy", "FINAL_FANTASY_MARKETPLACE_DATABASE_URL"),
    ("force_of_will", "FORCE_OF_WILL_MARKETPLACE_DATABASE_URL"),
    (
        "world_of_warcraft",
        "WORLD_OF_WARCRAFT_MARKETPLACE_DATABASE_URL",
    ),
    (
        "battle_spirits_saga",
        "BATTLE_SPIRITS_SAGA_MARKETPLACE_DATABASE_URL",
    ),
    (
        "star_wars_destiny",
        "STAR_WARS_DESTINY_MARKETPLACE_DATABASE_URL",
    ),
    ("dragon_born", "DRAGON_BORN_MARKETPLACE_DATABASE_URL"),
    ("my_little_pony", "MY_LITTLE_PONY_MARKETPLACE_DATABASE_URL"),
    ("the_spoils", "THE_SPOILS_MARKETPLACE_DATABASE_URL"),
    (
        "shadowverse_evolve",
        "SHADOWVERSE_EVOLVE_MARKETPLACE_DATABASE_URL",
    ),
    ("grand_archive", "GRAND_ARCHIVE_MARKETPLACE_DATABASE_URL"),
    ("universus", "UNIVERSUS_MARKETPLACE_DATABASE_URL"),
    ("buddyfight", "BUDDYFIGHT_MARKETPLACE_DATABASE_URL"),
    ("wixoss", "WIXOSS_MARKETPLACE_DATABASE_URL"),
    ("hololive", "HOLOLIVE_MARKETPLACE_DATABASE_URL"),
    ("elestrals", "ELESTRALS_MARKETPLACE_DATABASE_URL"),
    ("metazoo", "METAZOO_MARKETPLACE_DATABASE_URL"),
    ("alpha_clash", "ALPHA_CLASH_MARKETPLACE_DATABASE_URL"),
    ("rush_of_ikorr", "RUSH_OF_IKORR_MARKETPLACE_DATABASE_URL"),
    ("cookierun", "COOKIERUN_MARKETPLACE_DATABASE_URL"),
    ("godzilla", "GODZILLA_MARKETPLACE_DATABASE_URL"),
    ("dragon_ball_z", "DRAGON_BALL_Z_MARKETPLACE_DATABASE_URL"),
    ("naruto", "NARUTO_MARKETPLACE_DATABASE_URL"),
    ("kryptik", "KRYPTIK_MARKETPLACE_DATABASE_URL"),
    ("akora", "AKORA_MARKETPLACE_DATABASE_URL"),
    ("lightseekers", "LIGHTSEEKERS_MARKETPLACE_DATABASE_URL"),
    ("bakugan", "BAKUGAN_MARKETPLACE_DATABASE_URL"),
    (
        "age_of_sigmar_champions",
        "AGE_OF_SIGMAR_CHAMPIONS_MARKETPLACE_DATABASE_URL",
    ),
    ("gate_ruler", "GATE_RULER_MARKETPLACE_DATABASE_URL"),
    ("argent_saga", "ARGENT_SAGA_MARKETPLACE_DATABASE_URL"),
    ("metax", "METAX_MARKETPLACE_DATABASE_URL"),
    (
        "caster_chronicles",
        "CASTER_CHRONICLES_MARKETPLACE_DATABASE_URL",
    ),
    ("exodus", "EXODUS_MARKETPLACE_DATABASE_URL"),
    ("transformers", "TRANSFORMERS_MARKETPLACE_DATABASE_URL"),
    ("munchkin", "MUNCHKIN_MARKETPLACE_DATABASE_URL"),
    ("hellbreak", "HELLBREAK_MARKETPLACE_DATABASE_URL"),
    ("chrono_clash", "CHRONO_CLASH_MARKETPLACE_DATABASE_URL"),
    (
        "zombie_world_order",
        "ZOMBIE_WORLD_ORDER_MARKETPLACE_DATABASE_URL",
    ),
];

pub const POKEMON: &str = "pokemon";

/// The database URL env var for a game, or `None` when unknown.
pub fn game_db_env(game: &str) -> Option<&'static str> {
    if game == POKEMON {
        return Some("MARKETPLACE_DATABASE_URL");
    }
    SATELLITE_GAMES
        .iter()
        .find(|(id, _)| *id == game)
        .map(|(_, env)| *env)
}

/// The writer URL env var for a game (only the shared marketplace DB has one).
pub fn game_writer_db_env(game: &str) -> Option<&'static str> {
    if game == POKEMON {
        Some("MARKETPLACE_WRITER_DATABASE_URL")
    } else {
        None
    }
}

pub fn is_known_game(game: &str) -> bool {
    game == POKEMON || SATELLITE_GAMES.iter().any(|(id, _)| *id == game)
}

pub fn is_satellite(game: &str) -> bool {
    game != POKEMON && is_known_game(game)
}

/// A satellite catalog query that could not be served.
///
/// The client message names the game only. The database text stays in the log.
pub fn catalog_error(game: &str, error: impl std::fmt::Display) -> crate::error::ApiError {
    tracing::error!(game, %error, "marketplace catalog unavailable");
    crate::error::ApiError::unavailable(format!("The {game} marketplace catalog is unavailable."))
        .with_code("GAME_CATALOG_UNAVAILABLE")
}
