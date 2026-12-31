//! The rows in the tables: what a run may still fetch, and what it writes for
//! events, standings, decklists, One Piece list pages and placeholder cleanup.
//! Every statement names the game it means, so no Pokémon row is read for writing
//! or touched. Without `apply` a write returns the rows it would have sent and
//! sends none of them.
use super::rows::{self, Card, Event, Stamp, Standing};
use super::Game;
use anyhow::Result;
use serde_json::{json, Value};
use sqlx::{PgPool, Row, Transaction};
use std::collections::HashMap;

const KNOWN_SQL: &str = "
  select tournament_id,
         case when (raw -> 'api') is not null
              then coalesce((raw -> 'api' ->> 'at')::bigint, 0)
              else null end as at
  from public.limitless_public_tournaments
  where game_id = $1";

const EVENTS_SQL: &str = "
  select tournament_id, to_char(tournament_date, 'YYYY-MM-DD') as day
  from public.limitless_public_tournaments
  where game_id = $1
  order by tournament_date desc nulls last, tournament_id desc";

const ONE_PIECE_EVENTS_SQL: &str = r#"
  select tournament_id, to_char(tournament_date, 'YYYY-MM-DD') as day
  from public.limitless_public_tournaments
  where game_id = $1 and tournament_id ~ '^one_piece:[1-9][0-9]*$'
  order by tournament_date desc nulls last, tournament_id desc"#;

const NEWEST_FORMAT_SQL: &str = "
  select coalesce(nullif(trim(format_label), ''), nullif(trim(format), '')) as fmt
  from public.limitless_public_tournaments
  where game_id = $1
    and coalesce(nullif(trim(format_label), ''), nullif(trim(format), '')) is not null
    and lower(trim(coalesce(nullif(trim(format_label), ''), format))) <> 'select options'
  order by tournament_date desc nulls last, tournament_id desc
  limit 1";

const ONE_PIECE_NEWEST_FORMAT_SQL: &str = r#"
  select coalesce(nullif(trim(format_label), ''), nullif(trim(format), '')) as fmt
  from public.limitless_public_tournaments
  where game_id = $1
    and tournament_id ~ '^one_piece:[1-9][0-9]*$'
    and coalesce(nullif(trim(format_label), ''), nullif(trim(format), '')) is not null
    and lower(trim(coalesce(nullif(trim(format_label), ''), format))) <> 'select options'
  order by tournament_date desc nulls last, length(tournament_id) desc, tournament_id desc
  limit 1"#;

/// A name is only replaced when the answer has one: an event the API does not know
/// keeps its row, and a cookie banner is never written. A date before 2015 is no
/// date, so one stored is dropped when this answer has nothing better.
const EVENT_SQL: &str = "
  insert into public.limitless_public_tournaments
    (tournament_id, game_id, name, country, format, format_label, tournament_date, player_count,
     winner_player_id, winner_name, source, source_url, raw, source_fetched_at, updated_at)
  values ($1, $2, coalesce($3, $1), $4, $5, $6, $7::date, $8::integer, $9, $10,
          'limitless-api', $11, $12::jsonb, now(), now())
  on conflict (tournament_id) do update set
    game_id = excluded.game_id,
    name = coalesce($3, limitless_public_tournaments.name),
    country = coalesce(excluded.country, limitless_public_tournaments.country),
    format = coalesce(excluded.format, limitless_public_tournaments.format),
    format_label = coalesce(excluded.format_label, limitless_public_tournaments.format_label),
    tournament_date = coalesce(
      excluded.tournament_date,
      case when limitless_public_tournaments.tournament_date < date '2015-01-01'
           then null else limitless_public_tournaments.tournament_date end
    ),
    player_count = coalesce(nullif(excluded.player_count, 0), limitless_public_tournaments.player_count),
    winner_player_id = coalesce(excluded.winner_player_id, limitless_public_tournaments.winner_player_id),
    winner_name = coalesce(excluded.winner_name, limitless_public_tournaments.winner_name),
    source = excluded.source,
    source_url = coalesce(excluded.source_url, limitless_public_tournaments.source_url),
    raw = excluded.raw || limitless_public_tournaments.raw
          || jsonb_build_object(
               'api', excluded.raw -> 'api',
               'status', excluded.raw -> 'status',
               'dateLabel', excluded.raw -> 'dateLabel'
             ),
    source_fetched_at = excluded.source_fetched_at, updated_at = now()";

const STANDINGS_SQL: &str = "
  insert into public.limitless_public_tournament_standings
    (tournament_id, game_id, \"placing\", player_id, player_name, country, deck_id, deck_name,
     decklist_id, source_url, raw, updated_at)
  values ($1, $2, $3::integer, $4, $5, $6, $7, $8, $9, $10, $11::jsonb, now())
  on conflict (tournament_id, \"placing\", player_name) do update set
    game_id = excluded.game_id,
    player_id = coalesce(excluded.player_id, limitless_public_tournament_standings.player_id),
    country = coalesce(excluded.country, limitless_public_tournament_standings.country),
    deck_id = coalesce(excluded.deck_id, limitless_public_tournament_standings.deck_id),
    deck_name = coalesce(excluded.deck_name, limitless_public_tournament_standings.deck_name),
    decklist_id = coalesce(excluded.decklist_id, limitless_public_tournament_standings.decklist_id),
    source_url = coalesce(excluded.source_url, limitless_public_tournament_standings.source_url),
    raw = limitless_public_tournament_standings.raw || excluded.raw, updated_at = now()";

const LIST_SQL: &str = "
  insert into public.limitless_public_decklists
    (decklist_id, game_id, tournament_id, tournament_name, tournament_date, deck_id, deck_name,
     player_id, player_name, country, \"placing\", format, source_url, updated_at)
  values ($1, $2, $3, $4, $5::date, $6, $7, $8, $9, $10, $11::integer, $12, $13, now())
  on conflict (decklist_id) do update set
    game_id = excluded.game_id,
    tournament_id = coalesce(excluded.tournament_id, limitless_public_decklists.tournament_id),
    tournament_name = coalesce(excluded.tournament_name, limitless_public_decklists.tournament_name),
    tournament_date = coalesce(excluded.tournament_date, limitless_public_decklists.tournament_date),
    deck_id = coalesce(excluded.deck_id, limitless_public_decklists.deck_id),
    deck_name = coalesce(excluded.deck_name, limitless_public_decklists.deck_name),
    player_id = coalesce(excluded.player_id, limitless_public_decklists.player_id),
    player_name = coalesce(excluded.player_name, limitless_public_decklists.player_name),
    country = coalesce(excluded.country, limitless_public_decklists.country),
    \"placing\" = coalesce(excluded.\"placing\", limitless_public_decklists.\"placing\"),
    format = coalesce(excluded.format, limitless_public_decklists.format),
    source_url = coalesce(excluded.source_url, limitless_public_decklists.source_url), updated_at = now()";

const DROP_CARDS_SQL: &str = "
  delete from public.limitless_public_decklist_cards where decklist_id = $1 and game_id = $2";

const CARD_SQL: &str = "
  insert into public.limitless_public_decklist_cards
    (decklist_id, game_id, section, card_key, card_name, count, set_code, collector_number, source_url, updated_at)
  values ($1, $2, $3, $4, $5, $6::numeric, $7, $8, $9, now())
  on conflict (decklist_id, section, card_key) do update set
    game_id = excluded.game_id, card_name = excluded.card_name, count = excluded.count,
    set_code = coalesce(excluded.set_code, limitless_public_decklist_cards.set_code),
    collector_number = coalesce(excluded.collector_number, limitless_public_decklist_cards.collector_number),
    source_url = coalesce(excluded.source_url, limitless_public_decklist_cards.source_url), updated_at = now()";

/// The archetype a standing names. Its rank, points and share belong to the pass that
/// reads the window, so this only makes the row exist and names it.
const DECK_SQL: &str = "
  insert into public.limitless_public_decks
    (deck_id, game_id, name, format, format_label, source, raw, source_fetched_at, updated_at)
  values ($1, $2, $3, $4, $4, 'limitless-api', $5::jsonb, now(), now())
  on conflict (deck_id) do update set
    game_id = excluded.game_id, name = excluded.name,
    format = coalesce(excluded.format, limitless_public_decks.format),
    format_label = coalesce(excluded.format_label, limitless_public_decks.format_label),
    raw = limitless_public_decks.raw || excluded.raw, updated_at = now()";

const RESULT_SQL: &str = "
  insert into public.limitless_public_deck_results
    (deck_id, game_id, tournament_id, tournament_name, tournament_date, format, \"placing\",
     placing_label, player_id, player_name, decklist_id, source_url, updated_at)
  values ($1, $2, $3, $4, $5::date, $6, $7::integer, $8, $9, $10, $11, $12, now())
  on conflict (deck_id, tournament_id, \"placing\", player_name) do update set
    game_id = excluded.game_id,
    tournament_name = coalesce(excluded.tournament_name, limitless_public_deck_results.tournament_name),
    tournament_date = coalesce(excluded.tournament_date, limitless_public_deck_results.tournament_date),
    format = coalesce(excluded.format, limitless_public_deck_results.format),
    placing_label = coalesce(excluded.placing_label, limitless_public_deck_results.placing_label),
    player_id = coalesce(excluded.player_id, limitless_public_deck_results.player_id),
    decklist_id = coalesce(excluded.decklist_id, limitless_public_deck_results.decklist_id),
    source_url = coalesce(excluded.source_url, limitless_public_deck_results.source_url), updated_at = now()";

pub(super) const PLAYER_SQL: &str = "
  insert into public.limitless_players (player_id, game_id, display_name, country, raw, source, updated_at)
  values ($1, $2, $3, $4, $5::jsonb, 'limitless-api', now())
  on conflict (player_id) do update set
    game_id = excluded.game_id, display_name = excluded.display_name,
    country = coalesce(excluded.country, limitless_players.country),
    raw = limitless_players.raw || excluded.raw, updated_at = now()";

/// One Piece lists we know by positive number and have no cards for, newest first.
const OPEN_SQL: &str = r#"
  select l.decklist_id from public.limitless_public_decklists l
  where l.game_id = 'one_piece' and l.decklist_id ~ '^one_piece:[1-9][0-9]*$'
    and not exists (select 1 from public.limitless_public_decklist_cards c where c.decklist_id = l.decklist_id)
  order by length(l.decklist_id) desc, l.decklist_id desc
  limit $1"#;

/// Every tournament id already in the table for one game, with its API stamp when
/// a prior run completed it (`None` for rows written by the scraper).
pub(super) async fn known(pool: &PgPool, game: &Game) -> Result<HashMap<String, Option<Stamp>>> {
    let rows = sqlx::query(KNOWN_SQL).bind(game.id).fetch_all(pool).await?;
    Ok(rows
        .iter()
        .map(|row| {
            let id = row
                .try_get::<String, _>("tournament_id")
                .unwrap_or_default();
            let stamp = row
                .try_get::<Option<i64>, _>("at")
                .ok()
                .flatten()
                .map(|at| Stamp { at, lists: 0 });
            (id, stamp)
        })
        .collect())
}

/// The events of one game for the archetype pass, newest first. For `one_piece`,
/// only events from the One Piece site (`one_piece:<number>`) are read.
pub(super) async fn events(pool: &PgPool, game: &Game) -> Result<Vec<(String, Option<String>)>> {
    let sql = if game.id == "one_piece" {
        ONE_PIECE_EVENTS_SQL
    } else {
        EVENTS_SQL
    };
    let rows = sqlx::query(sql).bind(game.id).fetch_all(pool).await?;
    Ok(rows
        .iter()
        .map(|row| {
            let day = row
                .try_get::<Option<String>, _>("day")
                .ok()
                .flatten()
                .filter(|day| day.as_str() >= rows::FIRST_DAY);
            (
                row.try_get::<String, _>("tournament_id")
                    .unwrap_or_default(),
                day,
            )
        })
        .collect())
}

/// The format of the newest stored event of this game that is not a placeholder.
/// For `one_piece`, only numeric-id events from the One Piece site are considered.
pub(super) async fn newest_stored_format(pool: &PgPool, game: &Game) -> Result<Option<String>> {
    let sql = if game.id == "one_piece" {
        ONE_PIECE_NEWEST_FORMAT_SQL
    } else {
        NEWEST_FORMAT_SQL
    };
    let row = sqlx::query(sql).bind(game.id).fetch_optional(pool).await?;
    Ok(row
        .and_then(|r| r.try_get::<Option<String>, _>("fmt").ok().flatten())
        .filter(|fmt| !fmt.trim().is_empty() && !rows::is_placeholder(fmt))
        .map(|fmt| rows::label(&fmt)))
}

/// One event: its row, its standings, its players, the archetypes it names, their
/// results, its lists and their cards — in one transaction, so a run that stops
/// leaves either the whole event or none of it.
pub(super) async fn write_event(
    pool: &PgPool,
    game: &Game,
    event: &Event,
    apply: bool,
) -> Result<u64> {
    let planned = rows::written(event);
    if !apply {
        return Ok(planned);
    }
    let mut tx = pool.begin().await?;
    tournament(&mut tx, game, event).await?;
    for standing in &event.standings {
        standing_row(&mut tx, game, event, standing).await?;
        deck_row(&mut tx, game, event, standing).await?;
        player_row(&mut tx, game, standing, json!({})).await?;
    }
    for list in &event.lists {
        list_row(&mut tx, game, event, list).await?;
    }
    tx.commit().await?;
    Ok(planned)
}

async fn tournament(
    tx: &mut Transaction<'_, sqlx::Postgres>,
    game: &Game,
    event: &Event,
) -> Result<()> {
    sqlx::query(EVENT_SQL)
        .bind(&event.seen.id)
        .bind(game.id)
        .bind(&event.seen.name)
        .bind(&event.country)
        .bind(&event.format)
        .bind(&event.format)
        .bind(&event.seen.day)
        .bind(event.seen.players as i32)
        .bind(&event.winner_id)
        .bind(&event.winner)
        .bind(&event.url)
        .bind(event.raw.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn standing_row(
    tx: &mut Transaction<'_, sqlx::Postgres>,
    game: &Game,
    event: &Event,
    row: &Standing,
) -> Result<()> {
    let record = json!({ "wins": row.wins, "losses": row.losses, "ties": row.ties });
    sqlx::query(STANDINGS_SQL)
        .bind(&event.seen.id)
        .bind(game.id)
        .bind(row.placing as i32)
        .bind(&row.player)
        .bind(&row.name)
        .bind(&row.country)
        .bind(&row.deck)
        .bind(&row.deck_name)
        .bind(&row.list)
        .bind(rows::player_url(&event.seen.api, &row.handle))
        .bind(record.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

async fn deck_row(
    tx: &mut Transaction<'_, sqlx::Postgres>,
    game: &Game,
    event: &Event,
    row: &Standing,
) -> Result<()> {
    let Some(deck) = row.deck.clone() else {
        return Ok(());
    };
    let name = row.deck_name.clone().unwrap_or_default();
    sqlx::query(DECK_SQL)
        .bind(&deck)
        .bind(game.id)
        .bind(&name)
        .bind(&event.format)
        .bind(json!({ "short": name }).to_string())
        .execute(&mut **tx)
        .await?;
    sqlx::query(RESULT_SQL)
        .bind(&deck)
        .bind(game.id)
        .bind(&event.seen.id)
        .bind(event.seen.name.clone().unwrap_or_default())
        .bind(&event.seen.day)
        .bind(&event.format)
        .bind(row.placing as i32)
        .bind(row.placing.to_string())
        .bind(&row.player)
        .bind(&row.name)
        .bind(&row.list)
        .bind(rows::player_url(&event.seen.api, &row.handle))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// A player the standings name. The numbers of the ranking pass arrive later and are
/// merged, so an event never erases a `points` row already there.
async fn player_row(
    tx: &mut Transaction<'_, sqlx::Postgres>,
    game: &Game,
    row: &Standing,
    raw: Value,
) -> Result<()> {
    let Some(id) = row.player.clone() else {
        return Ok(());
    };
    sqlx::query(PLAYER_SQL)
        .bind(&id)
        .bind(game.id)
        .bind(&row.name)
        .bind(&row.country)
        .bind(raw.to_string())
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// A decklist and its cards. Cards are replaced only when this answer has them, so a
/// list the API sends empty keeps the cards the One Piece site filled.
async fn list_row(
    tx: &mut Transaction<'_, sqlx::Postgres>,
    game: &Game,
    event: &Event,
    list: &rows::List,
) -> Result<()> {
    sqlx::query(LIST_SQL)
        .bind(&list.id)
        .bind(game.id)
        .bind(&event.seen.id)
        .bind(&event.seen.name)
        .bind(&event.seen.day)
        .bind(&list.deck)
        .bind(&list.deck_name)
        .bind(&list.player)
        .bind(&list.player_name)
        .bind(&list.country)
        .bind(list.placing as i32)
        .bind(&event.format)
        .bind(&list.url)
        .execute(&mut **tx)
        .await?;
    if list.cards.is_empty() {
        return Ok(());
    }
    drop_cards(tx, game.id, &list.id).await?;
    write_cards(tx, game.id, &list.id, &list.cards, &list.url).await?;
    Ok(())
}

async fn drop_cards(
    tx: &mut Transaction<'_, sqlx::Postgres>,
    game: &str,
    list: &str,
) -> Result<()> {
    sqlx::query(DROP_CARDS_SQL)
        .bind(list)
        .bind(game)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// The cards of one list, in the order the decklist sent them.
async fn write_cards(
    tx: &mut Transaction<'_, sqlx::Postgres>,
    game: &str,
    list: &str,
    cards: &[Card],
    url: &str,
) -> Result<u64> {
    let mut written = 0;
    for card in cards {
        written += sqlx::query(CARD_SQL)
            .bind(list)
            .bind(game)
            .bind(&card.section)
            .bind(&card.key)
            .bind(&card.name)
            .bind(card.count)
            .bind(&card.set)
            .bind(&card.number)
            .bind(url)
            .execute(&mut **tx)
            .await?
            .rows_affected();
    }
    Ok(written)
}

/// The cards of one One Piece list page, on their own: they arrive after the event
/// they belong to has been written.
pub(super) async fn write_one_piece(
    pool: &PgPool,
    list: &str,
    cards: &[Card],
    apply: bool,
) -> Result<u64> {
    if cards.is_empty() {
        return Ok(0);
    }
    let number = list.trim_start_matches("one_piece:");
    let url = format!("https://onepiece.limitlesstcg.com/decks/list/{number}");
    if !apply {
        return Ok(cards.len() as u64);
    }
    let mut tx = pool.begin().await?;
    drop_cards(&mut tx, "one_piece", list).await?;
    let written = write_cards(&mut tx, "one_piece", list, cards, &url).await?;
    tx.commit().await?;
    Ok(written)
}

/// The One Piece lists that still have no cards.
pub(super) async fn open_lists(pool: &PgPool, want: usize) -> Result<Vec<String>> {
    let rows = sqlx::query(OPEN_SQL)
        .bind(want.min(5_000) as i64)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .iter()
        .filter_map(|row| row.try_get::<String, _>("decklist_id").ok())
        .collect())
}

/// The positive numbers of those lists, `one_piece:<number>`. An event id of the API
/// is hex and a scraper list id carries an underscore, so neither reads as a number
/// and the two are never mixed.
pub(super) fn numbers(lists: &[String]) -> Vec<(String, String)> {
    lists
        .iter()
        .filter_map(|list| {
            let number = list.strip_prefix("one_piece:")?;
            (!number.is_empty()
                && number.len() <= 12
                && !number.starts_with('0')
                && number.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| (list.clone(), number.to_string()))
        })
        .collect()
}
