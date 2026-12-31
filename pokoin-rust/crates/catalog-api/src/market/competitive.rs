//! `GET|OPTIONS /api/marketplace-competitive` — multi-TCG Limitless competitive
//! backend backed by Postgres (`limitless_public_*` & `limitless_players`), updated
//! daily from `nespc` via LucinaNet and served from Pi + overflow behind the Rust edge.

use std::collections::{HashMap, HashSet};

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use pokoin_api_common::pg::{self, Bind};
use pokoin_api_common::{http, RouteState};
use serde_json::{json, Value};
use sqlx::PgPool;

use super::common::{failed, num0, num_or_null, with_headers};
use crate::shared::js;

const CORS: [(&str, &str); 4] = [
    ("access-control-allow-origin", "*"),
    ("access-control-allow-methods", "GET, OPTIONS"),
    (
        "access-control-allow-headers",
        "Content-Type, Authorization, x-pokoin-game, x-pokoin-host",
    ),
    ("access-control-max-age", "86400"),
];

const OVERVIEW_CACHE: &str = "public, max-age=120, s-maxage=600, stale-while-revalidate=3600";
const LIST_CACHE: &str = "public, max-age=120, s-maxage=600, stale-while-revalidate=3600";
const DETAIL_CACHE: &str = "public, max-age=30, s-maxage=180, stale-while-revalidate=300";

const COMPETITIVE_GAMES: [(&str, &str, &str); 9] = [
    ("pokemon", "", "Pokémon"),
    ("one_piece", "one-piece", "One Piece"),
    ("digimon", "digimon", "Digimon"),
    ("gundam", "gundam", "Gundam"),
    (
        "dragon_ball_super",
        "dragon-ball-super",
        "Dragon Ball Super",
    ),
    ("lorcana", "lorcana", "Lorcana"),
    ("star_wars", "star-wars", "Star Wars"),
    (
        "battle_spirits_saga",
        "battle-spirits-saga",
        "Battle Spirits Saga",
    ),
    ("riftbound", "riftbound", "Riftbound"),
];

type Res<T> = Result<T, sqlx::Error>;

pub fn resolve_competitive_game(uri: &Uri, headers: &HeaderMap) -> &'static str {
    let qs = http::Query::from_uri(uri);
    let raw = qs
        .search_param("game")
        .or_else(|| qs.search_param("marketplaceGame"))
        .or_else(|| headers.get("x-pokoin-game").and_then(|v| v.to_str().ok()))
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    normalize_competitive_game(&raw)
}

pub fn normalize_competitive_game(raw: &str) -> &'static str {
    let key = raw.trim().to_ascii_lowercase();
    match key.as_str() {
        "" | "pokemon" | "poke" | "ptcg" | "default" => "pokemon",
        "one_piece" | "one-piece" | "onepiece" | "op" => "one_piece",
        "digimon" | "dcg" => "digimon",
        "gundam" => "gundam",
        "dragon_ball_super" | "dragon-ball-super" | "dbs" | "fw" => "dragon_ball_super",
        "lorcana" => "lorcana",
        "star_wars" | "star-wars" | "swu" => "star_wars",
        "battle_spirits_saga" | "battle-spirits-saga" | "bss" => "battle_spirits_saga",
        "riftbound" | "rb" => "riftbound",
        _ => "pokemon",
    }
}

fn game_meta(game: &str) -> (&'static str, &'static str, &'static str) {
    COMPETITIVE_GAMES
        .iter()
        .copied()
        .find(|(id, _, _)| *id == game)
        .unwrap_or(COMPETITIVE_GAMES[0])
}

fn db_key(game: &str, id: &str) -> String {
    let trimmed = id.trim();
    if trimmed.is_empty() || game == "pokemon" {
        return trimmed.to_owned();
    }
    let prefix = format!("{game}:");
    if trimmed.starts_with(&prefix) {
        trimmed.to_owned()
    } else {
        format!("{prefix}{trimmed}")
    }
}

fn pub_id(game: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    if game == "pokemon" || trimmed.is_empty() {
        return trimmed.to_owned();
    }
    let prefix = format!("{game}:");
    trimmed.strip_prefix(&prefix).unwrap_or(trimmed).to_owned()
}

pub fn clean_limit(value: Option<&str>, fallback: i64, max: i64) -> i64 {
    let Some(text) = value.filter(|v| !v.is_empty()) else {
        return fallback;
    };
    match http::js_number(text) {
        Some(n) if n.is_finite() => (n.trunc() as i64).clamp(1, max),
        _ => fallback,
    }
}

fn clean_page(value: Option<&str>) -> i64 {
    clean_limit(value, 1, 5_000)
}

fn clean_text(value: Option<&str>, max: usize) -> String {
    js::clean_text_str(value.unwrap_or(""), max)
}

pub fn clean_tournament_id(value: Option<&str>) -> String {
    clean_text(value, 96)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-' || *c == ':')
        .collect()
}

pub fn clean_deck_id(value: Option<&str>) -> String {
    clean_text(value, 96)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == ':')
        .collect()
}

fn clean_entity_id(value: Option<&str>, max: usize) -> String {
    clean_text(value, max)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == ':' || *c == '.')
        .collect()
}

fn clean_csv_tokens(value: Option<&str>, allowed: &[&str]) -> Vec<String> {
    let Some(raw) = value.filter(|v| !v.trim().is_empty()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for part in raw.split(',') {
        let tok = part.trim();
        if let Some(&canonical) = allowed.iter().find(|a| a.eq_ignore_ascii_case(tok)) {
            if !out.iter().any(|existing| existing == canonical) {
                out.push(canonical.to_owned());
            }
        }
    }
    out
}

fn is_missing_table(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|db| db.code().as_deref() == Some("42P01"))
}

async fn rows(pool: &PgPool, sql: &str, binds: &[Bind]) -> Res<Vec<Value>> {
    pg::pool_rows(pool, sql, binds).await
}

async fn rows_or_empty(pool: &PgPool, sql: &str, binds: &[Bind]) -> Res<Vec<Value>> {
    match rows(pool, sql, binds).await {
        Ok(list) => Ok(list),
        Err(error) if is_missing_table(&error) => Ok(Vec::new()),
        Err(error) => return Err(error),
    }
}

fn i64_field(row: &Value, key: &str) -> Option<i64> {
    match row.get(key) {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Some(Value::String(s)) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

fn str_field<'a>(row: &'a Value, key: &str) -> &'a str {
    row.get(key).and_then(Value::as_str).unwrap_or("")
}

fn raw_obj(row: &Value) -> &Value {
    row.get("raw").unwrap_or(&Value::Null)
}

fn raw_str<'a>(row: &'a Value, key: &str) -> &'a str {
    raw_obj(row).get(key).and_then(Value::as_str).unwrap_or("")
}

fn raw_i64(row: &Value, key: &str) -> i64 {
    raw_obj(row)
        .get(key)
        .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)))
        .unwrap_or(0)
}

fn raw_strings(row: &Value, key: &str) -> Vec<String> {
    raw_obj(row)
        .get(key)
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

pub fn scan_path(set_code: &str, num: &str) -> String {
    let code: String = set_code
        .trim()
        .to_ascii_uppercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    if code.is_empty() || num.trim().is_empty() {
        return String::new();
    }
    let stripped = num.trim().trim_start_matches('0');
    let norm = if stripped.is_empty() { "0" } else { stripped };
    let padded = if norm.chars().all(|c| c.is_ascii_digit()) {
        format!("{norm:0>3}")
    } else {
        norm.to_owned()
    };
    format!("/card-images/competitive/scans/{code}_{padded}_R_EN.png")
}

fn card_image_url(row: &Value, game: &str, set_code: &str, num: &str) -> String {
    let explicit = str_field(row, "image_url");
    if !explicit.is_empty() {
        return explicit.to_owned();
    }
    let scan_key = str_field(row, "scan_key");
    if !scan_key.is_empty() {
        if scan_key.starts_with('/') {
            return scan_key.to_owned();
        }
        return format!("/card-images/competitive/{scan_key}");
    }
    if game == "pokemon" {
        return scan_path(set_code, num);
    }
    String::new()
}

fn card_marketplace_path(row: &Value) -> Option<String> {
    let explicit = str_field(row, "marketplace_path").trim();
    if !explicit.is_empty() {
        return Some(explicit.to_owned());
    }
    i64_field(row, "marketplace_card_id").map(|id| format!("/marketplace/en/cards/{id}"))
}

fn format_short_date(iso: &str, fallback_label: &str) -> String {
    if !fallback_label.is_empty() {
        return fallback_label.to_owned();
    }
    if iso.len() < 10 {
        return iso.to_owned();
    }
    let year = &iso[2..4];
    let month = match &iso[5..7] {
        "01" => "Jan",
        "02" => "Feb",
        "03" => "Mar",
        "04" => "Apr",
        "05" => "May",
        "06" => "Jun",
        "07" => "Jul",
        "08" => "Aug",
        "09" => "Sep",
        "10" => "Oct",
        "11" => "Nov",
        "12" => "Dec",
        other => other,
    };
    let day = &iso[8..10];
    format!("{day} {month} {year}")
}

fn tournament_json(row: &Value, game: &str) -> Value {
    let iso = str_field(row, "tournament_date_iso");
    let date_label = format_short_date(iso, raw_str(row, "dateLabel"));
    let status = match raw_str(row, "status") {
        "" => "completed",
        s => s,
    };
    let t_type = match raw_str(row, "type") {
        "" => {
            if status == "city_league" {
                "city_league"
            } else {
                "regional"
            }
        }
        s => s,
    };
    let region = match raw_str(row, "region") {
        "" => "OT",
        s => s,
    };
    json!({
        "id": pub_id(game, str_field(row, "tournament_id")),
        "name": str_field(row, "name"),
        "date": date_label,
        "iso": iso,
        "country": str_field(row, "country"),
        "countryName": str_field(row, "country_name"),
        "format": str_field(row, "format"),
        "formatLabel": str_field(row, "format_label"),
        "players": num0(row, "player_count"),
        "winner": str_field(row, "winner_name"),
        "winnerId": pub_id(game, str_field(row, "winner_player_id")),
        "winnerFlag": str_field(row, "winner_country"),
        "winnerSprites": raw_strings(row, "winnerSprites"),
        "winnerListId": pub_id(game, raw_str(row, "winnerListId")),
        "status": status,
        "type": t_type,
        "region": region,
        "city": raw_str(row, "city"),
        "shop": raw_str(row, "shop"),
        "organizer": raw_str(row, "organizer"),
        "infoUrl": raw_str(row, "infoUrl"),
        "isJp": raw_obj(row).get("isJp").and_then(Value::as_bool).unwrap_or(false),
        "sourceUrl": str_field(row, "source_url"),
        "standingsCount": num0(row, "standings_count"),
    })
}

fn deck_json(row: &Value, game: &str) -> Value {
    let sprites = raw_strings(row, "sprites");
    let primary_sprite = {
        let s = raw_str(row, "sprite");
        if !s.is_empty() {
            s.to_owned()
        } else {
            sprites.first().cloned().unwrap_or_default()
        }
    };
    let hero_set = raw_str(row, "set");
    let hero_num = raw_str(row, "num");
    // Our picture of the leader itself goes first: the scraper chose its picture by the name alone.
    let hero_scan = {
        let explicit = raw_str(row, "heroScanUrl");
        let own = str_field(row, "hero_image");
        if game != "pokemon" && !own.is_empty() {
            own.to_owned()
        } else if !explicit.is_empty() {
            explicit.to_owned()
        } else if game == "pokemon" {
            scan_path(hero_set, hero_num)
        } else {
            String::new()
        }
    };
    let short = {
        let s = raw_str(row, "short");
        if !s.is_empty() {
            s
        } else {
            str_field(row, "name")
        }
    };
    let featured = raw_obj(row).get("featured").cloned().map(|mut f| {
        if let Some(obj) = f.as_object_mut() {
            if let Some(id_val) = obj
                .get("id")
                .and_then(Value::as_str)
                .map(|s| pub_id(game, s))
            {
                obj.insert("id".to_owned(), Value::String(id_val));
            }
        }
        f
    });
    json!({
        "id": pub_id(game, str_field(row, "deck_id")),
        "name": str_field(row, "name"),
        "short": short,
        "annotation": raw_str(row, "annotation"),
        "format": str_field(row, "format"),
        "formatLabel": str_field(row, "format_label"),
        "rank": num_or_null(row, "rank"),
        "points": num0(row, "points"),
        "share": num0(row, "share"),
        "sprite": primary_sprite,
        "sprites": sprites,
        "set": hero_set,
        "num": hero_num,
        "heroScanUrl": hero_scan,
        "colors": raw_strings(row, "colors"),
        "winRate": raw_obj(row).get("winRate").cloned().unwrap_or(Value::Null),
        "record": raw_str(row, "record"),
        "earningsText": row.get("earnings_text").cloned().unwrap_or(Value::Null),
        "totalPoints": num_or_null(row, "total_points"),
        "regionalTop8": num_or_null(row, "regional_top8"),
        "regionalWins": num_or_null(row, "regional_wins"),
        "internationalTop8": num_or_null(row, "international_top8"),
        "internationalWins": num_or_null(row, "international_wins"),
        "variants": row.get("variants").cloned().unwrap_or_else(|| json!([])),
        "featured": featured.unwrap_or(Value::Null),
        "sourceUrl": str_field(row, "source_url"),
    })
}

fn player_json(row: &Value, game: &str) -> Value {
    let region = match raw_str(row, "region") {
        "" => "OT",
        s => s,
    };
    json!({
        "id": pub_id(game, str_field(row, "player_id")),
        "name": str_field(row, "display_name"),
        "flag": str_field(row, "country"),
        "countryName": raw_str(row, "countryName"),
        "region": region,
        "rank": raw_obj(row).get("rank").cloned().unwrap_or(Value::Null),
        "points": raw_i64(row, "points"),
        "earnings": raw_i64(row, "earnings"),
        "day2": raw_i64(row, "day2"),
        "top8": raw_i64(row, "top8"),
        "wins": raw_i64(row, "wins"),
        "twitter": raw_str(row, "twitter"),
        "metafy": raw_str(row, "metafy"),
    })
}

fn card_json(row: &Value, game: &str) -> Value {
    let set_code = str_field(row, "set_code");
    let num = str_field(row, "collector_number");
    let mcid = i64_field(row, "marketplace_card_id");
    let mpath = card_marketplace_path(row);
    json!({
        "id": pub_id(game, str_field(row, "card_id")),
        "name": str_field(row, "name"),
        "set": set_code,
        "setName": str_field(row, "set_name"),
        "num": num,
        "supertype": str_field(row, "supertype"),
        "type": str_field(row, "card_type"),
        "hp": num_or_null(row, "hp"),
        "rarity": str_field(row, "rarity"),
        "usdPrice": num_or_null(row, "usd_price"),
        "eurPrice": num_or_null(row, "eur_price"),
        "scanUrl": card_image_url(row, game, set_code, num),
        "marketplaceCardId": mcid,
        "marketplacePath": mpath,
        "decklistCount": num0(row, "decklist_count"),
        "sourceUrl": str_field(row, "source_url"),
    })
}

pub fn aggregate_standings_meta(standings: &[Value]) -> Vec<Value> {
    struct Bucket {
        deck_id: String,
        deck_name: String,
        sprite: String,
        sprites: Vec<String>,
        count: usize,
    }
    let mut map: HashMap<String, Bucket> = HashMap::new();
    let mut total = 0usize;
    for row in standings {
        let deck_id = row.get("deck").and_then(Value::as_str).unwrap_or("").trim();
        let deck_name = row
            .get("deckName")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let sprites: Vec<String> = row
            .get("sprites")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        let key = if !deck_id.is_empty() {
            deck_id.to_owned()
        } else if !deck_name.is_empty() {
            format!("name:{deck_name}")
        } else if !sprites.is_empty() {
            format!("sp:{}", sprites.join("+"))
        } else {
            continue;
        };
        total += 1;
        let entry = map.entry(key).or_insert_with(|| Bucket {
            deck_id: deck_id.to_owned(),
            deck_name: if !deck_name.is_empty() {
                deck_name.to_owned()
            } else {
                sprites.join(" / ")
            },
            sprite: sprites.first().cloned().unwrap_or_default(),
            sprites: sprites.clone(),
            count: 0,
        });
        entry.count += 1;
        if entry.sprite.is_empty() && !sprites.is_empty() {
            entry.sprite = sprites[0].clone();
            entry.sprites = sprites;
        }
    }
    let denom = total.max(1) as f64;
    let mut items: Vec<Bucket> = map.into_values().collect();
    items.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.deck_name.cmp(&b.deck_name))
    });
    items
        .into_iter()
        .map(|b| {
            let share = ((b.count as f64) / denom) * 100.0;
            json!({
                "deckId": b.deck_id,
                "deckName": b.deck_name,
                "sprite": b.sprite,
                "sprites": b.sprites,
                "count": b.count,
                "share": (share * 100.0).round() / 100.0,
            })
        })
        .collect()
}

fn section_title(key: &str) -> String {
    match key.to_ascii_lowercase().as_str() {
        "pokemon" => "Pokémon".to_owned(),
        "trainer" => "Trainer".to_owned(),
        "energy" => "Energy".to_owned(),
        "leader" => "Leader".to_owned(),
        "character" => "Character".to_owned(),
        "event" => "Event".to_owned(),
        "stage" => "Stage".to_owned(),
        "digi-egg" | "egg" => "Digi-Egg".to_owned(),
        "digimon" => "Digimon".to_owned(),
        "tamer" => "Tamer".to_owned(),
        "option" => "Option".to_owned(),
        "unit" => "Unit".to_owned(),
        "pilot" => "Pilot".to_owned(),
        "command" => "Command".to_owned(),
        "base" => "Base".to_owned(),
        "ground" => "Ground".to_owned(),
        "space" => "Space".to_owned(),
        "battle" => "Battle".to_owned(),
        "extra" => "Extra".to_owned(),
        "spirit" => "Spirit".to_owned(),
        "nexus" => "Nexus".to_owned(),
        "magic" => "Magic".to_owned(),
        "action" => "Action".to_owned(),
        "item" => "Item".to_owned(),
        "location" => "Location".to_owned(),
        "song" => "Song".to_owned(),
        "upgrade" => "Upgrade".to_owned(),
        "main" => "Main Deck".to_owned(),
        "side" | "sideboard" => "Sideboard".to_owned(),
        other if !other.is_empty() => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => "Cards".to_owned(),
            }
        }
        _ => "Cards".to_owned(),
    }
}

async fn fetch_overview(pool: &PgPool, game: &str) -> Res<Value> {
    let (_, slug, display_name) = game_meta(game);
    let g_bind = [Bind::Text(game.to_owned())];
    let meta_keys = [
        Bind::Text(game.to_owned()),
        Bind::Text(db_key(game, "home")),
        Bind::Text(db_key(game, "counts")),
    ];
    let meta_rows = rows_or_empty(
        pool,
        "SELECT key, value, to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS updated_at
         FROM public.limitless_public_meta WHERE game_id = $1 AND key IN ($2, $3)",
        &meta_keys,
    );
    let counts_sql = "
        SELECT
            (SELECT count(*)::bigint FROM public.limitless_public_tournaments WHERE game_id = $1 AND coalesce(raw->>'status','completed') = 'completed') AS completed_tournaments,
            (SELECT count(*)::bigint FROM public.limitless_public_tournaments WHERE game_id = $1 AND raw->>'status' = 'upcoming') AS upcoming_tournaments,
            (SELECT count(*)::bigint FROM public.limitless_public_tournaments WHERE game_id = $1 AND raw->>'status' = 'city_league') AS city_leagues,
            (SELECT count(*)::bigint FROM public.limitless_public_decks WHERE game_id = $1) AS decks,
            (SELECT count(*)::bigint FROM public.limitless_public_decklists WHERE game_id = $1) AS decklists,
            (SELECT count(*)::bigint FROM public.limitless_players WHERE game_id = $1) AS players,
            (SELECT count(*)::bigint FROM public.limitless_public_sets WHERE game_id = $1) AS sets,
            (SELECT count(*)::bigint FROM public.limitless_public_cards WHERE game_id = $1) AS cards,
            (SELECT count(*)::bigint FROM public.limitless_public_tournament_standings WHERE game_id = $1) AS standings,
            (SELECT coalesce(sum(player_count),0)::bigint FROM public.limitless_public_tournaments WHERE game_id = $1) AS total_players,
            (SELECT to_char(max(updated_at) AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') FROM public.limitless_public_tournaments WHERE game_id = $1) AS updated_at
    ";
    let top_decks_sql = if game == "pokemon" {
        "SELECT deck_id, name, format, format_label, rank, points, share::double precision AS share,
                earnings_text, total_points, regional_top8, regional_wins, international_top8, international_wins,
                variants, raw, source_url,
                CASE WHEN game_id <> 'pokemon' THEN coalesce(
                  (SELECT own.image_url FROM public.limitless_public_cards own
                    WHERE own.card_id = limitless_public_decks.deck_id AND coalesce(own.image_url, '') <> ''),
                  nullif(raw->>'heroScanUrl', ''),
                  (SELECT card.image_url FROM public.limitless_public_deck_core_cards core
                     JOIN public.limitless_public_cards card ON card.game_id = core.game_id
                      AND upper(card.set_code) = upper(coalesce(core.set_code, ''))
                      AND card.normalized_number = regexp_replace(coalesce(core.collector_number, ''), '^0+', '')
                    WHERE core.game_id = limitless_public_decks.game_id AND core.deck_id = limitless_public_decks.deck_id
                      AND coalesce(card.image_url, '') <> ''
                    ORDER BY core.inclusion_share DESC NULLS LAST, core.count DESC NULLS LAST, core.card_key LIMIT 1))
                END AS hero_image
         FROM public.limitless_public_decks
         WHERE game_id = $1 AND coalesce(format, 'standard') = 'standard'
         ORDER BY deck_id LIKE '%:other', rank ASC NULLS LAST, points DESC, deck_id ASC
         LIMIT 12"
    } else {
        "SELECT deck_id, name, format, format_label, rank, points, share::double precision AS share,
                earnings_text, total_points, regional_top8, regional_wins, international_top8, international_wins,
                variants, raw, source_url,
                CASE WHEN game_id <> 'pokemon' THEN coalesce(
                  (SELECT own.image_url FROM public.limitless_public_cards own
                    WHERE own.card_id = limitless_public_decks.deck_id AND coalesce(own.image_url, '') <> ''),
                  nullif(raw->>'heroScanUrl', ''),
                  (SELECT card.image_url FROM public.limitless_public_deck_core_cards core
                     JOIN public.limitless_public_cards card ON card.game_id = core.game_id
                      AND upper(card.set_code) = upper(coalesce(core.set_code, ''))
                      AND card.normalized_number = regexp_replace(coalesce(core.collector_number, ''), '^0+', '')
                    WHERE core.game_id = limitless_public_decks.game_id AND core.deck_id = limitless_public_decks.deck_id
                      AND coalesce(card.image_url, '') <> ''
                    ORDER BY core.inclusion_share DESC NULLS LAST, core.count DESC NULLS LAST, core.card_key LIMIT 1))
                END AS hero_image
         FROM public.limitless_public_decks
         WHERE game_id = $1
         ORDER BY deck_id LIKE '%:other', rank ASC NULLS LAST, points DESC, share DESC, deck_id ASC
         LIMIT 12"
    };
    let recent_sql = "
        SELECT t.tournament_id, t.name, t.country, t.country_name, t.format, t.format_label,
               to_char(t.tournament_date, 'YYYY-MM-DD') AS tournament_date_iso,
               t.player_count, t.winner_player_id, t.winner_name, t.winner_country, t.source_url, t.raw,
               0::bigint AS standings_count
        FROM public.limitless_public_tournaments t
        WHERE t.game_id = $1 AND coalesce(t.raw->>'status', 'completed') = 'completed'
        ORDER BY t.tournament_date DESC NULLS LAST, t.player_count DESC, t.tournament_id DESC
        LIMIT 10
    ";
    let upcoming_sql = "
        SELECT t.tournament_id, t.name, t.country, t.country_name, t.format, t.format_label,
               to_char(t.tournament_date, 'YYYY-MM-DD') AS tournament_date_iso,
               t.player_count, t.winner_player_id, t.winner_name, t.winner_country, t.source_url, t.raw,
               0::bigint AS standings_count
        FROM public.limitless_public_tournaments t
        WHERE t.game_id = $1 AND t.raw->>'status' = 'upcoming'
        ORDER BY t.tournament_date ASC NULLS LAST, t.tournament_id ASC
        LIMIT 10
    ";
    let city_sql = "
        SELECT t.tournament_id, t.name, t.country, t.country_name, t.format, t.format_label,
               to_char(t.tournament_date, 'YYYY-MM-DD') AS tournament_date_iso,
               t.player_count, t.winner_player_id, t.winner_name, t.winner_country, t.source_url, t.raw,
               0::bigint AS standings_count
        FROM public.limitless_public_tournaments t
        WHERE t.game_id = $1 AND t.raw->>'status' = 'city_league'
        ORDER BY t.tournament_date DESC NULLS LAST, t.tournament_id DESC
        LIMIT 10
    ";
    let posts_sql = "
        SELECT slug, title, excerpt, author, to_char(published_date, 'YYYY-MM-DD') AS published_date, thumbnail_key, source_url
        FROM public.limitless_public_posts
        WHERE game_id = $1
        ORDER BY published_date DESC NULLS LAST, slug ASC
        LIMIT 6
    ";
    let tools_sql = "
        SELECT tool_id, name, blurb, image_key, source_url
        FROM public.limitless_public_tools
        WHERE game_id = $1
        ORDER BY tool_id ASC
        LIMIT 20
    ";

    let (meta, counts_rows, top_decks, recent, upcoming, city, posts, tools) = tokio::try_join!(
        meta_rows,
        rows_or_empty(pool, counts_sql, &g_bind),
        rows_or_empty(pool, top_decks_sql, &g_bind),
        rows_or_empty(pool, recent_sql, &g_bind),
        rows_or_empty(pool, upcoming_sql, &g_bind),
        rows_or_empty(pool, city_sql, &g_bind),
        rows_or_empty(pool, posts_sql, &g_bind),
        rows_or_empty(pool, tools_sql, &g_bind),
    )?;

    let home_key = db_key(game, "home");
    let home_meta = meta
        .iter()
        .find(|r| str_field(r, "key") == home_key)
        .and_then(|r| r.get("value"))
        .cloned()
        .unwrap_or_else(|| json!({}));

    let c = counts_rows.first().cloned().unwrap_or_else(|| json!({}));
    let default_fmt = if game == "pokemon" {
        "TEF-DLR"
    } else {
        "Standard"
    };
    let format_code = home_meta
        .get("format")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_fmt);
    let format_label = home_meta
        .get("formatLabel")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if game == "pokemon" {
                format!("Standard ({format_code})")
            } else {
                format!("{display_name} ({format_code})")
            }
        });
    let updated_at = home_meta
        .get("updatedAt")
        .cloned()
        .filter(|v| js::truthy(Some(v)))
        .or_else(|| c.get("updated_at").cloned())
        .unwrap_or(Value::Null);

    // Enrich top decks' featured finishes with player & event country flags and structured fields.
    let top_deck_ids: Vec<String> = top_decks
        .iter()
        .map(|r| str_field(r, "deck_id").to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let feat_list_ids: Vec<String> = top_decks
        .iter()
        .filter_map(|r| {
            raw_obj(r)
                .get("featured")
                .and_then(|f| f.get("list"))
                .and_then(Value::as_str)
        })
        .map(|s| db_key(game, s))
        .filter(|s| !s.is_empty())
        .collect();

    let feat_by_list_rows = if feat_list_ids.is_empty() {
        Vec::new()
    } else {
        rows_or_empty(
            pool,
            r#"
            SELECT dl.decklist_id, dl."placing",
                   coalesce(nullif(dl.player_name, ''), p.display_name, '') AS player_name,
                   coalesce(nullif(dl.country, ''), nullif(p.country, ''), '') AS player_country,
                   coalesce(nullif(dl.tournament_name, ''), t.name, '') AS tournament_name,
                   coalesce(t.country, '') AS event_country
            FROM public.limitless_public_decklists dl
            LEFT JOIN public.limitless_players p ON p.player_id = dl.player_id
            LEFT JOIN public.limitless_public_tournaments t ON t.tournament_id = dl.tournament_id
            WHERE dl.game_id = $1 AND dl.decklist_id = ANY($2)
            "#,
            &[Bind::Text(game.to_owned()), Bind::TextArray(feat_list_ids)],
        )
        .await?
    };

    let feat_by_deck_rows = if top_deck_ids.is_empty() {
        Vec::new()
    } else {
        rows_or_empty(
            pool,
            r#"
            SELECT DISTINCT ON (r.deck_id)
                   r.deck_id, r.decklist_id, r."placing", r.placing_label,
                   coalesce(nullif(r.player_name, ''), p.display_name, '') AS player_name,
                   coalesce(nullif(p.country, ''), nullif(s.country, ''), '') AS player_country,
                   coalesce(nullif(r.tournament_name, ''), t.name, '') AS tournament_name,
                   coalesce(t.country, '') AS event_country
            FROM public.limitless_public_deck_results r
            LEFT JOIN public.limitless_players p ON p.player_id = r.player_id
            LEFT JOIN public.limitless_public_tournaments t ON t.tournament_id = r.tournament_id
            LEFT JOIN public.limitless_public_tournament_standings s
              ON s.tournament_id = r.tournament_id AND s."placing" = r."placing" AND s.player_name = r.player_name
            WHERE r.game_id = $1 AND r.deck_id = ANY($2)
            ORDER BY r.deck_id, r.tournament_date DESC NULLS LAST, r."placing" ASC
            "#,
            &[Bind::Text(game.to_owned()), Bind::TextArray(top_deck_ids.clone())],
        )
        .await?
    };

    let feat_from_standings_rows = if top_deck_ids.is_empty() {
        Vec::new()
    } else {
        rows_or_empty(
            pool,
            r#"
            SELECT DISTINCT ON (s.deck_id)
                   s.deck_id, s.decklist_id, s."placing",
                   coalesce(nullif(s.player_name, ''), p.display_name, '') AS player_name,
                   coalesce(nullif(s.country, ''), nullif(p.country, ''), '') AS player_country,
                   coalesce(t.name, '') AS tournament_name,
                   coalesce(t.country, '') AS event_country
            FROM public.limitless_public_tournament_standings s
            LEFT JOIN public.limitless_players p ON p.player_id = s.player_id
            LEFT JOIN public.limitless_public_tournaments t ON t.tournament_id = s.tournament_id
            WHERE s.game_id = $1 AND s.deck_id = ANY($2)
            ORDER BY s.deck_id, t.tournament_date DESC NULLS LAST, s."placing" ASC
            "#,
            &[Bind::Text(game.to_owned()), Bind::TextArray(top_deck_ids)],
        )
        .await?
    };

    let feat_list_map: HashMap<String, &Value> = feat_by_list_rows
        .iter()
        .map(|r| (pub_id(game, str_field(r, "decklist_id")), r))
        .collect();
    let feat_deck_map: HashMap<String, &Value> = feat_by_deck_rows
        .iter()
        .map(|r| (pub_id(game, str_field(r, "deck_id")), r))
        .collect();
    let feat_standings_map: HashMap<String, &Value> = feat_from_standings_rows
        .iter()
        .map(|r| (pub_id(game, str_field(r, "deck_id")), r))
        .collect();

    let top_decks_json: Vec<Value> = top_decks
        .iter()
        .map(|r| {
            let mut obj = deck_json(r, game);
            let did = obj
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let existing_feat = obj.get("featured").cloned().unwrap_or(Value::Null);
            let existing_list = existing_feat
                .get("list")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let enriched = if let Some(fr) = feat_list_map.get(&existing_list) {
                let mut m = existing_feat.as_object().cloned().unwrap_or_default();
                if let Some(pl) = i64_field(fr, "placing") {
                    m.insert("place".to_owned(), json!(pl));
                }
                let ev = str_field(fr, "tournament_name");
                if !ev.is_empty() {
                    m.insert("event".to_owned(), json!(ev));
                }
                let pl_name = str_field(fr, "player_name");
                if !pl_name.is_empty() {
                    m.insert("player".to_owned(), json!(pl_name));
                }
                let pcc = str_field(fr, "player_country");
                let ecc = str_field(fr, "event_country");
                let flag = if !pcc.is_empty() { pcc } else { ecc };
                if !flag.is_empty() {
                    m.insert("flag".to_owned(), json!(flag));
                }
                if !ecc.is_empty() {
                    m.insert("eventCountry".to_owned(), json!(ecc));
                }
                Value::Object(m)
            } else if let Some(fr) = feat_deck_map
                .get(&did)
                .or_else(|| feat_standings_map.get(&did))
            {
                let pcc = str_field(fr, "player_country");
                let ecc = str_field(fr, "event_country");
                let flag = if !pcc.is_empty() { pcc } else { ecc };
                json!({
                    "list": pub_id(game, str_field(fr, "decklist_id")),
                    "place": i64_field(fr, "placing"),
                    "event": str_field(fr, "tournament_name"),
                    "eventCountry": ecc,
                    "player": str_field(fr, "player_name"),
                    "flag": flag,
                })
            } else {
                existing_feat
            };
            if let Some(m) = obj.as_object_mut() {
                m.insert("featured".to_owned(), enriched);
            }
            obj
        })
        .collect();
    let recent_json: Vec<Value> = recent.iter().map(|r| tournament_json(r, game)).collect();
    let upcoming_json: Vec<Value> = upcoming.iter().map(|r| tournament_json(r, game)).collect();
    let city_json: Vec<Value> = city.iter().map(|r| tournament_json(r, game)).collect();
    let posts_json: Vec<Value> = posts
        .iter()
        .map(|p| {
            let thumb = str_field(p, "thumbnail_key");
            json!({
                "id": pub_id(game, str_field(p, "slug")),
                "title": str_field(p, "title"),
                "excerpt": str_field(p, "excerpt"),
                "author": str_field(p, "author"),
                "date": format_short_date(str_field(p, "published_date"), ""),
                "iso": str_field(p, "published_date"),
                "thumbnailUrl": if thumb.is_empty() { String::new() } else { format!("/card-images/competitive/{thumb}") },
                "sourceUrl": str_field(p, "source_url"),
            })
        })
        .collect();
    let tools_json: Vec<Value> = tools
        .iter()
        .map(|t| {
            let img = str_field(t, "image_key");
            json!({
                "id": pub_id(game, str_field(t, "tool_id")),
                "name": str_field(t, "name"),
                "blurb": str_field(t, "blurb"),
                "imageUrl": if img.is_empty() { String::new() } else { format!("/card-images/competitive/{img}") },
                "sourceUrl": str_field(t, "source_url"),
            })
        })
        .collect();

    let latest = home_meta
        .get("latest")
        .cloned()
        .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
        .unwrap_or_else(|| {
            Value::Array(
                recent_json
                    .iter()
                    .take(3)
                    .map(|t| {
                        let id = t.get("id").and_then(Value::as_str).unwrap_or("");
                        let name = t.get("name").and_then(Value::as_str).unwrap_or("");
                        json!({
                            "id": id,
                            "href": format!("/tournaments/{id}"),
                            "label": name,
                        })
                    })
                    .collect(),
            )
        });

    let games_list: Vec<Value> = COMPETITIVE_GAMES
        .iter()
        .map(|(id, gslug, name)| {
            json!({
                "id": id,
                "slug": gslug,
                "name": name,
                "href": if gslug.is_empty() {
                    "/marketplace/competitive".to_owned()
                } else {
                    format!("/{gslug}/marketplace/competitive")
                },
            })
        })
        .collect();

    Ok(json!({
        "game": game,
        "gameSlug": slug,
        "gameName": display_name,
        "games": games_list,
        "format": format_code,
        "formatLabel": format_label,
        "updatedAt": updated_at,
        "latest": latest,
        "counts": {
            "tournaments": i64_field(&c, "completed_tournaments").unwrap_or(0),
            "upcoming": i64_field(&c, "upcoming_tournaments").unwrap_or(0),
            "cityLeagues": i64_field(&c, "city_leagues").unwrap_or(0),
            "decks": i64_field(&c, "decks").unwrap_or(0),
            "decklists": i64_field(&c, "decklists").unwrap_or(0),
            "players": i64_field(&c, "players").unwrap_or(0),
            "sets": i64_field(&c, "sets").unwrap_or(0),
            "cards": i64_field(&c, "cards").unwrap_or(0),
            "standings": i64_field(&c, "standings").unwrap_or(0),
        },
        "topDecks": top_decks_json,
        "recentTournaments": recent_json,
        "upcomingTournaments": upcoming_json,
        "cityLeagues": city_json,
        "posts": posts_json,
        "tools": tools_json,
    }))
}

async fn fetch_tournaments_view(pool: &PgPool, game: &str, qs: &http::Query) -> Res<Value> {
    let tab_raw = clean_text(qs.search_param("tab"), 24).to_ascii_lowercase();
    let tab = match tab_raw.as_str() {
        "upcoming" | "city" | "city_league" | "all" => tab_raw.as_str(),
        _ => "completed",
    };
    let page = clean_page(qs.search_param("page"));
    let limit = clean_limit(qs.search_param("limit"), 50, 200);
    let offset = (page - 1) * limit;
    let query = clean_text(qs.search_param("q"), 100);
    let types = clean_csv_tokens(
        qs.search_param("types"),
        &[
            "worlds",
            "international",
            "regional",
            "special",
            "national",
            "cl",
            "city_league",
            "online",
        ],
    );
    let formats = clean_csv_tokens(
        qs.search_param("formats"),
        &["standard", "standard-jp", "expanded", "expanded-jp"],
    );
    let regions = clean_csv_tokens(
        qs.search_param("regions"),
        &["EU", "NA", "LA", "OC", "AS", "OT"],
    );

    let mut clauses = Vec::<String>::new();
    let mut binds = Vec::<Bind>::new();
    binds.push(Bind::Text(game.to_owned()));
    clauses.push("t.game_id = $1".to_owned());

    match tab {
        "upcoming" => clauses.push("t.raw->>'status' = 'upcoming'".to_owned()),
        "city" | "city_league" => clauses.push("t.raw->>'status' = 'city_league'".to_owned()),
        "completed" => {
            clauses.push("coalesce(t.raw->>'status', 'completed') = 'completed'".to_owned())
        }
        _ => {}
    }
    if !types.is_empty() {
        binds.push(Bind::TextArray(types));
        clauses.push(format!(
            "coalesce(t.raw->>'type', 'regional') = ANY(${})",
            binds.len()
        ));
    }
    if !formats.is_empty() && game == "pokemon" {
        binds.push(Bind::TextArray(formats));
        clauses.push(format!(
            "lower(coalesce(t.format, '')) = ANY(${})",
            binds.len()
        ));
    }
    if !regions.is_empty() {
        binds.push(Bind::TextArray(regions));
        clauses.push(format!(
            "coalesce(t.raw->>'region', 'OT') = ANY(${})",
            binds.len()
        ));
    }
    if !query.is_empty() {
        binds.push(Bind::Text(format!("%{query}%")));
        let n = binds.len();
        clauses.push(format!(
            "(t.name ILIKE ${n} OR coalesce(t.winner_name, '') ILIKE ${n} OR coalesce(t.country_name, '') ILIKE ${n} OR coalesce(t.raw->>'city', '') ILIKE ${n} OR coalesce(t.raw->>'organizer', '') ILIKE ${n})"
        ));
    }

    let where_sql = format!("WHERE {}", clauses.join(" AND "));
    let order_sql = if tab == "upcoming" {
        "ORDER BY t.tournament_date ASC NULLS LAST, t.tournament_id ASC"
    } else {
        "ORDER BY t.tournament_date DESC NULLS LAST, t.player_count DESC, t.tournament_id DESC"
    };

    let count_sql = format!(
        "SELECT count(*)::bigint AS total FROM public.limitless_public_tournaments t {where_sql}"
    );
    let mut list_binds = binds.clone();
    list_binds.push(Bind::Int(limit));
    let lim_n = list_binds.len();
    list_binds.push(Bind::Int(offset));
    let off_n = list_binds.len();
    let list_sql = format!(
        "SELECT t.tournament_id, t.name, t.country, t.country_name, t.format, t.format_label,
                to_char(t.tournament_date, 'YYYY-MM-DD') AS tournament_date_iso,
                t.player_count, t.winner_player_id, t.winner_name, t.winner_country, t.source_url, t.raw,
                (SELECT count(*)::bigint FROM public.limitless_public_tournament_standings s WHERE s.tournament_id = t.tournament_id) AS standings_count
         FROM public.limitless_public_tournaments t
         {where_sql}
         {order_sql}
         LIMIT ${lim_n} OFFSET ${off_n}"
    );

    let (count_rows, item_rows) = tokio::try_join!(
        rows_or_empty(pool, &count_sql, &binds),
        rows_or_empty(pool, &list_sql, &list_binds),
    )?;
    let total = count_rows
        .first()
        .and_then(|r| i64_field(r, "total"))
        .unwrap_or(0);
    let total_pages = ((total + limit - 1) / limit).max(1);
    Ok(json!({
        "game": game,
        "tab": tab,
        "page": page,
        "limit": limit,
        "total": total,
        "totalPages": total_pages,
        "items": item_rows.iter().map(|r| tournament_json(r, game)).collect::<Vec<_>>(),
    }))
}

async fn fetch_tournament_detail(
    pool: &PgPool,
    game: &str,
    id: &str,
    standings_limit: i64,
) -> Res<Option<Value>> {
    let key = db_key(game, id);
    let t_sql = "
        SELECT t.tournament_id, t.name, t.country, t.country_name, t.format, t.format_label,
               to_char(t.tournament_date, 'YYYY-MM-DD') AS tournament_date_iso,
               t.player_count, t.winner_player_id, t.winner_name, t.winner_country, t.source_url, t.raw,
               (SELECT count(*)::bigint FROM public.limitless_public_tournament_standings s WHERE s.tournament_id = t.tournament_id) AS standings_count
        FROM public.limitless_public_tournaments t
        WHERE t.game_id = $1 AND t.tournament_id = $2
        LIMIT 1
    ";
    let t_list = match rows(
        pool,
        t_sql,
        &[Bind::Text(game.to_owned()), Bind::Text(key.clone())],
    )
    .await
    {
        Ok(list) => list,
        Err(error) if is_missing_table(&error) => Vec::new(),
        Err(error) => return Err(error),
    };
    let Some(t_row) = t_list.into_iter().next() else {
        return Ok(None);
    };

    let s_sql = r#"
        SELECT s."placing", s.player_id, s.player_name, s.country, s.deck_id, s.deck_name,
               s.variant, s.decklist_id, s.raw,
               (dl.decklist_id IS NOT NULL) AS has_decklist,
               dl.price_usd::double precision AS price_usd,
               dl.price_eur::double precision AS price_eur
        FROM public.limitless_public_tournament_standings s
        LEFT JOIN public.limitless_public_decklists dl ON dl.decklist_id = s.decklist_id
        WHERE s.game_id = $1 AND s.tournament_id = $2
        ORDER BY s."placing" ASC, s.player_name ASC
        LIMIT $3
    "#;
    let dl_sql = r#"
        SELECT decklist_id, "placing", player_id, player_name, country, deck_id, deck_name,
               price_usd::double precision AS price_usd, price_eur::double precision AS price_eur
        FROM public.limitless_public_decklists
        WHERE game_id = $1 AND tournament_id = $2
        ORDER BY "placing" ASC NULLS LAST, decklist_id ASC
        LIMIT 128
    "#;
    let s_binds = [
        Bind::Text(game.to_owned()),
        Bind::Text(key.clone()),
        Bind::Int(standings_limit),
    ];
    let dl_binds = [Bind::Text(game.to_owned()), Bind::Text(key)];
    let (s_rows, dl_rows) = tokio::try_join!(
        rows_or_empty(pool, s_sql, &s_binds),
        rows_or_empty(pool, dl_sql, &dl_binds),
    )?;

    let standings: Vec<Value> = s_rows
        .iter()
        .map(|r| {
            let sprites = raw_strings(r, "sprites");
            let sprite = sprites.first().cloned().unwrap_or_default();
            json!({
                "place": num0(r, "placing"),
                "playerId": pub_id(game, str_field(r, "player_id")),
                "player": str_field(r, "player_name"),
                "flag": str_field(r, "country"),
                "deck": pub_id(game, str_field(r, "deck_id")),
                "deckName": str_field(r, "deck_name"),
                "variant": str_field(r, "variant"),
                "sprite": sprite,
                "sprites": sprites,
                "list": pub_id(game, str_field(r, "decklist_id")),
                "hasList": r.get("has_decklist").and_then(Value::as_bool).unwrap_or(false),
                "priceUsd": num_or_null(r, "price_usd"),
                "priceEur": num_or_null(r, "price_eur"),
            })
        })
        .collect();

    let meta = aggregate_standings_meta(&standings);
    let mut seen_dl = HashSet::<String>::new();
    let mut decklists = Vec::<Value>::new();
    for r in &dl_rows {
        let dlid = pub_id(game, str_field(r, "decklist_id"));
        if dlid.is_empty() || !seen_dl.insert(dlid.clone()) {
            continue;
        }
        decklists.push(json!({
            "id": dlid,
            "place": num_or_null(r, "placing"),
            "playerId": pub_id(game, str_field(r, "player_id")),
            "player": str_field(r, "player_name"),
            "flag": str_field(r, "country"),
            "deck": pub_id(game, str_field(r, "deck_id")),
            "deckName": str_field(r, "deck_name"),
            "priceUsd": num_or_null(r, "price_usd"),
            "priceEur": num_or_null(r, "price_eur"),
        }));
    }
    for row in &standings {
        let dlid = row.get("list").and_then(Value::as_str).unwrap_or("");
        if dlid.is_empty() || !seen_dl.insert(dlid.to_owned()) {
            continue;
        }
        decklists.push(json!({
            "id": dlid,
            "place": row.get("place").cloned().unwrap_or(Value::Null),
            "playerId": row.get("playerId").cloned().unwrap_or(json!("")),
            "player": row.get("player").cloned().unwrap_or(json!("")),
            "flag": row.get("flag").cloned().unwrap_or(json!("")),
            "deck": row.get("deck").cloned().unwrap_or(json!("")),
            "deckName": row.get("deckName").cloned().unwrap_or(json!("")),
            "priceUsd": row.get("priceUsd").cloned().unwrap_or(Value::Null),
            "priceEur": row.get("priceEur").cloned().unwrap_or(Value::Null),
        }));
    }

    Ok(Some(json!({
        "game": game,
        "tournament": tournament_json(&t_row, game),
        "standings": standings,
        "meta": meta,
        "decklists": decklists,
    })))
}

async fn fetch_decks_view(pool: &PgPool, game: &str, qs: &http::Query) -> Res<Value> {
    let format = clean_text(qs.search_param("format"), 24).to_ascii_lowercase();
    let rank = clean_text(qs.search_param("rank"), 24).to_ascii_lowercase();
    let query = clean_text(qs.search_param("q"), 100);
    let page = clean_page(qs.search_param("page"));
    let limit = clean_limit(qs.search_param("limit"), 100, 250);
    let offset = (page - 1) * limit;

    let mut clauses = Vec::<String>::new();
    let mut binds = Vec::<Bind>::new();
    binds.push(Bind::Text(game.to_owned()));
    clauses.push("game_id = $1".to_owned());

    if game == "pokemon" {
        match format.as_str() {
            "standard" => clauses.push("coalesce(format, 'standard') = 'standard'".to_owned()),
            "expanded" => clauses.push("format = 'expanded'".to_owned()),
            _ => {}
        }
    } else if !format.is_empty() && format != "all" && format != "standard" {
        binds.push(Bind::Text(format.clone()));
        clauses.push(format!("lower(coalesce(format, '')) = ${}", binds.len()));
    }
    if !query.is_empty() {
        binds.push(Bind::Text(format!("%{query}%")));
        clauses.push(format!(
            "(name ILIKE ${0} OR coalesce(raw->>'short','') ILIKE ${0})",
            binds.len()
        ));
    }
    let where_sql = format!("WHERE {}", clauses.join(" AND "));
    // The leftover group "Other" stays behind the real decks.
    let order_sql = match rank.as_str() {
        "share" => "ORDER BY deck_id LIKE '%:other', share DESC, points DESC, deck_id ASC",
        "wins" => "ORDER BY deck_id LIKE '%:other', coalesce(regional_wins, 0) + coalesce(international_wins, 0) DESC, points DESC, deck_id ASC",
        "name" => "ORDER BY deck_id LIKE '%:other', name ASC, deck_id ASC",
        _ => "ORDER BY deck_id LIKE '%:other', points DESC, share DESC, rank ASC NULLS LAST, deck_id ASC",
    };

    let count_sql =
        format!("SELECT count(*)::bigint AS total FROM public.limitless_public_decks {where_sql}");
    let mut list_binds = binds.clone();
    list_binds.push(Bind::Int(limit));
    let lim_n = list_binds.len();
    list_binds.push(Bind::Int(offset));
    let off_n = list_binds.len();
    let list_sql = format!(
        "SELECT deck_id, name, format, format_label, rank, points, share::double precision AS share,
                earnings_text, total_points, regional_top8, regional_wins, international_top8, international_wins,
                variants, raw, source_url,
                CASE WHEN game_id <> 'pokemon' THEN coalesce(
                  (SELECT own.image_url FROM public.limitless_public_cards own
                    WHERE own.card_id = limitless_public_decks.deck_id AND coalesce(own.image_url, '') <> ''),
                  nullif(raw->>'heroScanUrl', ''),
                  (SELECT card.image_url FROM public.limitless_public_deck_core_cards core
                     JOIN public.limitless_public_cards card ON card.game_id = core.game_id
                      AND upper(card.set_code) = upper(coalesce(core.set_code, ''))
                      AND card.normalized_number = regexp_replace(coalesce(core.collector_number, ''), '^0+', '')
                    WHERE core.game_id = limitless_public_decks.game_id AND core.deck_id = limitless_public_decks.deck_id
                      AND coalesce(card.image_url, '') <> ''
                    ORDER BY core.inclusion_share DESC NULLS LAST, core.count DESC NULLS LAST, core.card_key LIMIT 1))
                END AS hero_image
         FROM public.limitless_public_decks
         {where_sql}
         {order_sql}
         LIMIT ${lim_n} OFFSET ${off_n}"
    );

    let (count_rows, item_rows) = tokio::try_join!(
        rows_or_empty(pool, &count_sql, &binds),
        rows_or_empty(pool, &list_sql, &list_binds),
    )?;
    let total = count_rows
        .first()
        .and_then(|r| i64_field(r, "total"))
        .unwrap_or(0);
    let total_pages = ((total + limit - 1) / limit).max(1);
    Ok(json!({
        "game": game,
        "format": if format.is_empty() { "all" } else { format.as_str() },
        "rank": if rank.is_empty() { "points" } else { rank.as_str() },
        "page": page,
        "limit": limit,
        "total": total,
        "totalPages": total_pages,
        "items": item_rows.iter().map(|r| deck_json(r, game)).collect::<Vec<_>>(),
    }))
}

async fn fetch_deck_detail(pool: &PgPool, game: &str, id: &str) -> Res<Option<Value>> {
    let key = db_key(game, id);
    let deck_sql = "
        SELECT deck_id, name, format, format_label, rank, points, share::double precision AS share,
               earnings_text, total_points, regional_top8, regional_wins, international_top8, international_wins,
               variants, raw, source_url,
                CASE WHEN game_id <> 'pokemon' THEN coalesce(
                  (SELECT own.image_url FROM public.limitless_public_cards own
                    WHERE own.card_id = limitless_public_decks.deck_id AND coalesce(own.image_url, '') <> ''),
                  nullif(raw->>'heroScanUrl', ''),
                  (SELECT card.image_url FROM public.limitless_public_deck_core_cards core
                     JOIN public.limitless_public_cards card ON card.game_id = core.game_id
                      AND upper(card.set_code) = upper(coalesce(core.set_code, ''))
                      AND card.normalized_number = regexp_replace(coalesce(core.collector_number, ''), '^0+', '')
                    WHERE core.game_id = limitless_public_decks.game_id AND core.deck_id = limitless_public_decks.deck_id
                      AND coalesce(card.image_url, '') <> ''
                    ORDER BY core.inclusion_share DESC NULLS LAST, core.count DESC NULLS LAST, core.card_key LIMIT 1))
                END AS hero_image
        FROM public.limitless_public_decks
        WHERE game_id = $1 AND deck_id = $2
        LIMIT 1
    ";
    let deck_list = match rows(
        pool,
        deck_sql,
        &[Bind::Text(game.to_owned()), Bind::Text(key.clone())],
    )
    .await
    {
        Ok(list) => list,
        Err(error) if is_missing_table(&error) => Vec::new(),
        Err(error) => return Err(error),
    };
    let Some(deck_row) = deck_list.into_iter().next() else {
        return Ok(None);
    };

    let core_sql = "
        SELECT cc.card_key, cc.display_name, cc.count::double precision AS count,
               cc.inclusion_share::double precision AS inclusion_share,
               cc.set_code, cc.collector_number, cc.source_url,
               lc.card_id, lc.name AS catalog_name, lc.marketplace_card_id,
               lc.marketplace_path, lc.image_url, lc.scan_key
        FROM public.limitless_public_deck_core_cards cc
        LEFT JOIN public.limitless_public_cards lc
          ON lc.game_id = cc.game_id
         AND upper(lc.set_code) = upper(coalesce(cc.set_code, ''))
         AND lc.normalized_number = regexp_replace(coalesce(cc.collector_number, ''), '^0+', '')
        WHERE cc.game_id = $1 AND cc.deck_id = $2
        ORDER BY cc.inclusion_share DESC NULLS LAST, cc.count DESC NULLS LAST, cc.card_key ASC
        LIMIT 60
    ";
    let res_sql = r#"
        SELECT r.tournament_id, r.tournament_name,
               to_char(r.tournament_date, 'YYYY-MM-DD') AS tournament_date_iso,
               r.format, r."placing", r.placing_label, r.variant,
               r.player_id, r.player_name, r.decklist_id,
               (dl.decklist_id IS NOT NULL) AS has_decklist
        FROM public.limitless_public_deck_results r
        LEFT JOIN public.limitless_public_decklists dl ON dl.decklist_id = r.decklist_id
        WHERE r.game_id = $1 AND r.deck_id = $2
        ORDER BY r.tournament_date DESC NULLS LAST, r."placing" ASC
        LIMIT 80
    "#;
    let standings_fallback_sql = r#"
        SELECT s.tournament_id, t.name AS tournament_name,
               to_char(t.tournament_date, 'YYYY-MM-DD') AS tournament_date_iso,
               t.format, s."placing", s.player_id, s.player_name, s.country, s.decklist_id,
               (dl.decklist_id IS NOT NULL) AS has_decklist
        FROM public.limitless_public_tournament_standings s
        JOIN public.limitless_public_tournaments t ON t.tournament_id = s.tournament_id
        LEFT JOIN public.limitless_public_decklists dl ON dl.decklist_id = s.decklist_id
        WHERE s.game_id = $1 AND s.deck_id = $2
        ORDER BY t.tournament_date DESC NULLS LAST, s."placing" ASC
        LIMIT 80
    "#;
    let players_sql = "
        SELECT player_id, player_name, country, rank, points
        FROM public.limitless_public_deck_players
        WHERE game_id = $1 AND deck_id = $2
        ORDER BY rank ASC NULLS LAST, points DESC, player_name ASC
        LIMIT 30
    ";
    let lists_sql = r#"
        SELECT decklist_id, tournament_id, tournament_name,
               to_char(tournament_date, 'YYYY-MM-DD') AS tournament_date_iso,
               player_id, player_name, country, "placing",
               price_usd::double precision AS price_usd, price_eur::double precision AS price_eur
        FROM public.limitless_public_decklists
        WHERE game_id = $1 AND deck_id = $2
        ORDER BY tournament_date DESC NULLS LAST, "placing" ASC NULLS LAST, decklist_id DESC
        LIMIT 40
    "#;

    let id_bind = [Bind::Text(game.to_owned()), Bind::Text(key)];
    let (core_rows, res_rows, fb_rows, player_rows, list_rows) = tokio::try_join!(
        rows_or_empty(pool, core_sql, &id_bind),
        rows_or_empty(pool, res_sql, &id_bind),
        rows_or_empty(pool, standings_fallback_sql, &id_bind),
        rows_or_empty(pool, players_sql, &id_bind),
        rows_or_empty(pool, lists_sql, &id_bind),
    )?;

    let core_cards: Vec<Value> = core_rows
        .iter()
        .map(|r| {
            let sc = str_field(r, "set_code");
            let cn = str_field(r, "collector_number");
            let name = match str_field(r, "catalog_name") {
                "" => str_field(r, "display_name"),
                s => s,
            };
            let cid = {
                let c = pub_id(game, str_field(r, "card_id"));
                if !c.is_empty() {
                    c
                } else if !sc.is_empty() && !cn.is_empty() {
                    let norm = cn.trim_start_matches('0');
                    format!(
                        "{}-{}",
                        sc.to_ascii_lowercase(),
                        if norm.is_empty() { "0" } else { norm }
                    )
                } else {
                    String::new()
                }
            };
            let mcid = i64_field(r, "marketplace_card_id");
            json!({
                "cardKey": str_field(r, "card_key"),
                "cardId": cid,
                "name": name,
                "set": sc,
                "num": cn,
                "count": num_or_null(r, "count"),
                "inclusionShare": num_or_null(r, "inclusion_share"),
                "scanUrl": card_image_url(r, game, sc, cn),
                "marketplaceCardId": mcid,
                "marketplacePath": card_marketplace_path(r),
            })
        })
        .collect();

    let results_source = if !res_rows.is_empty() {
        &res_rows
    } else {
        &fb_rows
    };
    let results: Vec<Value> = results_source
        .iter()
        .map(|r| {
            let iso = str_field(r, "tournament_date_iso");
            let tid_pub = pub_id(game, str_field(r, "tournament_id"));
            json!({
                "tid": tid_pub,
                "tournamentId": tid_pub,
                "tournamentName": str_field(r, "tournament_name"),
                "date": format_short_date(iso, ""),
                "iso": iso,
                "format": str_field(r, "format"),
                "place": num0(r, "placing"),
                "placeLabel": str_field(r, "placing_label"),
                "variant": str_field(r, "variant"),
                "playerId": pub_id(game, str_field(r, "player_id")),
                "player": str_field(r, "player_name"),
                "list": pub_id(game, str_field(r, "decklist_id")),
                "hasList": r.get("has_decklist").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect();

    let players: Vec<Value> = player_rows
        .iter()
        .map(|r| {
            json!({
                "id": pub_id(game, str_field(r, "player_id")),
                "name": str_field(r, "player_name"),
                "flag": str_field(r, "country"),
                "rank": num_or_null(r, "rank"),
                "points": num0(r, "points"),
            })
        })
        .collect();

    let decklists: Vec<Value> = list_rows
        .iter()
        .map(|r| {
            let iso = str_field(r, "tournament_date_iso");
            json!({
                "id": pub_id(game, str_field(r, "decklist_id")),
                "event": pub_id(game, str_field(r, "tournament_id")),
                "eventName": str_field(r, "tournament_name"),
                "date": format_short_date(iso, ""),
                "playerId": pub_id(game, str_field(r, "player_id")),
                "player": str_field(r, "player_name"),
                "flag": str_field(r, "country"),
                "place": num_or_null(r, "placing"),
                "priceUsd": num_or_null(r, "price_usd"),
                "priceEur": num_or_null(r, "price_eur"),
            })
        })
        .collect();

    Ok(Some(json!({
        "game": game,
        "deck": deck_json(&deck_row, game),
        "coreCards": core_cards,
        "results": results,
        "players": players,
        "decklists": decklists,
    })))
}

/// Up to three pictures of an archetype: its leader's card, its own, then its most played cards.
async fn deck_pictures(pool: &PgPool, game: &str, deck: &str) -> Res<Vec<Value>> {
    let sql = "
        SELECT picture FROM (
          SELECT 1 AS place, raw->>'heroScanUrl' AS picture
            FROM public.limitless_public_decks WHERE game_id = $1 AND deck_id = $2
          UNION ALL
          SELECT 0, image_url FROM public.limitless_public_cards WHERE game_id = $1 AND card_id = $2
          UNION ALL
          SELECT 1 + row_number() OVER (ORDER BY core.inclusion_share DESC NULLS LAST, core.card_key), card.image_url
            FROM public.limitless_public_deck_core_cards core
            JOIN public.limitless_public_cards card ON card.game_id = core.game_id
             AND upper(card.set_code) = upper(coalesce(core.set_code, ''))
             AND card.normalized_number = regexp_replace(coalesce(core.collector_number, ''), '^0+', '')
           WHERE core.game_id = $1 AND core.deck_id = $2
        ) pictures
        WHERE coalesce(picture, '') <> ''
        GROUP BY picture ORDER BY min(place) LIMIT 3
    ";
    let binds = [Bind::Text(game.to_owned()), Bind::Text(deck.to_owned())];
    let found = rows_or_empty(pool, sql, &binds).await?;
    Ok(found
        .iter()
        .map(|row| json!(str_field(row, "picture")))
        .collect())
}

async fn fetch_decklist_detail(pool: &PgPool, game: &str, id: &str) -> Res<Option<Value>> {
    let key = db_key(game, id);
    let header_sql = r#"
        SELECT dl.decklist_id, dl.tournament_id,
               coalesce(dl.tournament_name, t.name, '') AS tournament_name,
               to_char(coalesce(dl.tournament_date, t.tournament_date), 'YYYY-MM-DD') AS tournament_date_iso,
               dl.deck_id, coalesce(dl.deck_name, d.name, '') AS deck_name,
               dl.player_id, dl.player_name, dl.country, dl."placing",
               coalesce(dl.format, t.format, '') AS format,
               dl.lang, dl.is_jp,
               dl.price_usd::double precision AS price_usd,
               dl.price_eur::double precision AS price_eur,
               dl.source_url, dl.raw
        FROM public.limitless_public_decklists dl
        LEFT JOIN public.limitless_public_tournaments t ON t.tournament_id = dl.tournament_id
        LEFT JOIN public.limitless_public_decks d ON d.deck_id = dl.deck_id
        WHERE dl.game_id = $1 AND dl.decklist_id = $2
        LIMIT 1
    "#;
    let cards_sql = "
        SELECT c.card_key, c.card_name, c.count::double precision AS count, c.section,
               c.set_code, c.collector_number, c.source_url,
               lc.card_id, lc.marketplace_card_id, lc.marketplace_path, lc.image_url, lc.scan_key,
               CASE WHEN lc.marketplace_card_id IS NOT NULL THEN lc.name END AS own_name,
               lc.usd_price::double precision AS usd_price,
               lc.eur_price::double precision AS eur_price
        FROM public.limitless_public_decklist_cards c
        LEFT JOIN public.limitless_public_cards lc
          ON lc.game_id = c.game_id
         AND upper(lc.set_code) = upper(coalesce(c.set_code, ''))
         AND lc.normalized_number = regexp_replace(coalesce(c.collector_number, ''), '^0+', '')
        WHERE c.game_id = $1 AND c.decklist_id = $2
        ORDER BY CASE lower(c.section)
                   WHEN 'leader' THEN 1
                   WHEN 'digi-egg' THEN 1
                   WHEN 'pokemon' THEN 1
                   WHEN 'character' THEN 2
                   WHEN 'digimon' THEN 2
                   WHEN 'unit' THEN 2
                   WHEN 'trainer' THEN 2
                   WHEN 'tamer' THEN 3
                   WHEN 'pilot' THEN 3
                   WHEN 'event' THEN 3
                   WHEN 'energy' THEN 3
                   WHEN 'stage' THEN 4
                   WHEN 'option' THEN 4
                   WHEN 'command' THEN 4
                   WHEN 'base' THEN 5
                   ELSE 6
                 END,
                 c.section ASC, c.count DESC, c.card_name ASC
    ";
    let id_bind = [Bind::Text(game.to_owned()), Bind::Text(key.clone())];
    let (h_rows, c_rows) = tokio::try_join!(
        rows_or_empty(pool, header_sql, &id_bind),
        rows_or_empty(pool, cards_sql, &id_bind),
    )?;
    if h_rows.is_empty() && c_rows.is_empty() {
        return Ok(None);
    }

    let deck_key = h_rows
        .first()
        .map(|h| str_field(h, "deck_id").to_owned())
        .unwrap_or_default();
    let fan = if c_rows.is_empty() && !deck_key.is_empty() {
        deck_pictures(pool, game, &deck_key).await?
    } else {
        Vec::new()
    };

    let mut pokemon = Vec::new();
    let mut trainer = Vec::new();
    let mut energy = Vec::new();
    let mut flat = Vec::new();
    let mut section_order = Vec::<String>::new();
    let mut section_map = HashMap::<String, Vec<Value>>::new();

    for r in &c_rows {
        let sc = str_field(r, "set_code");
        let cn = str_field(r, "collector_number");
        let section = str_field(r, "section");
        let sec_key = if section.is_empty() { "cards" } else { section };
        let mcid = i64_field(r, "marketplace_card_id");
        let cid = {
            let c = pub_id(game, str_field(r, "card_id"));
            if !c.is_empty() {
                c
            } else if !sc.is_empty() && !cn.is_empty() {
                let norm = cn.trim_start_matches('0');
                format!(
                    "{}-{}",
                    sc.to_ascii_lowercase(),
                    if norm.is_empty() { "0" } else { norm }
                )
            } else {
                String::new()
            }
        };
        let item = json!({
            "section": sec_key,
            "count": num0(r, "count"),
            "name": Some(str_field(r, "own_name")).filter(|name| game != "pokemon" && !name.is_empty())
                .unwrap_or_else(|| str_field(r, "card_name")),
            "set": sc,
            "num": cn,
            "cardId": cid,
            "scanUrl": card_image_url(r, game, sc, cn),
            "marketplaceCardId": mcid,
            "marketplacePath": card_marketplace_path(r),
            "usdPrice": num_or_null(r, "usd_price"),
            "eurPrice": num_or_null(r, "eur_price"),
        });
        match sec_key {
            "pokemon" => pokemon.push(item.clone()),
            "energy" => energy.push(item.clone()),
            _ => trainer.push(item.clone()),
        }
        if !section_map.contains_key(sec_key) {
            section_order.push(sec_key.to_owned());
        }
        section_map
            .entry(sec_key.to_owned())
            .or_default()
            .push(item.clone());
        flat.push(item);
    }

    let sections: Vec<Value> = section_order
        .into_iter()
        .map(|k| {
            let cards = section_map.remove(&k).unwrap_or_default();
            let total: i64 = cards
                .iter()
                .map(|c| c.get("count").and_then(Value::as_i64).unwrap_or(0))
                .sum();
            json!({
                "key": k,
                "label": section_title(&k),
                "count": total,
                "cards": cards,
            })
        })
        .collect();

    let h = h_rows
        .first()
        .cloned()
        .unwrap_or_else(|| json!({ "decklist_id": key }));
    let iso = str_field(&h, "tournament_date_iso");
    Ok(Some(json!({
        "game": game,
        "decklist": {
            "id": pub_id(game, str_field(&h, "decklist_id")),
            "deck": pub_id(game, str_field(&h, "deck_id")),
            "deckName": str_field(&h, "deck_name"),
            "event": pub_id(game, str_field(&h, "tournament_id")),
            "eventName": str_field(&h, "tournament_name"),
            "date": format_short_date(iso, ""),
            "iso": iso,
            "playerId": pub_id(game, str_field(&h, "player_id")),
            "player": str_field(&h, "player_name"),
            "flag": str_field(&h, "country"),
            "place": num_or_null(&h, "placing"),
            "format": str_field(&h, "format"),
            "lang": str_field(&h, "lang"),
            "isJp": h.get("is_jp").and_then(Value::as_bool).unwrap_or(false),
            "priceUsd": num_or_null(&h, "price_usd"),
            "priceEur": num_or_null(&h, "price_eur"),
            "sourceUrl": str_field(&h, "source_url"),
            "fan": fan,
        },
        "sections": sections,
        "pokemon": pokemon,
        "trainer": trainer,
        "energy": energy,
        "cards": flat,
    })))
}

async fn fetch_players_view(pool: &PgPool, game: &str, qs: &http::Query) -> Res<Value> {
    let rank = clean_text(qs.search_param("rank"), 24).to_ascii_lowercase();
    let region = clean_text(qs.search_param("region"), 8).to_ascii_uppercase();
    let query = clean_text(qs.search_param("q"), 100);
    let page = clean_page(qs.search_param("page"));
    let limit = clean_limit(qs.search_param("limit"), 50, 200);
    let offset = (page - 1) * limit;

    let mut clauses = Vec::<String>::new();
    let mut binds = Vec::<Bind>::new();
    binds.push(Bind::Text(game.to_owned()));
    clauses.push("game_id = $1".to_owned());

    if !region.is_empty() && region != "ALL" {
        binds.push(Bind::Text(region.clone()));
        clauses.push(format!("coalesce(raw->>'region', 'OT') = ${}", binds.len()));
    }
    if !query.is_empty() {
        binds.push(Bind::Text(format!("%{query}%")));
        let n = binds.len();
        clauses.push(format!(
            "(display_name ILIKE ${n} OR coalesce(country, '') ILIKE ${n} OR coalesce(raw->>'countryName', '') ILIKE ${n})"
        ));
    }
    let where_sql = format!("WHERE {}", clauses.join(" AND "));
    let order_sql = match rank.as_str() {
        "earnings" => "ORDER BY coalesce((raw->>'earnings')::bigint, 0) DESC, coalesce((raw->>'points')::bigint, 0) DESC, player_id ASC",
        "wins" => "ORDER BY coalesce((raw->>'wins')::bigint, 0) DESC, coalesce((raw->>'top8')::bigint, 0) DESC, coalesce((raw->>'points')::bigint, 0) DESC",
        "top8" => "ORDER BY coalesce((raw->>'top8')::bigint, 0) DESC, coalesce((raw->>'points')::bigint, 0) DESC",
        _ => "ORDER BY coalesce((raw->>'points')::bigint, 0) DESC, coalesce((raw->>'rank')::bigint, 999999) ASC, player_id ASC",
    };

    let count_sql =
        format!("SELECT count(*)::bigint AS total FROM public.limitless_players {where_sql}");
    let mut list_binds = binds.clone();
    list_binds.push(Bind::Int(limit));
    let lim_n = list_binds.len();
    list_binds.push(Bind::Int(offset));
    let off_n = list_binds.len();
    let list_sql = format!(
        "SELECT player_id, display_name, country, raw
         FROM public.limitless_players
         {where_sql}
         {order_sql}
         LIMIT ${lim_n} OFFSET ${off_n}"
    );
    let (count_rows, item_rows) = tokio::try_join!(
        rows_or_empty(pool, &count_sql, &binds),
        rows_or_empty(pool, &list_sql, &list_binds),
    )?;
    let total = count_rows
        .first()
        .and_then(|r| i64_field(r, "total"))
        .unwrap_or(0);
    let total_pages = ((total + limit - 1) / limit).max(1);
    Ok(json!({
        "game": game,
        "rank": if rank.is_empty() { "points" } else { rank.as_str() },
        "region": region,
        "page": page,
        "limit": limit,
        "total": total,
        "totalPages": total_pages,
        "items": item_rows.iter().map(|r| player_json(r, game)).collect::<Vec<_>>(),
    }))
}

async fn fetch_player_detail(pool: &PgPool, game: &str, id: &str) -> Res<Option<Value>> {
    let key = db_key(game, id);
    let p_sql = "SELECT player_id, display_name, country, raw FROM public.limitless_players WHERE game_id = $1 AND player_id = $2 LIMIT 1";
    let s_sql = r#"
        SELECT s.tournament_id, t.name AS tournament_name,
               to_char(t.tournament_date, 'YYYY-MM-DD') AS tournament_date_iso,
               s."placing", s.deck_id, s.deck_name, s.decklist_id, s.raw,
               (dl.decklist_id IS NOT NULL) AS has_decklist
        FROM public.limitless_public_tournament_standings s
        LEFT JOIN public.limitless_public_tournaments t ON t.tournament_id = s.tournament_id
        LEFT JOIN public.limitless_public_decklists dl ON dl.decklist_id = s.decklist_id
        WHERE s.game_id = $1 AND s.player_id = $2
        ORDER BY t.tournament_date DESC NULLS LAST, s."placing" ASC
        LIMIT 120
    "#;
    let id_bind = [Bind::Text(game.to_owned()), Bind::Text(key.clone())];
    let (p_rows, s_rows) = tokio::try_join!(
        rows_or_empty(pool, p_sql, &id_bind),
        rows_or_empty(pool, s_sql, &id_bind),
    )?;

    let p_row = match p_rows.into_iter().next() {
        Some(r) => r,
        None if !s_rows.is_empty() => json!({
            "player_id": key,
            "display_name": id,
            "country": "",
            "raw": {},
        }),
        None => return Ok(None),
    };

    let mut seen = HashSet::<(String, i64)>::new();
    let mut results = Vec::<Value>::new();

    for r in &s_rows {
        let tid = pub_id(game, str_field(r, "tournament_id"));
        let place = i64_field(r, "placing").unwrap_or(0);
        seen.insert((tid.clone(), place));
        let iso = str_field(r, "tournament_date_iso");
        let sprites = raw_strings(r, "sprites");
        results.push(json!({
            "tid": tid,
            "tournamentName": str_field(r, "tournament_name"),
            "date": format_short_date(iso, ""),
            "iso": iso,
            "place": place,
            "deckId": pub_id(game, str_field(r, "deck_id")),
            "deckName": str_field(r, "deck_name"),
            "sprite": sprites.first().cloned().unwrap_or_default(),
            "sprites": sprites,
            "list": pub_id(game, str_field(r, "decklist_id")),
            "hasList": r.get("has_decklist").and_then(Value::as_bool).unwrap_or(false),
        }));
    }

    if let Some(finishes) = raw_obj(&p_row).get("finishes").and_then(Value::as_array) {
        for f in finishes {
            let tid = pub_id(
                game,
                f.get("tournamentId").and_then(Value::as_str).unwrap_or(""),
            );
            let place = f.get("placing").and_then(Value::as_i64).unwrap_or(0);
            if !tid.is_empty() && seen.contains(&(tid.clone(), place)) {
                continue;
            }
            let sprites: Vec<String> = f
                .get("sprites")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            results.push(json!({
                "tid": tid,
                "tournamentName": f.get("tournamentName").and_then(Value::as_str).unwrap_or(""),
                "date": f.get("dateText").and_then(Value::as_str).unwrap_or(""),
                "place": place,
                "deckId": pub_id(game, f.get("deckId").and_then(Value::as_str).unwrap_or("")),
                "deckName": f.get("deckName").and_then(Value::as_str).unwrap_or(""),
                "sprite": sprites.first().cloned().unwrap_or_default(),
                "sprites": sprites,
                "list": pub_id(game, f.get("decklistId").and_then(Value::as_str).unwrap_or("")),
                "hasList": false,
                "cash": f.get("cashText").and_then(Value::as_str).unwrap_or(""),
                "points": f.get("points").and_then(Value::as_i64).unwrap_or(0),
            }));
        }
    }

    Ok(Some(json!({
        "game": game,
        "player": player_json(&p_row, game),
        "results": results,
    })))
}

async fn fetch_sets_view(pool: &PgPool, game: &str) -> Res<Value> {
    let sql = "
        SELECT set_code, name, era, to_char(release_date, 'YYYY-MM-DD') AS release_date_iso,
               card_count, playability_pct::double precision AS playability_pct,
               usd_total::double precision AS usd_total, eur_total::double precision AS eur_total,
               symbol_key, source_url
        FROM public.limitless_public_sets
        WHERE game_id = $1
        ORDER BY release_date DESC NULLS LAST, set_code ASC
    ";
    let list = rows_or_empty(pool, sql, &[Bind::Text(game.to_owned())]).await?;
    let items: Vec<Value> = list
        .iter()
        .map(|r| {
            let sym = str_field(r, "symbol_key");
            let iso = str_field(r, "release_date_iso");
            json!({
                "code": pub_id(game, str_field(r, "set_code")),
                "name": str_field(r, "name"),
                "era": str_field(r, "era"),
                "releaseDate": format_short_date(iso, ""),
                "iso": iso,
                "cardCount": num0(r, "card_count"),
                "playabilityPct": num_or_null(r, "playability_pct"),
                "usdTotal": num_or_null(r, "usd_total"),
                "eurTotal": num_or_null(r, "eur_total"),
                "symbolUrl": if sym.is_empty() { String::new() } else if sym.starts_with('/') { sym.to_owned() } else { format!("/card-images/competitive/{sym}") },
                "sourceUrl": str_field(r, "source_url"),
            })
        })
        .collect();
    Ok(json!({ "game": game, "total": items.len(), "items": items }))
}

async fn fetch_cards_view(pool: &PgPool, game: &str, qs: &http::Query) -> Res<Value> {
    let set_code = clean_entity_id(qs.search_param("set"), 24).to_ascii_uppercase();
    let query = clean_text(qs.search_param("q"), 100);
    let page = clean_page(qs.search_param("page"));
    let limit = clean_limit(qs.search_param("limit"), 60, 200);
    let offset = (page - 1) * limit;

    let mut clauses = Vec::<String>::new();
    let mut binds = Vec::<Bind>::new();
    binds.push(Bind::Text(game.to_owned()));
    clauses.push("c.game_id = $1".to_owned());

    if !set_code.is_empty() {
        binds.push(Bind::Text(set_code.clone()));
        clauses.push(format!("upper(c.set_code) = ${}", binds.len()));
    }
    if !query.is_empty() {
        binds.push(Bind::Text(format!("%{query}%")));
        let n = binds.len();
        clauses.push(format!(
            "(c.name ILIKE ${n} OR c.set_code ILIKE ${n} OR coalesce(c.set_name,'') ILIKE ${n} OR c.collector_number ILIKE ${n} OR coalesce(c.card_type,'') ILIKE ${n})"
        ));
    }
    let where_sql = format!("WHERE {}", clauses.join(" AND "));

    let count_sql = format!(
        "SELECT count(*)::bigint AS total FROM public.limitless_public_cards c {where_sql}"
    );
    let mut list_binds = binds.clone();
    list_binds.push(Bind::Int(limit));
    let lim_n = list_binds.len();
    list_binds.push(Bind::Int(offset));
    let off_n = list_binds.len();
    let list_sql = format!(
        "SELECT c.card_id, c.set_code, c.set_name, c.collector_number, c.name, c.supertype,
                c.card_type, c.hp, c.rarity, c.usd_price::double precision AS usd_price,
                c.eur_price::double precision AS eur_price, c.marketplace_card_id,
                c.marketplace_path, c.image_url, c.scan_key, c.source_url,
                0::bigint AS decklist_count
         FROM public.limitless_public_cards c
         LEFT JOIN public.limitless_public_sets s
           ON s.game_id = c.game_id
          AND s.set_code = CASE WHEN c.game_id = 'pokemon' THEN c.set_code ELSE c.game_id || ':' || c.set_code END
         {where_sql}
         ORDER BY s.release_date DESC NULLS LAST, c.set_code ASC,
                  NULLIF(regexp_replace(c.collector_number, '[^0-9]', '', 'g'), '')::integer ASC NULLS LAST,
                  c.collector_number ASC
         LIMIT ${lim_n} OFFSET ${off_n}"
    );
    let (count_rows, item_rows) = tokio::try_join!(
        rows_or_empty(pool, &count_sql, &binds),
        rows_or_empty(pool, &list_sql, &list_binds),
    )?;
    let total = count_rows
        .first()
        .and_then(|r| i64_field(r, "total"))
        .unwrap_or(0);
    let total_pages = ((total + limit - 1) / limit).max(1);
    Ok(json!({
        "game": game,
        "set": set_code,
        "q": query,
        "page": page,
        "limit": limit,
        "total": total,
        "totalPages": total_pages,
        "items": item_rows.iter().map(|r| card_json(r, game)).collect::<Vec<_>>(),
    }))
}

async fn fetch_card_detail(pool: &PgPool, game: &str, id: &str) -> Res<Option<Value>> {
    let cid = db_key(game, &id.to_ascii_lowercase());
    let card_sql = "
        SELECT card_id, set_code, set_name, collector_number, normalized_number, name, supertype,
               card_type, hp, rarity, usd_price::double precision AS usd_price,
               eur_price::double precision AS eur_price, marketplace_card_id,
               marketplace_path, image_url, scan_key, source_url,
               0::bigint AS decklist_count
        FROM public.limitless_public_cards
        WHERE game_id = $1 AND lower(card_id) = lower($2)
        LIMIT 1
    ";
    let Some(c_row) = rows_or_empty(
        pool,
        card_sql,
        &[Bind::Text(game.to_owned()), Bind::Text(cid)],
    )
    .await?
    .into_iter()
    .next() else {
        return Ok(None);
    };
    let sc = str_field(&c_row, "set_code").to_ascii_uppercase();
    let norm_num = str_field(&c_row, "normalized_number").to_owned();

    let decks_sql = "
        SELECT d.deck_id, d.name, d.share::double precision AS share, d.points, d.raw,
               cc.count::double precision AS avg_count, cc.inclusion_share::double precision AS inclusion_share
        FROM public.limitless_public_deck_core_cards cc
        JOIN public.limitless_public_decks d ON d.deck_id = cc.deck_id
        WHERE cc.game_id = $1
          AND upper(coalesce(cc.set_code, '')) = $2
          AND regexp_replace(coalesce(cc.collector_number, ''), '^0+', '') = $3
        ORDER BY d.share DESC, d.points DESC
        LIMIT 30
    ";
    let lists_sql = r#"
        SELECT dl.decklist_id, dl.deck_id, dl.deck_name, dl.tournament_id, dl.tournament_name,
               to_char(dl.tournament_date, 'YYYY-MM-DD') AS tournament_date_iso,
               dl.player_id, dl.player_name, dl.country, dl."placing",
               dc.count::double precision AS card_count
        FROM public.limitless_public_decklist_cards dc
        JOIN public.limitless_public_decklists dl ON dl.decklist_id = dc.decklist_id
        WHERE dc.game_id = $1
          AND upper(coalesce(dc.set_code, '')) = $2
          AND regexp_replace(coalesce(dc.collector_number, ''), '^0+', '') = $3
        ORDER BY dl.tournament_date DESC NULLS LAST, dl."placing" ASC NULLS LAST
        LIMIT 30
    "#;
    let card_binds = [
        Bind::Text(game.to_owned()),
        Bind::Text(sc),
        Bind::Text(norm_num),
    ];
    let (deck_rows, list_rows) = tokio::try_join!(
        rows_or_empty(pool, decks_sql, &card_binds),
        rows_or_empty(pool, lists_sql, &card_binds),
    )?;

    let decks: Vec<Value> = deck_rows
        .iter()
        .map(|r| {
            let mut obj = deck_json(r, game);
            if let Some(m) = obj.as_object_mut() {
                m.insert("avgCount".to_owned(), num_or_null(r, "avg_count"));
                m.insert(
                    "inclusionShare".to_owned(),
                    num_or_null(r, "inclusion_share"),
                );
            }
            obj
        })
        .collect();

    let decklists: Vec<Value> = list_rows
        .iter()
        .map(|r| {
            let iso = str_field(r, "tournament_date_iso");
            json!({
                "id": pub_id(game, str_field(r, "decklist_id")),
                "deck": pub_id(game, str_field(r, "deck_id")),
                "deckName": str_field(r, "deck_name"),
                "event": pub_id(game, str_field(r, "tournament_id")),
                "eventName": str_field(r, "tournament_name"),
                "date": format_short_date(iso, ""),
                "playerId": pub_id(game, str_field(r, "player_id")),
                "player": str_field(r, "player_name"),
                "flag": str_field(r, "country"),
                "place": num_or_null(r, "placing"),
                "count": num0(r, "card_count"),
            })
        })
        .collect();

    Ok(Some(json!({
        "game": game,
        "card": card_json(&c_row, game),
        "decks": decks,
        "decklists": decklists,
    })))
}

async fn respond(
    state: &RouteState,
    uri: &Uri,
    headers: &HeaderMap,
) -> Result<Response, sqlx::Error> {
    let pool = state.api.read();
    let game = resolve_competitive_game(uri, headers);
    let qs = http::Query::from_uri(uri);
    let p = |k: &str| qs.search_param(k);

    let decklist_id = clean_entity_id(p("decklistId"), 96);
    if !decklist_id.is_empty() {
        return Ok(
            match fetch_decklist_detail(pool, game, &decklist_id).await? {
                Some(detail) => {
                    http::json_with(StatusCode::OK, detail, &[("cache-control", DETAIL_CACHE)])
                }
                None => http::json(
                    StatusCode::NOT_FOUND,
                    json!({ "error": "Decklist not found." }),
                ),
            },
        );
    }

    let deck_id = clean_deck_id(p("deckId"));
    if !deck_id.is_empty() {
        return Ok(match fetch_deck_detail(pool, game, &deck_id).await? {
            Some(detail) => {
                http::json_with(StatusCode::OK, detail, &[("cache-control", DETAIL_CACHE)])
            }
            None => http::json(StatusCode::NOT_FOUND, json!({ "error": "Deck not found." })),
        });
    }

    let tournament_id = clean_tournament_id(p("tournamentId"));
    if !tournament_id.is_empty() {
        let s_lim = clean_limit(p("standingsLimit"), 256, 1024);
        return Ok(
            match fetch_tournament_detail(pool, game, &tournament_id, s_lim).await? {
                Some(detail) => {
                    http::json_with(StatusCode::OK, detail, &[("cache-control", DETAIL_CACHE)])
                }
                None => http::json(
                    StatusCode::NOT_FOUND,
                    json!({ "error": "Tournament not found." }),
                ),
            },
        );
    }

    let player_id = clean_entity_id(p("playerId"), 80);
    if !player_id.is_empty() {
        return Ok(match fetch_player_detail(pool, game, &player_id).await? {
            Some(detail) => {
                http::json_with(StatusCode::OK, detail, &[("cache-control", DETAIL_CACHE)])
            }
            None => http::json(
                StatusCode::NOT_FOUND,
                json!({ "error": "Player not found." }),
            ),
        });
    }

    let card_id = clean_entity_id(p("cardId"), 80);
    if !card_id.is_empty() {
        return Ok(match fetch_card_detail(pool, game, &card_id).await? {
            Some(detail) => {
                http::json_with(StatusCode::OK, detail, &[("cache-control", DETAIL_CACHE)])
            }
            None => http::json(StatusCode::NOT_FOUND, json!({ "error": "Card not found." })),
        });
    }

    let view = clean_text(p("view"), 32).to_ascii_lowercase();
    let payload = match view.as_str() {
        "tournaments" => fetch_tournaments_view(pool, game, &qs).await?,
        "decks" => fetch_decks_view(pool, game, &qs).await?,
        "players" => fetch_players_view(pool, game, &qs).await?,
        "sets" => fetch_sets_view(pool, game).await?,
        "cards" => fetch_cards_view(pool, game, &qs).await?,
        _ => fetch_overview(pool, game).await?,
    };
    let cc = if view.is_empty() || view == "overview" {
        OVERVIEW_CACHE
    } else {
        LIST_CACHE
    };
    Ok(http::json_with(
        StatusCode::OK,
        payload,
        &[("cache-control", cc)],
    ))
}

pub async fn handler(
    State(state): State<RouteState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let response = if method == Method::OPTIONS {
        with_headers(
            StatusCode::NO_CONTENT.into_response(),
            &[("allow", "GET, OPTIONS")],
        )
    } else if method != Method::GET {
        http::json_with(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({ "error": "Method not allowed." }),
            &[("allow", "GET, OPTIONS")],
        )
    } else {
        match respond(&state, &uri, &headers).await {
            Ok(response) => response,
            Err(error) => failed(
                "marketplace-competitive",
                &error,
                "Marketplace competitive data failed.",
            ),
        }
    };
    with_headers(response, &CORS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_limit_bounds() {
        assert_eq!(clean_limit(None, 50, 200), 50);
        assert_eq!(clean_limit(Some("999"), 50, 200), 200);
        assert_eq!(clean_limit(Some("-5"), 50, 200), 1);
        assert_eq!(clean_limit(Some("abc"), 50, 200), 50);
    }

    #[test]
    fn clean_tournament_id_filters() {
        assert_eq!(clean_tournament_id(Some("587")), "587");
        assert_eq!(clean_tournament_id(Some("jp_497318")), "jp_497318");
        assert_eq!(clean_tournament_id(Some("587; DROP TABLE")), "587DROPTABLE");
    }

    #[test]
    fn clean_deck_id_allows_slugs_and_numbers() {
        assert_eq!(clean_deck_id(Some("74")), "74");
        assert_eq!(clean_deck_id(Some("blue-white")), "blue-white");
        assert_eq!(clean_deck_id(Some("one_piece:74")), "one_piece:74");
    }

    #[test]
    fn game_resolution_and_key_namespacing() {
        assert_eq!(normalize_competitive_game(""), "pokemon");
        assert_eq!(normalize_competitive_game("one-piece"), "one_piece");
        assert_eq!(normalize_competitive_game("OP"), "one_piece");
        assert_eq!(normalize_competitive_game("digimon"), "digimon");
        assert_eq!(normalize_competitive_game("star-wars"), "star_wars");
        assert_eq!(
            normalize_competitive_game("dragon-ball-super"),
            "dragon_ball_super"
        );
        assert_eq!(
            normalize_competitive_game("battle-spirits-saga"),
            "battle_spirits_saga"
        );
        assert_eq!(normalize_competitive_game("riftbound"), "riftbound");
        assert_eq!(normalize_competitive_game("gundam"), "gundam");
        assert_eq!(normalize_competitive_game("lorcana"), "lorcana");

        assert_eq!(db_key("pokemon", "587"), "587");
        assert_eq!(db_key("one_piece", "447"), "one_piece:447");
        assert_eq!(db_key("one_piece", "one_piece:447"), "one_piece:447");
        assert_eq!(pub_id("one_piece", "one_piece:447"), "447");
        assert_eq!(pub_id("pokemon", "587"), "587");
    }

    #[test]
    fn scan_path_pads_numeric_and_preserves_alpha_numbers() {
        assert_eq!(
            scan_path("twm", "130"),
            "/card-images/competitive/scans/TWM_130_R_EN.png"
        );
        assert_eq!(
            scan_path("PRE", "4"),
            "/card-images/competitive/scans/PRE_004_R_EN.png"
        );
        assert_eq!(
            scan_path("SVP", "001"),
            "/card-images/competitive/scans/SVP_001_R_EN.png"
        );
        assert_eq!(scan_path("", "1"), "");
    }

    #[test]
    fn aggregate_standings_meta_computes_shares_descending() {
        let rows = vec![
            json!({ "deck": "284", "deckName": "Dragapult ex", "sprites": ["dragapult"] }),
            json!({ "deck": "284", "deckName": "Dragapult ex", "sprites": ["dragapult"] }),
            json!({ "deck": "289", "deckName": "Gardevoir", "sprites": ["gardevoir"] }),
            json!({ "deck": "", "deckName": "", "sprites": [] }),
        ];
        let meta = aggregate_standings_meta(&rows);
        assert_eq!(meta.len(), 2);
        assert_eq!(meta[0]["deckId"], "284");
        assert_eq!(meta[0]["count"], 2);
        assert_eq!(meta[0]["share"], 66.67);
    }

    #[test]
    fn i64_field_parses_numbers_and_bigint_strings() {
        assert_eq!(i64_field(&json!({ "total": 549 }), "total"), Some(549));
        assert_eq!(i64_field(&json!({ "total": "549" }), "total"), Some(549));
        assert_eq!(
            i64_field(
                &json!({ "marketplace_card_id": "575664" }),
                "marketplace_card_id"
            ),
            Some(575664)
        );
        assert_eq!(i64_field(&json!({ "total": null }), "total"), None);
    }

    #[test]
    fn format_short_date_formats_iso() {
        assert_eq!(format_short_date("2026-12-03", ""), "03 Dec 26");
        assert_eq!(format_short_date("2026-12-03", "Custom"), "Custom");
    }
}
