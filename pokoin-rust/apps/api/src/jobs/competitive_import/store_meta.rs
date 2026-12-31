//! Archetype stats, core cards and player rankings read from the recent-event window
//! and written per game. Every query is bound to `game_id = $1`.
use super::archetypes::{self, Archetype, CoreCard, DeckCard, DeckStat, Finish};
use super::rows;
use super::store::PLAYER_SQL;
use super::Game;
use anyhow::Result;
use serde_json::json;
use sqlx::{FromRow, PgPool, Row};
use std::collections::HashMap;

/// As many players of a game as the ranking of the site shows.
const RANKED: usize = 250;

const RESET_ARCHETYPES_SQL: &str = "
  update public.limitless_public_decks
  set rank = null, points = 0, share = 0, updated_at = now()
  where game_id = $1";

const ARCHETYPE_SQL: &str = "
  insert into public.limitless_public_decks
    (deck_id, game_id, name, format, format_label, rank, points, share,
     regional_wins, regional_top8, raw, source, updated_at)
  values ($1, $2, $3, $4, $4, $5::integer, $6::integer, $7::numeric,
          $8::integer, $9::integer, $10::jsonb, 'limitless-api', now())
  on conflict (deck_id) do update set
    game_id = excluded.game_id, name = excluded.name,
    format = coalesce(nullif(limitless_public_decks.format, ''), excluded.format),
    format_label = coalesce(nullif(limitless_public_decks.format_label, ''), excluded.format_label),
    rank = excluded.rank, points = excluded.points, share = excluded.share,
    regional_wins = excluded.regional_wins, regional_top8 = excluded.regional_top8,
    raw = limitless_public_decks.raw || excluded.raw, updated_at = now()";

/// Clears every core card of this game before writing the fresh ones, so wrong core
/// cards (`OP18-THE`, `EB05-ONE`) and archetypes without lists keep nothing stale.
const DROP_GAME_CORE_SQL: &str = "
  delete from public.limitless_public_deck_core_cards where game_id = $1";

const EXISTING_DECKS_SQL: &str = "
  select deck_id from public.limitless_public_decks where game_id = $1 order by deck_id";

/// Updates only `raw.featured` on an existing One Piece archetype, leaving rank,
/// points, share, wins, top8, name and format untouched.
const ONE_PIECE_FEATURED_SQL: &str = "
  update public.limitless_public_decks
  set raw = raw || jsonb_build_object('featured', $3::jsonb), updated_at = now()
  where deck_id = $1 and game_id = $2";

const CORE_SQL: &str = "
  insert into public.limitless_public_deck_core_cards
    (deck_id, game_id, card_key, display_name, count, inclusion_share, set_code, collector_number, updated_at)
  values ($1, $2, $3, $4, $5::numeric, $6::numeric, $7, $8, now())
  on conflict (deck_id, card_key) do update set
    game_id = excluded.game_id, display_name = excluded.display_name, count = excluded.count,
    inclusion_share = excluded.inclusion_share,
    set_code = coalesce(excluded.set_code, limitless_public_deck_core_cards.set_code),
    collector_number = coalesce(excluded.collector_number, limitless_public_deck_core_cards.collector_number),
    updated_at = now()";

const STATS_SQL: &str = "
  select s.deck_id as id, coalesce(min(nullif(coalesce(s.deck_name, ''), '')), '') as name,
         count(*) as entries,
         count(*) filter (where s.\"placing\" = 1) as firsts,
         count(*) filter (where s.\"placing\" between 2 and 4) as fourths,
         count(*) filter (where s.\"placing\" between 5 and 8) as eighths,
         count(*) filter (where s.\"placing\" > 8) as rest
  from public.limitless_public_tournament_standings s
  where s.game_id = $1 and s.tournament_id = any($2) and coalesce(s.deck_id, '') <> ''
  group by 1";

const CARDED_SQL: &str = "
  select l.deck_id as id, count(distinct l.decklist_id) as carded
  from public.limitless_public_decklists l
  where l.game_id = $1 and l.tournament_id = any($2) and coalesce(l.deck_id, '') <> ''
    and exists (select 1 from public.limitless_public_decklist_cards c where c.decklist_id = l.decklist_id)
  group by 1";

const CARDS_SQL: &str = "
  select l.deck_id as deck, c.card_key as key, min(c.card_name) as name,
         min(c.set_code) as set_code, min(c.collector_number) as number,
         count(distinct c.decklist_id) as lists,
         (mode() within group (order by c.count))::double precision as usual
  from public.limitless_public_decklists l
  join public.limitless_public_decklist_cards c on c.decklist_id = l.decklist_id
  where l.game_id = $1 and l.tournament_id = any($2) and coalesce(l.deck_id, '') <> ''
  group by 1, 2";

/// The list an archetype is shown by: its best finish over the window, preferring
/// lists that have cards.
const FINISH_SQL: &str = "
  select distinct on (l.deck_id) l.deck_id as deck, coalesce(l.decklist_id, '') as list,
         coalesce(l.\"placing\", 999999) as placing,
         coalesce(l.tournament_name, '') as event, coalesce(l.player_name, '') as player
  from public.limitless_public_decklists l
  where l.game_id = $1 and l.tournament_id = any($2) and coalesce(l.deck_id, '') <> ''
  order by l.deck_id,
           (not exists (select 1 from public.limitless_public_decklist_cards c where c.decklist_id = l.decklist_id)),
           coalesce(l.\"placing\", 999999), l.tournament_date desc nulls last, l.decklist_id";

const PLAYERS_SQL: &str = "
  select s.player_id as id, coalesce(min(nullif(coalesce(s.player_name, ''), '')), '') as name,
         coalesce(min(nullif(coalesce(s.country, ''), '')), '') as country,
         count(*) filter (where s.\"placing\" = 1) as firsts,
         count(*) filter (where s.\"placing\" between 2 and 4) as fourths,
         count(*) filter (where s.\"placing\" between 5 and 8) as eighths,
         count(*) filter (where s.\"placing\" > 8) as rest
  from public.limitless_public_tournament_standings s
  where s.game_id = $1 and s.tournament_id = any($2) and coalesce(s.player_id, '') <> ''
  group by 1";

#[derive(FromRow)]
struct Stat {
    id: String,
    name: String,
    entries: i64,
    firsts: i64,
    fourths: i64,
    eighths: i64,
    rest: i64,
}

#[derive(FromRow)]
struct CardRow {
    deck: String,
    key: String,
    name: String,
    set_code: Option<String>,
    number: Option<String>,
    lists: i64,
    usual: Option<f64>,
}

#[derive(FromRow)]
struct Carded {
    id: String,
    carded: i64,
}

#[derive(FromRow)]
struct Best {
    deck: String,
    list: String,
    placing: i32,
    event: String,
    player: String,
}

/// A player's window numbers, in the shape `raw` holds them.
#[derive(FromRow)]
pub(super) struct Ranking {
    pub id: String,
    pub name: String,
    pub country: Option<String>,
    pub firsts: i64,
    pub fourths: i64,
    pub eighths: i64,
    pub rest: i64,
    #[sqlx(default)]
    pub rank: i64,
    #[sqlx(default)]
    pub points: i64,
}

pub(super) async fn stats(pool: &PgPool, game: &Game, window: &[String]) -> Result<Vec<DeckStat>> {
    let rows = sqlx::query_as::<_, Stat>(STATS_SQL)
        .bind(game.id)
        .bind(window)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| DeckStat {
            id: row.id,
            name: row.name,
            entries: row.entries,
            firsts: row.firsts,
            fourths: row.fourths,
            eighths: row.eighths,
            rest: row.rest,
        })
        .collect())
}

pub(super) async fn deck_cards(
    pool: &PgPool,
    game: &Game,
    window: &[String],
) -> Result<Vec<DeckCard>> {
    let rows = sqlx::query_as::<_, CardRow>(CARDS_SQL)
        .bind(game.id)
        .bind(window)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| DeckCard {
            deck: row.deck,
            key: row.key,
            name: row.name,
            set: row.set_code.filter(|set| !set.is_empty()),
            number: row.number.filter(|number| !number.is_empty()),
            lists: row.lists,
            count: row.usual.unwrap_or(1.0).max(1.0),
        })
        .collect())
}

pub(super) async fn carded(
    pool: &PgPool,
    game: &Game,
    window: &[String],
) -> Result<HashMap<String, i64>> {
    let rows = sqlx::query_as::<_, Carded>(CARDED_SQL)
        .bind(game.id)
        .bind(window)
        .fetch_all(pool)
        .await?;
    Ok(rows.into_iter().map(|row| (row.id, row.carded)).collect())
}

pub(super) async fn finishes(
    pool: &PgPool,
    game: &Game,
    window: &[String],
) -> Result<HashMap<String, Finish>> {
    let rows = sqlx::query_as::<_, Best>(FINISH_SQL)
        .bind(game.id)
        .bind(window)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            (
                row.deck,
                Finish {
                    list: row.list,
                    placing: row.placing as i64,
                    event: row.event,
                    player: row.player,
                },
            )
        })
        .collect())
}

/// The players of the window, ranked by the scraper's rule for a player.
pub(super) async fn rankings(
    pool: &PgPool,
    game: &Game,
    window: &[String],
) -> Result<Vec<Ranking>> {
    let mut rows = sqlx::query_as::<_, Ranking>(PLAYERS_SQL)
        .bind(game.id)
        .bind(window)
        .fetch_all(pool)
        .await?;
    for player in &mut rows {
        player.points =
            archetypes::player_points(player.firsts, player.fourths, player.eighths, player.rest);
    }
    rows.sort_by(|a, b| {
        b.points
            .cmp(&a.points)
            .then(b.firsts.cmp(&a.firsts))
            .then((b.fourths + b.eighths).cmp(&(a.fourths + a.eighths)))
            .then_with(|| a.name.cmp(&b.name))
    });
    for (index, player) in rows.iter_mut().enumerate().take(RANKED) {
        player.rank = index as i64 + 1;
    }
    Ok(rows)
}

/// The archetypes of one game, and the core cards of each. All previous core cards
/// for this game are cleared first, so wrong cards (`OP18-THE`, `EB05-ONE`) and
/// archetypes without lists keep none.
pub(super) async fn write_archetypes(
    pool: &PgPool,
    game: &Game,
    format: &str,
    rows: &[Archetype],
    apply: bool,
) -> Result<(usize, usize)> {
    let core_total = rows.iter().map(|row| row.core.len()).sum::<usize>();
    if !apply {
        return Ok((rows.len(), core_total));
    }
    let prefix = format!("{}:", game.id);
    let mut tx = pool.begin().await?;
    sqlx::query(DROP_GAME_CORE_SQL)
        .bind(game.id)
        .execute(&mut *tx)
        .await?;
    sqlx::query(RESET_ARCHETYPES_SQL)
        .bind(game.id)
        .execute(&mut *tx)
        .await?;
    for archetype in rows {
        let featured = archetype.featured.as_ref().map(|finish| {
            let public_list = finish.list.strip_prefix(&prefix).unwrap_or(&finish.list);
            json!({
                "list": public_list,
                "place": finish.placing.to_string(),
                "event": finish.event,
                "player": finish.player,
            })
        });
        sqlx::query(ARCHETYPE_SQL)
            .bind(&archetype.id)
            .bind(game.id)
            .bind(&archetype.name)
            .bind(format)
            .bind(archetype.rank as i32)
            .bind(archetype.points as i32)
            .bind(archetype.share)
            .bind(archetype.firsts as i32)
            .bind(archetype.top8 as i32)
            .bind(json!({ "short": archetype.name, "featured": featured }).to_string())
            .execute(&mut *tx)
            .await?;
        for core in &archetype.core {
            sqlx::query(CORE_SQL)
                .bind(&archetype.id)
                .bind(game.id)
                .bind(&core.key)
                .bind(&core.name)
                .bind(core.count)
                .bind(core.share)
                .bind(&core.set)
                .bind(&core.number)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok((rows.len(), core_total))
}

/// Archetype ids that already have a row in `limitless_public_decks` for `game`.
pub(super) async fn existing_decks(pool: &PgPool, game: &Game) -> Result<Vec<String>> {
    let rows = sqlx::query(EXISTING_DECKS_SQL)
        .bind(game.id)
        .fetch_all(pool)
        .await?;
    Ok(rows
        .iter()
        .filter_map(|row| row.try_get::<String, _>("deck_id").ok())
        .collect())
}

/// One Piece archetype pass: leaves rank/points/share/name/format/wins untouched,
/// clears all old One Piece core cards, writes core cards only for existing rows,
/// and updates `raw.featured` when the archetype has a carded list in the window.
pub(super) async fn write_one_piece_archetypes(
    pool: &PgPool,
    game: &Game,
    rows: &[(String, Option<Finish>, Vec<CoreCard>)],
    apply: bool,
) -> Result<(usize, usize)> {
    let core_total: usize = rows.iter().map(|(_, _, core)| core.len()).sum();
    let updated = rows
        .iter()
        .filter(|(_, featured, core)| featured.is_some() || !core.is_empty())
        .count();
    if !apply {
        return Ok((updated, core_total));
    }
    let prefix = format!("{}:", game.id);
    let mut tx = pool.begin().await?;
    sqlx::query(DROP_GAME_CORE_SQL)
        .bind(game.id)
        .execute(&mut *tx)
        .await?;
    for (deck_id, featured, core_list) in rows {
        if let Some(finish) = featured {
            let public_list = finish.list.strip_prefix(&prefix).unwrap_or(&finish.list);
            let value = json!({
                "list": public_list,
                "place": finish.placing.to_string(),
                "event": finish.event,
                "player": finish.player,
            });
            sqlx::query(ONE_PIECE_FEATURED_SQL)
                .bind(deck_id)
                .bind(game.id)
                .bind(value.to_string())
                .execute(&mut *tx)
                .await?;
        }
        for core in core_list {
            sqlx::query(CORE_SQL)
                .bind(deck_id)
                .bind(game.id)
                .bind(&core.key)
                .bind(&core.name)
                .bind(core.count)
                .bind(core.share)
                .bind(&core.set)
                .bind(&core.number)
                .execute(&mut *tx)
                .await?;
        }
    }
    tx.commit().await?;
    Ok((updated, core_total))
}

/// The ranking of one game's players.
pub(super) async fn write_rankings(
    pool: &PgPool,
    game: &Game,
    rows: &[Ranking],
    apply: bool,
) -> Result<u64> {
    let some = rows.iter().filter(|row| row.rank > 0).count() as u64;
    if !apply {
        return Ok(some);
    }
    let mut tx = pool.begin().await?;
    for player in rows.iter().filter(|row| row.rank > 0) {
        let raw = json!({
            "rank": player.rank, "points": player.points, "wins": player.firsts,
            "top8": player.fourths + player.eighths, "region": "OT",
        });
        sqlx::query(PLAYER_SQL)
            .bind(&player.id)
            .bind(game.id)
            .bind(&player.name)
            .bind(&player.country)
            .bind(raw.to_string())
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(some)
}

/// Replaces the `Select Options` menu placeholder with the format of the newest
/// event (`OP16` etc.) across every table of this game.
pub(super) async fn fix_placeholder_format(
    pool: &PgPool,
    game: &Game,
    format: &str,
    apply: bool,
) -> Result<u64> {
    if !apply || format.trim().is_empty() || rows::is_placeholder(format) {
        return Ok(0);
    }
    const UPDATES: [&str; 4] = [
        "update public.limitless_public_tournaments set format = $2, format_label = $2, updated_at = now()
         where game_id = $1 and (lower(trim(coalesce(format, ''))) = 'select options'
                                 or lower(trim(coalesce(format_label, ''))) = 'select options')",
        "update public.limitless_public_decks set format = $2, format_label = $2, updated_at = now()
         where game_id = $1 and (lower(trim(coalesce(format, ''))) = 'select options'
                                 or lower(trim(coalesce(format_label, ''))) = 'select options')",
        "update public.limitless_public_deck_results set format = $2, updated_at = now()
         where game_id = $1 and lower(trim(coalesce(format, ''))) = 'select options'",
        "update public.limitless_public_decklists set format = $2, updated_at = now()
         where game_id = $1 and lower(trim(coalesce(format, ''))) = 'select options'",
    ];
    let mut tx = pool.begin().await?;
    let mut fixed = 0;
    for sql in UPDATES {
        fixed += sqlx::query(sql)
            .bind(game.id)
            .bind(format)
            .execute(&mut *tx)
            .await?
            .rows_affected();
    }
    fixed += sqlx::query(
        "update public.limitless_public_meta
         set value = jsonb_set(value, '{format}', to_jsonb($2::text), true), updated_at = now()
         where game_id = $1 and lower(trim(coalesce(value ->> 'format', ''))) = 'select options'",
    )
    .bind(game.id)
    .bind(format)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    Ok(fixed)
}
