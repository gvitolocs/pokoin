//! Unit and database tests for `store` and `store_meta`. The database test uses
//! `POKOIN_TEST_DATABASE_URL` and skips cleanly when PostgreSQL is unavailable.
use super::archetypes;
use super::rows::{self, Event};
use super::store::{self, numbers, write_event};
use super::store_meta::{
    carded, deck_cards, existing_decks, finishes, fix_placeholder_format, stats, write_archetypes,
    write_one_piece_archetypes,
};
use super::Game;
use anyhow::Result;
use serde_json::json;
use sqlx::{PgPool, Row};

/// The tables this job writes, keyed as `schema/marketplace.sql` keys them.
const TABLES: &str = "
  create table if not exists public.limitless_public_tournaments (tournament_id text primary key, game_id text not null default 'pokemon', name text not null, country text, format text, format_label text, tournament_date date, player_count integer not null default 0, winner_player_id text, winner_name text, source text not null default 'limitless-public', source_url text, raw jsonb not null default '{}'::jsonb, source_fetched_at timestamptz, updated_at timestamptz not null default now());
  create table if not exists public.limitless_public_tournament_standings (tournament_id text not null, \"placing\" integer not null, player_id text, player_name text not null, country text, deck_id text, deck_name text, decklist_id text, source_url text, raw jsonb not null default '{}'::jsonb, game_id text not null default 'pokemon', updated_at timestamptz not null default now(), primary key (tournament_id, \"placing\", player_name));
  create table if not exists public.limitless_public_decks (deck_id text primary key, game_id text not null default 'pokemon', name text not null, format text, format_label text, rank integer, points integer not null default 0, share numeric(7,3) not null default 0, regional_top8 integer, regional_wins integer, raw jsonb not null default '{}'::jsonb, source text not null default 'limitless-public', source_url text, source_fetched_at timestamptz, updated_at timestamptz not null default now());
  create table if not exists public.limitless_public_deck_results (deck_id text not null, game_id text not null default 'pokemon', tournament_id text not null, tournament_name text not null, tournament_date date, format text, \"placing\" integer not null, placing_label text, player_id text, player_name text not null, decklist_id text, source_url text, raw jsonb not null default '{}'::jsonb, updated_at timestamptz not null default now(), primary key (deck_id, tournament_id, \"placing\", player_name));
  create table if not exists public.limitless_public_decklists (decklist_id text primary key, game_id text not null default 'pokemon', tournament_id text, tournament_name text, tournament_date date, deck_id text, deck_name text, player_id text, player_name text, country text, \"placing\" integer, format text, source_url text, raw jsonb not null default '{}'::jsonb, updated_at timestamptz not null default now());
  create table if not exists public.limitless_public_decklist_cards (decklist_id text not null, game_id text not null default 'pokemon', section text not null default 'main', card_key text not null, card_name text not null, count numeric(6,2) not null, set_code text, collector_number text, source_url text, raw jsonb not null default '{}'::jsonb, updated_at timestamptz not null default now(), primary key (decklist_id, section, card_key));
  create table if not exists public.limitless_public_deck_core_cards (deck_id text not null, game_id text not null default 'pokemon', card_key text not null, display_name text not null, count numeric(6,2), inclusion_share numeric(7,3), set_code text, collector_number text, raw jsonb not null default '{}'::jsonb, updated_at timestamptz not null default now(), primary key (deck_id, card_key));
  create table if not exists public.limitless_players (player_id text primary key, game_id text not null default 'pokemon', display_name text not null, country text, raw jsonb not null default '{}'::jsonb, source text not null default 'limitless', updated_at timestamptz not null default now());
  create table if not exists public.limitless_public_meta (key text primary key, game_id text not null default 'pokemon', value jsonb not null default '{}'::jsonb, updated_at timestamptz not null default now());";

const KEPT: [&str; 8] = [
    "limitless_public_tournaments",
    "limitless_public_tournament_standings",
    "limitless_public_decks",
    "limitless_public_deck_results",
    "limitless_public_decklists",
    "limitless_public_decklist_cards",
    "limitless_public_deck_core_cards",
    "limitless_players",
];

#[test]
fn an_event_id_is_never_read_as_a_list_number() {
    let lists = [
        "one_piece:44120".to_string(),
        "one_piece:6b358d4605a20e299439fa23".to_string(),
        "one_piece:".to_string(),
        "one_piece:12_34".to_string(),
        "one_piece:0".to_string(),
        "digimon:44120".to_string(),
    ];
    assert_eq!(
        numbers(&lists),
        vec![("one_piece:44120".into(), "44120".into())]
    );
}

/// Every row of one game, its timestamps left out: what a second run must not move.
async fn fingerprint(pool: &PgPool, game: &str) -> Result<String> {
    let mut out = String::new();
    for table in KEPT {
        let sql = format!(
            "select coalesce(md5(string_agg(r::text, '|' order by r::text)), '-') \
             from (select to_jsonb(t) - 'updated_at' - 'imported_at' - 'source_fetched_at' as r \
                   from public.{table} t where game_id = $1) x"
        );
        out.push_str(
            &sqlx::query(&sql)
                .bind(game)
                .fetch_one(pool)
                .await?
                .get::<String, _>(0),
        );
    }
    Ok(out)
}

async fn total_rows(pool: &PgPool, game: &str) -> Result<i64> {
    let mut some = 0;
    for table in KEPT {
        let sql = format!("select count(*) as n from public.{table} where game_id = $1");
        some += sqlx::query(&sql)
            .bind(game)
            .fetch_one(pool)
            .await?
            .get::<i64, _>("n");
    }
    Ok(some)
}

fn made_up() -> (Game, Event) {
    let game = Game {
        id: "testgame",
        apis: &["TEST"],
        format: "OP16",
    };
    let list = rows::seen(
        &game,
        &json!({
            "id": "abc123", "name": "Test Cup", "date": "2026-06-06T12:00:00.000Z",
            "players": 8, "format": "Select Options"
        }),
    )
    .expect("the made up event");
    let standings = json!([
        {
            "placing": 1, "name": "Winner One", "player": "Winner One", "country": "it",
            "deck": { "id": "Red-Deck", "name": "Red Deck" },
            "record": { "wins": 3, "losses": 0 },
            "decklist": {
                "leader": { "name": "Leader Card", "set": "T1", "number": "001" },
                "character": [{ "name": "Big Thing", "set": "T1", "number": "002", "count": 4 }]
            }
        },
        {
            "placing": 2, "name": "Second One", "player": "second_one", "deck": {},
            "record": { "wins": 2, "losses": 1 }
        },
    ]);
    let event = rows::event(
        &game,
        &list,
        standings.as_array().expect("standings"),
        Some("OP16"),
        1_780_000_000_000,
    );
    (game, event)
}

async fn cleanup(pool: &PgPool, games: &[&str]) -> Result<()> {
    let list: Vec<String> = games.iter().map(|g| (*g).to_string()).collect();
    for table in KEPT {
        let sql = format!("delete from public.{table} where game_id = any($1)");
        sqlx::query(&sql).bind(&list).execute(pool).await?;
    }
    sqlx::query("delete from public.limitless_public_meta where game_id = any($1)")
        .bind(&list)
        .execute(pool)
        .await?;
    Ok(())
}

async fn run_archetype_pass(
    pool: &PgPool,
    game: &Game,
    event_id: &str,
    apply: bool,
) -> Result<(usize, usize)> {
    let win = vec![event_id.to_string()];
    let deck_stats = stats(pool, game, &win).await?;
    let cards = deck_cards(pool, game, &win).await?;
    let has_cards = carded(pool, game, &win).await?;
    let best = finishes(pool, game, &win).await?;
    let computed = archetypes::archetypes(deck_stats, cards, has_cards, best);
    write_archetypes(pool, game, "OP16", &computed, apply).await
}

#[tokio::test]
async fn an_event_imported_twice_changes_nothing_after_and_a_pokemon_row_stays() {
    let Ok(url) = std::env::var("POKOIN_TEST_DATABASE_URL") else {
        eprintln!("skipped: POKOIN_TEST_DATABASE_URL is not set (no PostgreSQL here)");
        return;
    };
    let pool = pokoin_db::pool(&url, 4).await.expect("connect");
    sqlx::raw_sql(TABLES).execute(&pool).await.expect("tables");
    let (game, event) = made_up();
    cleanup(&pool, &[game.id, "pokemon", "one_piece"])
        .await
        .expect("pre-clean");

    let pokemon = "6b358d4605a20e299439fa23";
    sqlx::query(
        "insert into public.limitless_public_tournaments (tournament_id, game_id, name, raw) \
         values ($1, 'pokemon', 'Pokemon Regionals', '{\"status\":\"completed\"}'::jsonb)",
    )
    .bind(pokemon)
    .execute(&pool)
    .await
    .expect("pokemon row");
    let kept = fingerprint(&pool, "pokemon").await.expect("pokemon fp");

    // Dry run writes nothing at all.
    let planned = write_event(&pool, &game, &event, false)
        .await
        .expect("dry run");
    assert!(planned > 0);
    assert_eq!(
        total_rows(&pool, game.id).await.expect("count"),
        0,
        "dry run writes nothing"
    );

    // First import + archetype pass.
    let once = write_event(&pool, &game, &event, true)
        .await
        .expect("apply");
    assert_eq!(once, planned);
    fix_placeholder_format(&pool, &game, "OP16", true)
        .await
        .expect("fix format");
    let (arch_n, core_n) = run_archetype_pass(&pool, &game, &event.seen.id, true)
        .await
        .expect("archetypes");
    assert_eq!((arch_n, core_n), (1, 2));
    assert!(store::known(&pool, &game)
        .await
        .expect("known")
        .get(&event.seen.id)
        .is_some_and(Option::is_some));
    let before = fingerprint(&pool, game.id).await.expect("fp before");

    // Second import + archetype pass: identical database state, Pokémon untouched.
    write_event(&pool, &game, &event, true)
        .await
        .expect("second apply");
    run_archetype_pass(&pool, &game, &event.seen.id, true)
        .await
        .expect("second archetypes");
    assert_eq!(fingerprint(&pool, game.id).await.expect("fp after"), before);
    assert_eq!(
        fingerprint(&pool, "pokemon").await.expect("pokemon stayed"),
        kept
    );

    verify_one_piece_site_preservation(&pool)
        .await
        .expect("one_piece");

    cleanup(&pool, &[game.id, "pokemon", "one_piece"])
        .await
        .expect("post-clean");
}

async fn seed_one_piece(pool: &PgPool) -> Result<()> {
    sqlx::query(
        "insert into public.limitless_public_tournaments \
         (tournament_id, game_id, name, format, format_label, tournament_date, player_count) values \
         ('one_piece:447', 'one_piece', 'Treasure Cup', 'OP16', 'OP16', '2026-06-06', 128), \
         ('one_piece:abcdef123456', 'one_piece', 'Online Cup', 'Extra', 'Extra', '2026-07-01', 32)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "insert into public.limitless_public_decks \
         (deck_id, game_id, name, format, format_label, rank, points, share, regional_wins, regional_top8) \
         values ('one_piece:101', 'one_piece', 'Blue/Yellow Nami', 'OP16', 'OP16', 1, 420, 18.500, 7, 22)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "insert into public.limitless_public_deck_core_cards \
         (deck_id, game_id, card_key, display_name, count, inclusion_share) \
         values ('one_piece:101', 'one_piece', 'OP18-THE', 'OP18-THE', 1, 100)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "insert into public.limitless_public_decklists \
         (decklist_id, game_id, tournament_id, tournament_name, tournament_date, deck_id, player_name, \"placing\") values \
         ('one_piece:6762', 'one_piece', 'one_piece:447', 'Treasure Cup', '2026-06-06', 'one_piece:101', 'Player One', 5), \
         ('one_piece:6763', 'one_piece', 'one_piece:447', 'Treasure Cup', '2026-06-06', 'one_piece:999', 'Player Two', 6)",
    )
    .execute(pool)
    .await?;
    sqlx::query(
        "insert into public.limitless_public_decklist_cards \
         (decklist_id, game_id, section, card_key, card_name, count, set_code, collector_number) values \
         ('one_piece:6762', 'one_piece', 'leader', 'OP11-041', 'Nami', 1, 'OP11', '041'), \
         ('one_piece:6763', 'one_piece', 'leader', 'OP11-041', 'Nami', 1, 'OP11', '041')",
    )
    .execute(pool)
    .await?;
    Ok(())
}

async fn verify_one_piece_site_preservation(pool: &PgPool) -> Result<()> {
    let op = Game {
        id: "one_piece",
        apis: &["OP"],
        format: "OP16",
    };
    seed_one_piece(pool).await?;

    assert_eq!(
        store::newest_stored_format(pool, &op).await?.as_deref(),
        Some("OP16"),
        "numeric site event wins over newer API event format"
    );
    let site_events = store::events(pool, &op).await?;
    assert_eq!(site_events.len(), 1);
    assert_eq!(site_events[0].0, "one_piece:447");

    let win = archetypes::one_piece_window(&site_events, "2026-01-01");
    let cards = deck_cards(pool, &op, &win).await?;
    let has_cards = carded(pool, &op, &win).await?;
    let best = finishes(pool, &op, &win).await?;
    let existing = existing_decks(pool, &op).await?;
    let computed = archetypes::one_piece_core(&existing, cards, &has_cards, &best);
    let (updated, core_n) = write_one_piece_archetypes(pool, &op, &computed, true).await?;
    assert_eq!((updated, core_n), (1, 1));

    let deck = sqlx::query(
        "select name, format, rank, points, share::double precision as share, raw \
         from public.limitless_public_decks where deck_id = 'one_piece:101'",
    )
    .fetch_one(pool)
    .await?;
    assert_eq!(deck.get::<String, _>("name"), "Blue/Yellow Nami");
    assert_eq!(
        deck.get::<Option<String>, _>("format").as_deref(),
        Some("OP16")
    );
    assert_eq!(deck.get::<Option<i32>, _>("rank"), Some(1));
    assert_eq!(deck.get::<i32, _>("points"), 420);
    assert_eq!(deck.get::<f64, _>("share"), 18.5);
    assert_eq!(
        deck.get::<serde_json::Value, _>("raw")["featured"]["list"],
        "6762"
    );

    let core_keys: Vec<(String, String)> = sqlx::query_as(
        "select deck_id, card_key from public.limitless_public_deck_core_cards \
         where game_id = 'one_piece' order by deck_id, card_key",
    )
    .fetch_all(pool)
    .await?;
    assert_eq!(
        core_keys,
        vec![("one_piece:101".to_string(), "OP11-041".to_string())],
        "old wrong core card dropped; non-existent archetype gets no core cards"
    );
    Ok(())
}
