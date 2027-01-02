//! `job deck-card-facts [--game=<id>|all] [--apply]`
//!
//! Reads a daily TCGCSV snapshot directory (`TCGCSV_SNAPSHOT_DIR`), active
//! product links (`TCGCSV_DATABASE_URL`), and each game's catalog singles
//! (`marketplace_search_candidates`), then packs the normalized playable card
//! facts of each game into one row of `public.deck_card_lists`, the bytes
//! `/api/deck-cards` serves. Dry run unless `--apply`. See `docs/DECKS.md`.

mod csv;
mod mapping;
mod matching;
mod pack;

#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgSslMode};
use sqlx::PgPool;

use super::{text, Options};
use matching::{CatalogCard, Matcher};
use pack::CardList;

/// `(game_id, tcgcsv_category_ids)` for every supported game.
pub(super) const GAMES: [(&str, &[i32]); 28] = [
    ("pokemon", &[3, 85]),
    ("one_piece", &[68]),
    ("riftbound", &[89]),
    ("magic", &[1]),
    ("yugioh", &[2]),
    ("lorcana", &[71]),
    ("flesh_and_blood", &[62]),
    ("digimon", &[63]),
    ("dragon_ball_super", &[80, 27]),
    ("vanguard", &[16]),
    ("star_wars", &[79]),
    ("union_arena", &[81]),
    ("gundam", &[86]),
    ("sorcery", &[77]),
    ("weiss_schwarz", &[20]),
    ("battle_spirits_saga", &[72]),
    ("final_fantasy", &[24]),
    ("shadowverse_evolve", &[73]),
    ("grand_archive", &[74]),
    ("universus", &[25]),
    ("wixoss", &[67]),
    ("hololive", &[87]),
    ("cookierun", &[90]),
    ("alpha_clash", &[78]),
    ("godzilla", &[88]),
    ("force_of_will", &[17]),
    ("elestrals", &[83]),
    ("metazoo", &[66]),
];

const CATALOG_SQL: &str = "
  select card_id, coalesce(name, '') as name,
         coalesce(card_number, '') as card_number,
         coalesce(set_name, '') as set_name,
         coalesce(product_variant, '') as product_variant,
         coalesce(nullif(homepage_image_url, ''),
                  nullif(preview_image_url, ''),
                  nullif(cdn_image_url, ''),
                  nullif(image_url, ''),
                  '') as image_url
  from public.marketplace_search_candidates
  where item_kind = 'single'
  order by card_id asc";

const LINKS_SQL: &str = "
  select card_id, product_id
  from public.pokoin_product_links
  where active and game = $1";

const STORED_COUNT_SQL: &str = "
  select coalesce(max(printings), 0)::bigint
  from public.deck_card_lists
  where game_id = $1";

const STORE_SQL: &str = "
  insert into public.deck_card_lists (game_id, version, printings, cards, body)
  values ($1, $2, $3, $4, $5)
  on conflict (game_id) do update set
    version = excluded.version,
    printings = excluded.printings,
    cards = excluded.cards,
    body = excluded.body,
    built_at = now()
  where deck_card_lists.version is distinct from excluded.version";

/// Decide whether a new matched count may replace the stored count (80% floor).
pub(crate) fn passes_safety_floor(stored: i64, new_count: usize) -> bool {
    if stored <= 0 {
        return true;
    }
    (new_count as i128) * 5 >= (stored as i128) * 4
}

fn scope(asked: &str) -> Option<Vec<(&'static str, &'static [i32])>> {
    if asked == "all" {
        return Some(GAMES.to_vec());
    }
    GAMES
        .iter()
        .copied()
        .find(|(id, _)| *id == asked)
        .map(|entry| vec![entry])
}

trait Store {
    async fn stored_count(&self, game: &str) -> Result<i64>;
    /// Store the list; `false` when the stored one is already this version.
    async fn apply(&self, game: &str, list: &CardList) -> Result<bool>;
}

struct LiveStore {
    writer: PgPool,
}

impl Store for LiveStore {
    async fn stored_count(&self, game: &str) -> Result<i64> {
        let count: i64 = sqlx::query_scalar(STORED_COUNT_SQL)
            .bind(game)
            .fetch_one(&self.writer)
            .await?;
        Ok(count)
    }

    async fn apply(&self, game: &str, list: &CardList) -> Result<bool> {
        let done = sqlx::query(STORE_SQL)
            .bind(game)
            .bind(&list.version)
            .bind(i32::try_from(list.printings)?)
            .bind(i32::try_from(list.cards)?)
            .bind(&list.body)
            .execute(&self.writer)
            .await?;
        Ok(done.rows_affected() > 0)
    }
}

async fn process_game(
    store: &impl Store,
    game: &str,
    cards: &[CatalogCard],
    links: &HashMap<i64, i64>,
    products: &BTreeMap<i64, csv::Product>,
    apply: bool,
) -> Result<Value> {
    let matcher = Matcher::new(game, products);
    let mut matched = Vec::new();
    let mut not_deck_cards = 0usize;
    let mut by_source: BTreeMap<&'static str, usize> = BTreeMap::new();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();

    for card in cards {
        if let Some((row, product)) = matcher.match_card_with_product(card, links) {
            if mapping::is_not_deck_card(game, product) {
                not_deck_cards += 1;
                continue;
            }
            *by_source.entry(row.source.as_str()).or_default() += 1;
            *kinds.entry(row.fact.kind.clone()).or_default() += 1;
            matched.push(row);
        }
    }

    // Without the stored count the 80% floor cannot be judged, so a write stops here; a dry run may run before the table exists.
    let stored = match store.stored_count(game).await {
        Ok(count) => count,
        Err(error) if apply => return Err(error.context("count the stored printings")),
        Err(_) => 0,
    };
    let mut line = json!({
        "job": "deck-card-facts",
        "game": game,
        "apply": apply,
        "cards": cards.len(),
        "matched": matched.len(),
        "notDeckCards": not_deck_cards,
        "stored": stored,
        "bySource": by_source,
        "kinds": kinds,
    });
    if apply && !passes_safety_floor(stored, matched.len()) {
        line["refused"] = json!(true);
        line["reason"] = json!(format!(
            "new count {} is under 80% of stored count {stored}",
            matched.len()
        ));
        return Ok(line);
    }
    if matched.is_empty() {
        return Ok(line);
    }
    let list = pack::pack(game, &matched, cards)?;
    line["playable"] = json!(list.cards);
    line["bytes"] = json!(list.body.len());
    line["version"] = json!(list.version);
    if apply {
        line["written"] = json!(store.apply(game, &list).await?);
    }
    Ok(line)
}

pub(super) async fn run(options: &Options) -> Result<()> {
    let asked = options.game.as_deref().unwrap_or("all");
    let Some(games) = scope(asked) else {
        let names: Vec<&str> = GAMES.iter().map(|(id, _)| *id).collect();
        bail!(
            "unknown game {asked}; --game=all or one of {}",
            names.join(", ")
        );
    };

    let snapshot_dir = std::env::var("TCGCSV_SNAPSHOT_DIR")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .context("TCGCSV_SNAPSHOT_DIR is required")?;
    if !snapshot_dir.is_dir() {
        bail!(
            "TCGCSV_SNAPSHOT_DIR is not a directory: {}",
            snapshot_dir.display()
        );
    }

    let tcgcsv_pool = connect_tcgcsv().await?;
    let db = pokoin_external::db::DbPools::from_env(2).await?;
    let store = LiveStore {
        writer: db.writer()?,
    };

    let mut refused = Vec::new();
    let mut failed = Vec::new();
    for (game, categories) in games {
        match run_one(
            &snapshot_dir,
            &tcgcsv_pool,
            &db,
            &store,
            game,
            categories,
            options.apply,
        )
        .await
        {
            Ok(line) => {
                if line.get("refused").and_then(Value::as_bool) == Some(true) {
                    refused.push(game);
                }
                println!("{line}");
            }
            Err(error) => {
                println!(
                    "{}",
                    json!({ "job": "deck-card-facts", "game": game, "error": error.to_string() })
                );
                failed.push(game);
            }
        }
    }
    if !refused.is_empty() || !failed.is_empty() {
        let mut parts = Vec::new();
        if !refused.is_empty() {
            parts.push(format!("refused {}", refused.join(", ")));
        }
        if !failed.is_empty() {
            parts.push(format!("failed {}", failed.join(", ")));
        }
        bail!("deck-card-facts incomplete: {}", parts.join("; "));
    }
    Ok(())
}

async fn run_one(
    snapshot_dir: &Path,
    tcgcsv_pool: &PgPool,
    db: &pokoin_external::db::DbPools,
    store: &LiveStore,
    game: &str,
    categories: &[i32],
    apply: bool,
) -> Result<Value> {
    let products = csv::load_categories(snapshot_dir, categories)?;
    let links = load_links(tcgcsv_pool, game).await?;
    let cards = load_catalog(db, game).await?;
    process_game(store, game, &cards, &links, &products, apply).await
}

async fn connect_tcgcsv() -> Result<PgPool> {
    let url = std::env::var("TCGCSV_DATABASE_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .context("TCGCSV_DATABASE_URL is required")?;
    let mut options = PgConnectOptions::from_str(&url).context("invalid TCGCSV_DATABASE_URL")?;
    options = if std::env::var("TCGCSV_DATABASE_SSL").as_deref() == Ok("0") {
        options.ssl_mode(PgSslMode::Disable)
    } else {
        options.ssl_mode(PgSslMode::VerifyFull)
    };
    PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_secs(8))
        .connect_with(options)
        .await
        .context("TCGCSV database connect failed")
}

async fn load_links(pool: &PgPool, game: &str) -> Result<HashMap<i64, i64>> {
    let rows: Vec<(i64, i64)> = sqlx::query_as(LINKS_SQL)
        .bind(game)
        .fetch_all(pool)
        .await
        .with_context(|| format!("load pokoin_product_links for {game}"))?;
    Ok(rows.into_iter().collect())
}

async fn load_catalog(db: &pokoin_external::db::DbPools, game: &str) -> Result<Vec<CatalogCard>> {
    let rows = db.query(game, CATALOG_SQL, &[]).await?;
    let mut cards = Vec::with_capacity(rows.len());
    for row in rows {
        let Ok(card_id) = text(row.get("card_id")).parse::<i64>() else {
            continue;
        };
        if card_id <= 0 {
            continue;
        }
        cards.push(CatalogCard {
            card_id,
            name: text(row.get("name")),
            card_number: text(row.get("card_number")),
            set_name: text(row.get("set_name")),
            product_variant: text(row.get("product_variant")),
            image_url: text(row.get("image_url")),
        });
    }
    Ok(cards)
}
