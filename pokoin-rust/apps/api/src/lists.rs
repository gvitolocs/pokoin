//! Prebuilt list snapshots: set desks and artist desks are fixed catalog data,
//! so they are built once (with prices applied) by `pokoin-api job build-lists`
//! and served by one primary-key read, in plain JSON or `c1`.
//!
//! - `marketplace_list_snapshots (kind, key)` lives in every game database. The
//!   body is exactly what `/api/marketplace-expansion-page` or
//!   `/api/marketplace-artist-cards` returned, all pages joined, with gaps in
//!   tile prices filled from the daily median (what the SPA did per card).
//! - `marketplace_card_daily_median` holds one display median per card: the
//!   last day of the card-sales series, from the same Rust function the
//!   `/api/marketplace-card-sales` route uses.
//!
//! A missing snapshot answers 404 `{"missing":true}` and the SPA falls back to
//! the live routes, so a new set is never blank.
//!
//! `kind=seller` (key: the lowercase shop handle) is a stored seller book
//! (`marketplace_seller_books`, commerce `seller_book.rs`): a whole shop in
//! c1v2, served as stored, with the brotli-11 copy `--kind=seller` builds on
//! nezopt. The page checks `marketplace-seller-shop?fresh=1` after painting.
//!
//! `kind=species` (key: the National Dex number) is every single of one
//! Pokémon, chosen by the catalogue's dex column: the species hub
//! (`/marketplace/<lang>/pokemon/<slug>`) cannot use a `name` list for it,
//! because an exact-name read answers "Giratina" but never "Giratina VSTAR".

use std::sync::{Arc, LazyLock};

use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, Request, StatusCode, Uri},
    response::Response,
    Router,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use tokio::{sync::Semaphore, task::JoinSet};
use tower::ServiceExt;

use crate::{catalog_api, related, AppState};
use pokoin_api_common::{compact, stages};
use pokoin_catalog_api::pages::home_page;
use pokoin_catalog_api::shared::{page_snapshot, sold_trends};
use pokoin_shared_dictionary::SharedDictionary;

/// The RFC 9842 shared dictionary for `c1v2` list snapshots: raw content
/// trained on every list snapshot (128 KB). A new dictionary is a new file and
/// id; snapshots carry the id they were compressed with.
static DICTIONARY: LazyLock<SharedDictionary> =
    LazyLock::new(|| SharedDictionary::new(include_bytes!("../assets/c1-shared-d30efab9dda40a4b.dict").to_vec()));
/// Browsers keep the dictionary a day, then revalidate it (ETag is its id), so
/// a new dictionary reaches them without a new URL.
const DICTIONARY_CACHE: &str = "public, max-age=86400";

const KINDS: [&str; 5] = ["set", "artist", "name", "species", "seller"];
/// Static between builds; the builder runs every 15 min (sets) / hourly (artists).
const LIST_CACHE: &str = "public, max-age=120, s-maxage=900, stale-while-revalidate=86400";
/// A shop moves with every sale: rebuilt within minutes of a change, and the
/// page checks the live stamp after painting, so the edge keeps a minute.
const SELLER_CACHE: &str = "public, max-age=30, s-maxage=60, stale-while-revalidate=86400";
/// A `dict=` URL that did not earn `dcb`. `s-maxage=0` is not stored by the
/// edge micro-cache. `private` is not used: a private 200 marks the whole
/// `/api/marketplace-list` pathname uncacheable for five minutes (edge.rs).
const LIST_CACHE_DICT_FALLBACK: &str = "public, max-age=120, s-maxage=0";
/// The SPA's set-desk page size; a set is complete when a page comes back short.
const SET_PAGE: usize = 400;
const ARTIST_LIMIT: usize = 20_000;
/// The satellite home rail size the route asks for at its upper bound.
const HOME_LIMIT: i64 = 48;

fn clean_key(raw: Option<&str>) -> Option<String> {
    let key = raw.unwrap_or("").trim().to_ascii_lowercase();
    let ok = !key.is_empty()
        && key.len() <= 400
        && key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    ok.then_some(key)
}

/// The database a list is read from, whatever named the game.
/// [`crate::suggest::game_from`] only lowercases and turns `-` into `_`, so an
/// alias of a configured game (`onepiece`, `op`) looked up
/// `ONEPIECE_MARKETPLACE_DATABASE_URL`, found nothing and answered 503 while
/// `game=one_piece` answered that game's list. Only a token the game table knows
/// becomes its canonical id: Pokémon keeps its pool for every spelling, and a
/// name the table does not know stays itself, so it still answers 503 rather than
/// silently reading Pokémon.
fn pool_game(game: &str) -> String {
    let resolved = pokoin_api_common::game::normalize_game(game);
    match pokoin_api_common::game::ingest_game_config(&resolved) {
        Some(config) => config.id.to_owned(),
        None => game.to_owned(),
    }
}

/// The two names one list request carries: the game `kind=seller` matches
/// against `marketplace_seller_books.game`, which stays what
/// [`crate::suggest::game_from`] returned (`onepiece` is its own token there),
/// and the database the snapshot kinds read, where an alias is followed to the
/// canonical id (`onepiece` → `one_piece`).
fn request_games(headers: &HeaderMap, query_game: Option<&str>) -> (String, String) {
    let requested = crate::suggest::game_from(headers, query_game);
    let pool = pool_game(&requested);
    (requested, pool)
}

/// The database `/api/marketplace-daily-medians` reads, named by the token the
/// request carried: [`pool_game`] follows an alias of a configured game to that
/// game's database, as [`request_games`] does for the snapshot kinds, and leaves
/// every other name the request spelled it.
fn median_pool_game(headers: &HeaderMap, query_game: Option<&str>) -> String {
    pool_game(&crate::suggest::game_from(headers, query_game))
}

/// `GET /api/marketplace-list?kind=set|artist|name|species&key=<slug or dex>[&game=][&format=c1]`
/// (`kind=seller` is served from `marketplace_seller_books`, see `seller_list`).
pub async fn list(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let q = pokoin_api_common::http::Query::from_uri(&uri);
    let kind = q.first("kind").unwrap_or("").trim().to_ascii_lowercase();
    if !KINDS.contains(&kind.as_str()) {
        return catalog_api::response(
            StatusCode::BAD_REQUEST,
            json!({"error": "kind must be set, artist, name, species or seller."}),
            "no-store",
        );
    }
    let Some(key) = clean_key(q.first("key")) else {
        return catalog_api::response(StatusCode::BAD_REQUEST, json!({"error": "key is required."}), "no-store");
    };
    let (seller_game, game) = request_games(&headers, q.first("game"));
    if kind == "seller" {
        return seller_list(&state, &headers, &uri, &key, &seller_game).await;
    }
    let Some(pool) = catalog_api::game_pool(&state, &game).await else {
        return catalog_api::response(StatusCode::SERVICE_UNAVAILABLE, json!({"error": "Marketplace database unavailable."}), "no-store");
    };
    let wanted = catalog_api::wanted(&headers, &uri);
    let brotli = accepts_coding(&headers, "br");
    // `dcb` only when `?dict=` is the current id. The plain URL never emits it:
    // Cloudflare keys on the URL, not on `Available-Dictionary`.
    let dictionary = &*DICTIONARY;
    let dictionary_id = dictionary.id();
    let dict_query = q.first("dict").map(str::trim);
    let dcb_ready = accepts_coding(&headers, "dcb")
        && headers
            .get("available-dictionary")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| dictionary.matches(value));
    type Row = (String, Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>, Option<String>, String);
    let row = stages::timed(
        stages::SQL,
        sqlx::query_as::<_, Row>(
            "select body, c1, c1v2, br_json, br_c1, br_c1v2, dcb_c1v2, dcb_dict, version
             from public.marketplace_list_snapshots where kind = $1 and key = $2",
        )
        .bind(&kind)
        .bind(&key)
        .fetch_optional(&pool),
    )
    .await;
    match row {
        Ok(Some((body, c1, c1v2, br_json, br_c1, br_c1v2, dcb_c1v2, dcb_dict, version))) => {
            stages::source("snapshot");
            // c1v2 only for clients that read template columns; a snapshot
            // built before format 2 falls back to c1.
            let has_v2 = c1v2.is_some();
            let (format, plain, compressed) = match (wanted.c1(), wanted.templates(), c1v2) {
                (true, true, Some(c1v2)) => ("c1v2", c1v2, br_c1v2),
                (true, _, _) => ("c1", c1, br_c1),
                _ => ("json", body.into_bytes(), br_json),
            };
            let dcb = list_wants_dcb(format, dict_query, dcb_ready, dcb_dict.as_deref(), &dictionary_id).then_some(dcb_c1v2).flatten();
            // dcb when this URL and the browser both name our dictionary, else
            // a brotli-11 copy served as-is (Cloudflare passes origin encodings
            // through; its own on-the-fly level is far lower).
            let (bytes, coding) = match (dcb, compressed) {
                (Some(dcb), _) => (dcb, Some("dcb")),
                (None, Some(br)) if brotli => (br, Some("br")),
                _ => (plain, None),
            };
            let tag = format!("\"{version}-{format}{}\"", coding.map(|c| format!("-{c}")).unwrap_or_default());
            // application/json, not the c1 media type: Cloudflare only
            // brotli-compresses known types. The payload marks itself c1.
            let cache = list_cache(&kind, coding, dict_query.is_some());
            let mut response = crate::suggest::cors(StatusCode::OK, Some(cache.to_owned()), Some("application/json; charset=utf-8"), bytes).into_response();
            let h = response.headers_mut();
            h.insert(axum::http::header::VARY, HeaderValue::from_static("Accept, Accept-Encoding, Available-Dictionary"));
            if format != "json" {
                h.insert("x-pokoin-format", HeaderValue::from_static(if format == "c1v2" { "c1v2" } else { "c1" }));
            }
            if let Some(coding) = coding {
                h.insert(axum::http::header::CONTENT_ENCODING, HeaderValue::from_static(coding));
            }
            // Where a c1v2 client fetches the shared dictionary (once).
            if wanted.templates() && has_v2 {
                if let Ok(v) = HeaderValue::from_str(&dictionary_id) {
                    h.insert("x-pokoin-dictionary", v);
                }
                h.insert(
                    axum::http::header::ACCESS_CONTROL_EXPOSE_HEADERS,
                    HeaderValue::from_static("x-pokoin-dictionary, x-pokoin-format"),
                );
            }
            if let Ok(v) = HeaderValue::from_str(&tag) {
                h.insert(axum::http::header::ETAG, v);
            }
            response
        }
        Ok(None) => missing(),
        // A game database the builder has not reached yet has no table.
        Err(error) if error.to_string().contains("marketplace_list_snapshots") => missing(),
        Err(error) => catalog_api::failure(&error),
    }
}

/// `dcb` only for a c1v2 `dict=<current id>` request whose `Available-Dictionary`
/// matches and whose snapshot was compressed with that same id.
fn list_wants_dcb(format: &str, dict_query: Option<&str>, dcb_ready: bool, row_dict: Option<&str>, current_id: &str) -> bool {
    format == "c1v2" && dict_query == Some(current_id) && dcb_ready && row_dict == Some(current_id)
}

/// Cloudflare Cache Rule expression (Free plan). Bypass `/api/marketplace-list`
/// when `dict` is set unless it is the current id, `Available-Dictionary` is
/// this dictionary's structured-field hash, and `Accept-Encoding` contains `dcb`.
/// A request with no `dict` argument does not match, so the plain `br` URL stays cached.
fn dcb_bypass_rule(id: &str, available_dictionary: &str) -> String {
    format!(
        "(http.request.uri.path eq \"/api/marketplace-list\" and http.request.uri.args[\"dict\"][0] ne \"\" and not (http.request.uri.args[\"dict\"][0] eq \"{id}\" and http.request.headers[\"available-dictionary\"][0] eq \"{available_dictionary}\" and lower(http.request.headers[\"accept-encoding\"][0]) contains \"dcb\"))"
    )
}

fn list_cache(kind: &str, coding: Option<&str>, dict_query: bool) -> &'static str {
    if coding == Some("dcb") {
        return LIST_CACHE;
    }
    // Any `dict=` value that did not earn dcb, including a stale id.
    if dict_query {
        return LIST_CACHE_DICT_FALLBACK;
    }
    if kind == "seller" {
        return SELLER_CACHE;
    }
    LIST_CACHE
}

/// A seller book older than this is not served: the builder refreshes every
/// book daily, so an older one means it stopped, and the page falls back to
/// `marketplace-seller-shop?book=1` (which rebuilds behind the request).
const SELLER_MAX_AGE: &str = "2 days";

/// `kind=seller&key=<handle>`: the stored seller book as stored, c1v2 only
/// (the form every stored book has), brotli 11 when the builder has made it.
/// One primary-key read: no profile lookup, no stamp query, no encoding.
async fn seller_list(state: &AppState, headers: &HeaderMap, uri: &Uri, key: &str, game: &str) -> Response {
    if !catalog_api::wanted(headers, uri).templates() {
        return catalog_api::response(StatusCode::BAD_REQUEST, json!({"error": "kind=seller is served as format=c1v2."}), "no-store");
    }
    // Seller books of every game live in the Pokémon marketplace database.
    let Some(pool) = catalog_api::game_pool(state, "pokemon").await else {
        return catalog_api::response(StatusCode::SERVICE_UNAVAILABLE, json!({"error": "Marketplace database unavailable."}), "no-store");
    };
    let row = stages::timed(
        stages::SQL,
        sqlx::query_as::<_, (Vec<u8>, Option<Vec<u8>>, Option<String>)>(&format!(
            "select body, br, version from public.marketplace_seller_books
              where game = $1 and username = $2 and built_at > now() - interval '{SELLER_MAX_AGE}'
              order by built_at desc limit 1"
        ))
        .bind(game)
        .bind(key)
        .fetch_optional(&pool),
    )
    .await;
    match row {
        Ok(Some((body, br, version))) => {
            stages::source("snapshot");
            let (bytes, coding) = match br {
                Some(br) if accepts_coding(headers, "br") => (br, Some("br")),
                _ => (body, None),
            };
            let mut response = crate::suggest::cors(StatusCode::OK, Some(SELLER_CACHE.to_owned()), Some("application/json; charset=utf-8"), bytes).into_response();
            let h = response.headers_mut();
            h.insert(axum::http::header::VARY, HeaderValue::from_static("Accept, Accept-Encoding"));
            h.insert("x-pokoin-format", HeaderValue::from_static("c1v2"));
            h.insert(axum::http::header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static("x-pokoin-format"));
            if let Some(coding) = coding {
                h.insert(axum::http::header::CONTENT_ENCODING, HeaderValue::from_static(coding));
            }
            // A book stored before migration 119 has no version: the
            // conditional layer hashes the body instead.
            if let Some(tag) = version.map(|v| format!("\"{v}-c1v2{}\"", coding.map(|c| format!("-{c}")).unwrap_or_default())) {
                if let Ok(v) = HeaderValue::from_str(&tag) {
                    h.insert(axum::http::header::ETAG, v);
                }
            }
            response
        }
        Ok(None) => missing(),
        // No table (116) or columns (119) yet on this database: not built.
        Err(error) if error.as_database_error().and_then(|e| e.code()).is_some_and(|c| c == "42P01" || c == "42703") => missing(),
        Err(error) => catalog_api::failure(&error),
    }
}

fn accepts_coding(headers: &HeaderMap, wanted: &str) -> bool {
    headers
        .get_all(axum::http::header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|entry| {
            let mut parts = entry.split(';');
            let coding = parts.next().unwrap_or("").trim();
            coding.eq_ignore_ascii_case(wanted)
                && !parts.any(|param| param.trim().replace(' ', "") == "q=0")
        })
}

/// `GET /api/c1-dictionary`: the raw RFC 9842 dictionary for c1v2
/// list snapshots. `Use-As-Dictionary` makes the browser keep it and offer it
/// (`Available-Dictionary`) on later `/api/marketplace-list` requests.
pub async fn dictionary() -> Response {
    let dictionary = &*DICTIONARY;
    let mut response = crate::suggest::cors(
        StatusCode::OK,
        Some(DICTIONARY_CACHE.to_owned()),
        Some("application/octet-stream"),
        dictionary.raw().to_vec(),
    )
    .into_response();
    let h = response.headers_mut();
    let rule = format!("match=\"/api/marketplace-list?*\", id=\"{}\"", dictionary.id());
    if let Ok(v) = HeaderValue::from_str(&rule) {
        h.insert("use-as-dictionary", v);
    }
    if let Ok(v) = HeaderValue::from_str(&format!("\"{}\"", dictionary.id())) {
        h.insert(axum::http::header::ETAG, v);
    }
    response
}

/// Brotli quality 11, 4 MiB window: the snapshot is built once and served
/// many times, so the slowest, smallest setting pays off.
fn brotli11(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() / 4 + 64);
    let params = brotli::enc::BrotliEncoderParams { quality: 11, lgwin: 22, ..Default::default() };
    if brotli::BrotliCompress(&mut &bytes[..], &mut out, &params).is_err() {
        out.clear();
    }
    out
}

/// A list that is not built answers the same for minutes (builders run every
/// 2 min to daily): a short public cache spares the origin a request on every
/// page load that asks for it (satellite name lists are never built).
fn missing() -> Response {
    catalog_api::response(StatusCode::NOT_FOUND, json!({"error": "List not built yet.", "missing": true}), "public, max-age=60, s-maxage=120")
}

use axum::response::IntoResponse;

// ---------------------------------------------------------------- builder

#[derive(Debug, Default)]
struct Options {
    kinds: Vec<String>,
    games: Vec<String>,
    key: Option<String>,
    /// Compute, but store nothing (timing a build against a read-only database).
    dry_run: bool,
    /// Rebuild seller books that are current.
    force: bool,
}

fn options(args: &[String]) -> Options {
    let mut o = Options::default();
    for arg in args {
        if let Some(v) = arg.strip_prefix("--kind=") {
            o.kinds.extend(v.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()));
        } else if let Some(v) = arg.strip_prefix("--game=") {
            o.games.extend(v.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()));
        } else if let Some(v) = arg.strip_prefix("--key=") {
            o.key = clean_key(Some(v));
        } else if arg == "--dry-run" {
            o.dry_run = true;
        } else if arg == "--force" {
            o.force = true;
        }
    }
    if o.kinds.is_empty() {
        o.kinds = vec![
            "median".into(),
            "set".into(),
            "artist".into(),
            "name".into(),
            "version".into(),
            "related".into(),
            "seller".into(),
            "home".into(),
        ];
    }
    o
}

fn configured_games() -> Vec<String> {
    let mut games = vec!["pokemon".to_owned()];
    for g in pokoin_api_common::game::INGEST_GAMES {
        if crate::catalog_api::game_db_url(g.id).is_some() {
            games.push(g.id.to_owned());
        }
    }
    games
}

/// In-process GET through the full API router (same body the SPA receives).
async fn get(app: &Router, game: &str, path: &str) -> anyhow::Result<Value> {
    let mut req = Request::builder()
        .method("GET")
        .uri(path)
        .header(pokoin_catalog_api::reads::artist_cards::LIST_BUILD_HEADER, "1");
    if game != "pokemon" {
        req = req.header("x-pokoin-game", game);
    }
    let response = app.clone().oneshot(req.body(Body::empty())?).await?;
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024 * 1024).await?;
    anyhow::ensure!(status == StatusCode::OK, "{path} answered {status}");
    Ok(serde_json::from_slice(&bytes)?)
}

/// Keys are `clean_key` slugs (`[a-z0-9._-]`): safe in a query without encoding.
fn enc(s: &str) -> &str {
    s
}

/// `pokoin-api job build-lists [--kind=median,set,artist,name,species,version,related,related-delta,seller,home] [--game=pokemon,magic] [--key=slug] [--dry-run] [--force]`
pub async fn build(app: Router, state: AppState, args: &[String]) -> anyhow::Result<()> {
    let o = options(args);
    let games = if o.games.is_empty() { configured_games() } else { o.games.clone() };
    for game in &games {
        // One unreachable game database is logged and skipped, never fatal.
        if let Err(error) = build_game(&app, &state, &o, game).await {
            tracing::error!(%game, error = %format!("{error:#}"), "build-lists game failed");
        }
        // Close this game's pool before the next game: every game database
        // lives on the one writer, shared with the API pods (max_connections).
        if game != "pokemon" {
            if let Some(url) = crate::catalog_api::game_db_url(game) {
                pokoin_db::close_satellite(&url).await;
            }
        }
    }
    Ok(())
}

async fn build_game(app: &Router, state: &AppState, o: &Options, game: &str) -> anyhow::Result<()> {
    {
        let Some(pool) = catalog_api::game_pool(state, game).await else {
            tracing::warn!(%game, "build-lists: no database");
            return Ok(());
        };
        // Every write below goes through this pool, so the job's URLs must be the
        // writer (k3s CronJobs, role pokoin_jobs), never the Pi standby. Tables:
        // migrations 112, 114 and 121 on every game database; no DDL here.
        if !o.dry_run && sqlx::query_scalar::<_, bool>("select pg_is_in_recovery()").fetch_one(&pool).await? {
            anyhow::bail!("build-lists writes: the {game} database URL is a read-only standby, not the writer");
        }
        // Every CardTrader game has a sold graph (Pokémon from the Oracle job, the
        // others from pokoin-cardtrader-sold); Cardmarket-only games keep the
        // Cardmarket trend that pokoin-cardmarket-catalog stores here.
        let cardtrader = game == "pokemon"
            || pokoin_api_common::game::ingest_game_config(game).is_some_and(|g| !g.cardmarket_only);
        if o.kinds.iter().any(|k| k == "median") && cardtrader {
            match build_medians(&pool).await {
                Ok(n) => tracing::info!(%game, medians = n, "build-lists medians"),
                Err(error) => kind_failed(game, "median", &error),
            }
        }
        // A satellite home is three SQL queries on a two-connection pool
        // (2.5–5.0 s on Magic, 1.16 s on Yu-Gi-Oh!); storing it turns every
        // `/api/marketplace-home-page` request into one indexed read.
        if o.kinds.iter().any(|k| k == "home") && game != "pokemon" {
            let quotes_pool = state.db.read().await.clone();
            match build_home(&pool, quotes_pool.as_ref().unwrap_or(&pool), game).await {
                Ok(n) => tracing::info!(%game, home = n, "build-lists home"),
                Err(error) => kind_failed(game, "home", &error),
            }
        }
        if o.kinds.iter().any(|k| k == "set") {
            // Stored set positions first (card desk arrows, set lists).
            match sqlx::query_scalar::<_, i32>("select public.marketplace_refresh_set_order()").fetch_one(&pool).await {
                Ok(moved) => tracing::info!(%game, moved, "build-lists set_order"),
                Err(error) => tracing::warn!(%game, %error, "build-lists set_order refresh failed"),
            }
            match build_sets(app, &pool, game, o.key.as_deref()).await {
                Ok(n) => tracing::info!(%game, sets = n, "build-lists sets"),
                Err(error) => kind_failed(game, "set", &error),
            }
        }
        if o.kinds.iter().any(|k| k == "name") && game == "pokemon" {
            match build_names(app, &pool, game).await {
                Ok(n) => tracing::info!(%game, names = n, "build-lists names"),
                Err(error) => kind_failed(game, "name", &error),
            }
        }
        if o.kinds.iter().any(|k| k == "species") && game == "pokemon" {
            let started = std::time::Instant::now();
            match build_species(&pool, game).await {
                Ok(n) => {
                    tracing::info!(%game, species = n, seconds = started.elapsed().as_secs_f64(), "build-lists species")
                }
                Err(error) => kind_failed(game, "species", &error),
            }
        }
        // Artist snapshots follow the route: a game without an artist catalog
        // answers an empty index, so there is nothing to store for it.
        if o.kinds.iter().any(|k| k == "artist") && pokoin_catalog_api::reads::artist_cards::has_artist_catalog(game) {
            match build_artists(app, &pool, game, o.key.as_deref()).await {
                Ok(n) => tracing::info!(%game, artists = n, "build-lists artists"),
                Err(error) => kind_failed(game, "artist", &error),
            }
        }
        if o.kinds.iter().any(|k| k == "version") && game == "pokemon" {
            match build_versions(app, &pool, game, o.key.as_deref()).await {
                Ok(n) => tracing::info!(%game, versions = n, "build-lists versions"),
                Err(error) => kind_failed(game, "version", &error),
            }
        }
        if o.kinds.iter().any(|k| k == "seller") {
            if let Err(error) = build_sellers(state, o, game).await {
                kind_failed(game, "seller", &error);
            }
        }
        for (kind, delta) in [("related", false), ("related-delta", true)] {
            if o.kinds.iter().any(|k| k == kind) && game == "pokemon" {
                let started = std::time::Instant::now();
                match build_related(&pool, delta, o.dry_run).await {
                    Ok((cards, written)) => {
                        tracing::info!(%game, cards, written, delta, dry_run = o.dry_run, seconds = started.elapsed().as_secs_f64(), "build-lists related")
                    }
                    Err(error) => kind_failed(game, kind, &error),
                }
            }
        }
    }
    Ok(())
}

/// One kind's build that could not read at all (review point B). The kinds run in
/// one job in a fixed order — name, then species, then artist — and the species
/// lists are not the artist lists' problem: an initial read that fails (a missing
/// column, a timeout) is logged with the kind's name, and the job carries on with
/// the kinds after it. `store_all` already skips a single list that fails, so
/// this was the only step that could stop the other kinds. The job's exit status
/// does not change either way: `build` has always swallowed a whole game's error,
/// so `job build-lists` exits 0 as it does today.
fn kind_failed(game: &str, kind: &str, error: &anyhow::Error) {
    tracing::error!(%game, kind, error = %format!("{error:#}"), "build-lists kind failed");
}

/// `kind=seller`: every shop book, from the commerce domain. Split out of
/// `build_game` so the step can fail like any other kind.
async fn build_sellers(state: &AppState, o: &Options, game: &str) -> anyhow::Result<()> {
    let Some(commerce) = state.commerce.read().await.clone() else {
        anyhow::bail!("seller books need the commerce domain (MARKETPLACE_DATABASE_URL)");
    };
    let started = std::time::Instant::now();
    use pokoin_commerce::handlers::seller_book;
    let directory = seller_book::FirestoreDirectory(&commerce);
    let built = seller_book::build_all(
        &commerce,
        &directory,
        game,
        brotli11,
        o.key.as_deref(),
        o.force,
        o.dry_run,
    )
    .await
    .map_err(|error| anyhow::anyhow!(error.message))?;
    tracing::info!(
        %game, sellers = built.sellers, built = built.built, skipped = built.skipped, failed = built.failed,
        removed = built.removed, dry_run = o.dry_run, seconds = started.elapsed().as_secs_f64(), "build-lists sellers"
    );
    Ok(())
}

async fn build_sets(app: &Router, pool: &PgPool, game: &str, only: Option<&str>) -> anyhow::Result<usize> {
    let slugs: Vec<String> = match only {
        Some(k) => vec![k.to_owned()],
        None => {
            let index = get(app, game, "/api/marketplace-expansion-page?limit=2000").await?;
            let expansions = index.get("expansions").and_then(Value::as_array).cloned().unwrap_or_default();
            // The set index itself: `?limit=n` is the first n of these rows.
            if !expansions.is_empty() {
                let page = Page { key: "all".into(), head: json!({ "game": game }), rows: expansions.iter().map(page_snapshot::text).collect(), c1: None };
                store_pages(pool, page_snapshot::SET_INDEX, &[page]).await?;
            }
            expansions.iter().filter_map(|r| r.get("slug").and_then(Value::as_str)).filter_map(|s| clean_key(Some(s))).collect()
        }
    };
    let jobs: Vec<_> = slugs.into_iter().map(|slug| {
        let app = app.clone();
        let game = game.to_owned();
        async move {
            let mut first: Option<Value> = None;
            let mut cards: Vec<Value> = Vec::new();
            let mut offset = 0;
            loop {
                let page = get(&app, &game, &format!(
                    "/api/marketplace-expansion-page?limit={SET_PAGE}&offset={offset}&productType=card&slug={}", enc(&slug)
                )).await?;
                let chunk = page.get("cards").and_then(Value::as_array).cloned().unwrap_or_default();
                let n = chunk.len();
                cards.extend(chunk);
                if first.is_none() {
                    first = Some(page);
                }
                if n < SET_PAGE || offset > 20_000 {
                    break;
                }
                offset += n;
            }
            let mut body = first.unwrap_or_else(|| json!({}));
            // The page snapshot keeps the route's own rows: no median fill, no
            // key sort, so `/api/marketplace-expansion-page` stays byte-identical.
            let page = body.get("expansion").filter(|e| e.is_object()).map(|expansion| Page {
                key: slug.clone(),
                head: json!({ "expansion": expansion, "total": body.get("total").cloned().unwrap_or(json!(0)) }),
                rows: cards.iter().map(page_snapshot::text).collect(),
                c1: None,
            });
            let total = cards.len();
            body["cards"] = Value::Array(cards);
            body["offset"] = json!(0);
            body["count"] = json!(total);
            body["total"] = json!(total);
            body["hasMore"] = json!(false);
            anyhow::Ok((slug, body, page))
        }
    }).collect();
    store_all(pool, "set", game, jobs, 4, None).await
}

async fn build_artists(app: &Router, pool: &PgPool, game: &str, only: Option<&str>) -> anyhow::Result<usize> {
    let slugs: Vec<String> = match only {
        Some(k) => vec![k.to_owned()],
        None => get(app, game, "/api/marketplace-artist-cards?summaries=1&limit=5000")
            .await?
            .get("artists")
            .and_then(Value::as_array)
            .map(|rows| rows.iter().filter_map(|r| r.get("slug").and_then(Value::as_str)).filter_map(|s| clean_key(Some(s))).collect())
            .unwrap_or_default(),
    };
    let jobs: Vec<_> = slugs
        .into_iter()
        .map(|slug| {
            let app = app.clone();
            let pool = pool.clone();
            let game = game.to_owned();
            async move {
                let mut body = get(
                    &app,
                    &game,
                    &format!(
                        "/api/marketplace-artist-cards?artistSlug={}&limit={ARTIST_LIMIT}&tiles=1",
                        enc(&slug)
                    ),
                )
                .await?;
                stamp_sold_medians(&pool, &mut body).await;
                anyhow::Ok((slug, body, None))
            }
        })
        .collect();
    store_all(pool, "artist", game, jobs, 2, Some(artist_page)).await
}

/// The sold median a tile with no ask shows ("Last sold"). The artist desk body
/// is raw tile rows — the route never runs the sold-trend overlay — so the
/// builder stamps it here, as every desk that stores tile rows does.
async fn stamp_sold_medians(pool: &PgPool, body: &mut Value) {
    let Some(cards) = body.get_mut("cards").and_then(Value::as_array_mut) else {
        return;
    };
    let blueprint_ids: Vec<i64> = cards.iter().filter_map(card_blueprint_id).collect();
    if blueprint_ids.is_empty() {
        return;
    }
    let Ok(trends) = sold_trends::read_sold_trends(pool, &blueprint_ids).await else {
        return;
    };
    if trends.is_empty() {
        return;
    }
    for card in cards.iter_mut() {
        let Some(bp) = card_blueprint_id(card) else {
            continue;
        };
        let Some(trend) = trends.get(&bp) else {
            continue;
        };
        if let (Some(eur), Some(obj)) = (
            sold_trends::median_sold_eur(trend.latest_median_pkn),
            card.as_object_mut(),
        ) {
            obj.insert("medianSoldEur".into(), json!(eur));
        }
    }
}

/// The blueprint (CardTrader) id a tile row is keyed by.
fn card_blueprint_id(card: &Value) -> Option<i64> {
    let raw = card
        .get("ct_id")
        .or_else(|| card.get("blueprint_id"))
        .filter(|value| !value.is_null())?;
    match raw {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .filter(|id| *id > 0)
}

/// `kind=name` key: hex of the trimmed, lowercased card name. Collision-free
/// (Nidoran♀ / Nidoran♂) and the SPA derives it with TextEncoder.
pub fn name_key(name: &str) -> String {
    hex::encode(name.trim().to_lowercase().as_bytes())
}

/// `namesEqual` (exact-name.js): trimmed, case-insensitive.
fn names_equal(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Every printing named exactly `name`: the versions desk's name lineup, the
/// rows `fetchExactNameCards` paged out of /api/marketplace-search-page.
async fn build_names(app: &Router, pool: &PgPool, game: &str) -> anyhow::Result<usize> {
    let names: Vec<String> = sqlx::query_scalar(
        "select distinct name from public.marketplace_search_candidates where coalesce(trim(name), '') <> ''",
    )
    .fetch_all(pool)
    .await?;
    let jobs: Vec<_> = names.into_iter().filter(|n| n.chars().count() <= 90).map(|name| {
        let app = app.clone();
        let game = game.to_owned();
        async move {
            let quoted = format!("\"{}\"", name.trim().replace('"', ""));
            let query: String = form_urlencoded_byte_serialize(&quoted);
            let mut cards: Vec<Value> = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for page in 0..8 {
                let data = get(&app, &game, &format!(
                    "/api/marketplace-search-page?query={query}&limit=96&offset={}&includeFacets=0&lang=en&search_language=en", page * 96
                )).await?;
                let rows = data.get("cards").and_then(Value::as_array).cloned().unwrap_or_default();
                let mut exact = 0;
                for row in rows {
                    let id = row.get("id").or_else(|| row.get("card_id")).map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())).unwrap_or_default();
                    if id.is_empty() || !names_equal(row.get("name").and_then(Value::as_str).unwrap_or(""), &name) || !seen.insert(id) {
                        continue;
                    }
                    exact += 1;
                    cards.push(row);
                }
                if data.get("hasMore").and_then(Value::as_bool) != Some(true) || exact == 0 {
                    break;
                }
            }
            anyhow::Ok((name_key(&name), json!({ "name": name.trim(), "cards": cards }), None))
        }
    }).collect();
    store_all(pool, "name", game, jobs, 6, None).await
}

/// `kind=species` key: the National Dex number, plain digits (a `clean_key` slug).
pub fn species_key(dex: i32) -> String {
    dex.to_string()
}

/// Every single of one National Dex number, one list per dex number: the species
/// hub (`SpeciesCards`). A `name` list cannot serve it — "All Giratina" is 25
/// cards by exact name and 86 by dex number, the gap being Giratina V / VSTAR /
/// EX / LV.X and the Lv. printings.
///
/// The catalogue's own dex column selects the rows (one grouped read), never a
/// paged `marketplace-search-page`: that route is asked by query text, so reaching
/// a species through it means filtering by card name — the exact rule that hides
/// the V / VSTAR / EX / LV.X printings here. `pokedex_num` is `not null default
/// 10000`, the sentinel for a trainer, energy or item, so only 1..=9999 is a
/// species. `product_type = 'card'` drops jumbos and sealed exactly as the
/// `name` lists do (a jumbo keeps `item_kind = 'single'`, so both hold).
///
/// Rows are hydrated like a `name` list's — `catalog_api::cards` then
/// `react_record`, the two steps `marketplace-search-page` applies to the ids it
/// ranks — so the SPA reads either body with the same row reader.
async fn build_species(pool: &PgPool, game: &str) -> anyhow::Result<usize> {
    let groups: Vec<(i32, Vec<i64>)> = sqlx::query_as(
        "select pokedex_num, array_agg(card_id order by expansion_sort, card_id)
         from public.marketplace_search_candidates
         where item_kind = 'single' and product_type = 'card'
           and pokedex_num between 1 and 9999
         group by pokedex_num",
    )
    .fetch_all(pool)
    .await?;
    let keys: Vec<String> = groups.iter().map(|(dex, _)| species_key(*dex)).collect();
    let jobs: Vec<_> = groups
        .into_iter()
        .map(|(dex, ids)| {
            let pool = pool.clone();
            let game = game.to_owned();
            async move {
                let rows = crate::catalog_api::cards(&pool, &ids, &game).await?;
                let cards: Vec<Value> = rows.iter().map(pokoin_catalog::react_record).collect();
                anyhow::Ok((
                    species_key(dex),
                    json!({ "dex": dex, "cards": cards }),
                    None,
                ))
            }
        })
        .collect();
    let written = store_all(pool, "species", game, jobs, 6, None).await?;
    // A species that lost its last qualifying single emits no group, and upserts
    // alone would keep serving that old list for ever (the route does not check
    // `built_at`). The read is the authority for this kind, so a key it did not
    // return is deleted — only ever after a read that found groups: a failed read
    // returns above, and an empty one deletes nothing rather than wiping every
    // hub, because an outage is not a catalogue with no Pokémon in it.
    if keys.is_empty() {
        return Ok(written);
    }
    let removed = sqlx::query(
        "delete from public.marketplace_list_snapshots
         where kind = 'species' and not (key = any($1::text[]))",
    )
    .bind(&keys)
    .execute(pool)
    .await?
    .rows_affected();
    if removed > 0 {
        tracing::info!(%game, removed, "build-lists species pruned");
    }
    Ok(written)
}

/// application/x-www-form-urlencoded value encoding (search queries carry
/// spaces, quotes, accents and symbols).
fn form_urlencoded_byte_serialize(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 3);
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// `GET /api/marketplace-daily-medians?ids=1,2,3` — the stored display median
/// per card (`marketplace_card_daily_median`), one read for a whole page.
pub async fn daily_medians(State(state): State<AppState>, headers: HeaderMap, uri: Uri) -> Response {
    let q = pokoin_api_common::http::Query::from_uri(&uri);
    let ids: Vec<i64> = q.first("ids").unwrap_or("").split(',').filter_map(|s| s.trim().parse::<i64>().ok()).filter(|n| *n > 0).take(500).collect();
    if ids.is_empty() {
        return catalog_api::response(StatusCode::OK, json!({"medians": {}}), "public, max-age=300, s-maxage=3600");
    }
    let game = median_pool_game(&headers, q.first("game"));
    let Some(pool) = catalog_api::game_pool(&state, &game).await else {
        return catalog_api::response(StatusCode::SERVICE_UNAVAILABLE, json!({"error": "Marketplace database unavailable."}), "no-store");
    };
    let rows = sqlx::query_as::<_, (i64, f64)>(
        "select card_id, last_median_pkn::float8 from public.marketplace_card_daily_median where card_id = any($1)",
    )
    .bind(&ids)
    .fetch_all(&pool)
    .await;
    match rows {
        Ok(rows) => {
            let medians: serde_json::Map<String, Value> = rows.into_iter().filter(|r| r.1 > 0.0).map(|(id, pkn)| (id.to_string(), json!(pkn))).collect();
            catalog_api::response(StatusCode::OK, json!({ "medians": medians }), "public, max-age=300, s-maxage=3600")
        }
        Err(error) if error.to_string().contains("marketplace_card_daily_median") => {
            catalog_api::response(StatusCode::OK, json!({"medians": {}}), "public, max-age=60")
        }
        Err(error) => catalog_api::failure(&error),
    }
}

/// Run builders with bounded concurrency; fill price gaps from the daily median
/// and upsert. One failing list is logged and skipped, never fatal.
///
/// A job may bring its own page snapshot (set desks); `page_of` derives one
/// from the stored list body instead (artist desks serve exactly that body).
async fn store_all<F>(pool: &PgPool, kind: &str, game: &str, jobs: Vec<F>, width: usize, page_of: Option<fn(&str, &Value) -> Option<Page>>) -> anyhow::Result<usize>
where
    F: std::future::Future<Output = anyhow::Result<(String, Value, Option<Page>)>> + Send + 'static,
{
    let mut pages: Vec<Page> = Vec::new();
    let gate = Arc::new(Semaphore::new(width));
    let mut set = JoinSet::new();
    for job in jobs {
        let gate = gate.clone();
        set.spawn(async move {
            let _permit = gate.acquire_owned().await?;
            job.await
        });
    }
    let mut stored = 0;
    while let Some(done) = set.join_next().await {
        match done {
            Ok(Ok((key, mut body, page))) => {
                if game == "pokemon" {
                    fill_medians(pool, &mut body).await;
                }
                pages.extend(page.or_else(|| page_of.and_then(|f| f(&key, &canonical_rows(&body)))));
                if pages.len() >= 100 {
                    if let Err(error) = store_pages(pool, kind, &std::mem::take(&mut pages)).await {
                        tracing::error!(%kind, %error, "build-lists page store failed");
                    }
                }
                match upsert(pool, kind, &key, &body).await {
                    Ok(()) => stored += 1,
                    Err(error) => tracing::error!(%kind, %key, %error, "build-lists store failed"),
                }
            }
            Ok(Err(error)) => tracing::warn!(%kind, %game, error = %format!("{error:#}"), "build-lists skipped a list"),
            Err(error) => tracing::error!(%kind, %error, "build-lists task failed"),
        }
    }
    if let Err(error) = store_pages(pool, kind, &pages).await {
        tracing::error!(%kind, %error, "build-lists page store failed");
    }
    Ok(stored)
}

/// One `marketplace_page_snapshots` row to store.
#[derive(Debug, Clone)]
pub(crate) struct Page {
    pub key: String,
    pub head: Value,
    pub rows: Vec<String>,
    pub c1: Option<Vec<u8>>,
}

impl Page {
    fn version(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(page_snapshot::text(&self.head).as_bytes());
        for row in &self.rows {
            hash.update(b"\n");
            hash.update(row.as_bytes());
        }
        hex::encode(&hash.finalize()[..8])
    }
}

/// The artist desk page: the stored list body (`/api/marketplace-list`), which
/// is what `/api/marketplace-artist-cards?tiles=1` has answered since #304.
fn artist_page(key: &str, body: &Value) -> Option<Page> {
    let cards = body.get("cards").and_then(Value::as_array).filter(|c| !c.is_empty())?;
    Some(Page {
        key: key.to_owned(),
        head: json!({ "artist": body.get("artist").cloned().unwrap_or(Value::Null), "profile": body.get("profile").cloned().unwrap_or(Value::Null) }),
        rows: cards.iter().map(page_snapshot::text).collect(),
        c1: None,
    })
}

/// Store page snapshots in batches. An unchanged page (same content hash) only
/// has `checked_at` touched, so a rebuild writes almost no WAL for the replica.
/// Returns how many pages were rewritten.
pub(crate) async fn store_pages(pool: &PgPool, kind: &str, pages: &[Page]) -> anyhow::Result<usize> {
    // One statement cannot upsert a key twice (two spellings of one artist slug).
    let mut last: std::collections::HashMap<&str, &Page> = std::collections::HashMap::new();
    for page in pages {
        last.insert(page.key.as_str(), page);
    }
    let pages: Vec<&Page> = last.into_values().collect();
    let mut written = 0;
    for chunk in pages.chunks(200) {
        let keys: Vec<&str> = chunk.iter().map(|p| p.key.as_str()).collect();
        let versions: Vec<String> = chunk.iter().map(|p| p.version()).collect();
        let fresh: std::collections::HashSet<String> = sqlx::query_scalar::<_, String>(
            "update public.marketplace_page_snapshots s set checked_at = now()
             from unnest($2::text[], $3::text[]) as u(key, version)
             where s.kind = $1 and s.key = u.key and s.version = u.version
             returning s.key",
        )
        .bind(kind)
        .bind(&keys)
        .bind(&versions)
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect();
        let todo: Vec<(&Page, &String)> = chunk.iter().copied().zip(&versions).filter(|(p, _)| !fresh.contains(&p.key)).collect();
        if todo.is_empty() {
            continue;
        }
        let keys: Vec<&str> = todo.iter().map(|(p, _)| p.key.as_str()).collect();
        let heads: Vec<String> = todo.iter().map(|(p, _)| page_snapshot::text(&p.head)).collect();
        // Each row travels as a JSON string, so Postgres stores its exact bytes.
        let rows: Vec<String> = todo.iter().map(|(p, _)| serde_json::to_string(&p.rows).unwrap_or_else(|_| "[]".into())).collect();
        let c1: Vec<Option<&[u8]>> = todo.iter().map(|(p, _)| p.c1.as_deref()).collect();
        let versions: Vec<&str> = todo.iter().map(|(_, v)| v.as_str()).collect();
        sqlx::query(
            "insert into public.marketplace_page_snapshots (kind, key, head, rows, c1, version, built_at, checked_at)
             select $1, u.key, u.head,
               array(select e from jsonb_array_elements_text(u.rows::jsonb) with ordinality as t(e, ord) order by ord),
               u.c1, u.version, now(), now()
             from unnest($2::text[], $3::text[], $4::text[], $5::bytea[], $6::text[]) as u(key, head, rows, c1, version)
             on conflict (kind, key) do update set head = excluded.head, rows = excluded.rows, c1 = excluded.c1,
               version = excluded.version, built_at = now(), checked_at = now()",
        )
        .bind(kind)
        .bind(&keys)
        .bind(&heads)
        .bind(&rows)
        .bind(&c1)
        .bind(&versions)
        .execute(pool)
        .await?;
        written += todo.len();
    }
    Ok(written)
}

/// Snapshots of a kind the builder has not confirmed for a week are gone from
/// the catalogue (a renamed set, a merged version set).
async fn prune_pages(pool: &PgPool, kind: &str) {
    let _ = sqlx::query("delete from public.marketplace_page_snapshots where kind = $1 and checked_at < now() - interval '7 days'")
        .bind(kind)
        .execute(pool)
        .await;
}

/// The satellite home (`kind=home`, key `default`): the whole card window as
/// `rows`, the rail ids as `head`. One key per game database.
fn home_snapshot_page(game: &str, snapshot: &Value) -> Option<Page> {
    let cards = snapshot
        .get("cards")
        .and_then(Value::as_array)
        .filter(|c| !c.is_empty())?;
    let sections = snapshot.get("sections")?.as_object()?;
    Some(Page {
        key: "default".into(),
        head: json!({ "game": game, "sections": Value::Object(sections.clone()) }),
        rows: cards.iter().map(page_snapshot::text).collect(),
        c1: None,
    })
}

/// The prebuilt home a satellite answers from: the live build the route would
/// run, stored so `/api/marketplace-home-page` reads it back in one statement.
async fn build_home(pool: &PgPool, quotes_pool: &PgPool, game: &str) -> anyhow::Result<usize> {
    let snapshot =
        home_page::build_home_snapshot_for_storage(pool, quotes_pool, game, HOME_LIMIT).await?;
    let Some(page) = home_snapshot_page(game, &snapshot) else {
        return Ok(0);
    };
    store_pages(pool, page_snapshot::HOME, &[page]).await
}

/// One page per CLIP version set: the printings `/api/marketplace-version-set`
/// answers for any member card.
async fn build_versions(app: &Router, pool: &PgPool, game: &str, only: Option<&str>) -> anyhow::Result<usize> {
    let members: Vec<(String, i64)> = sqlx::query_as(
        "select c.version, min(c.card_id)
         from public.marketplace_search_candidates c
         join public.pokoin_version_sets s on s.version = c.version
         where c.item_kind = 'single' and c.product_type = 'card' and ($1::text is null or lower(c.version) = $1)
         group by c.version",
    )
    .bind(only)
    .fetch_all(pool)
    .await?;
    let gate = Arc::new(Semaphore::new(6));
    let mut set = JoinSet::new();
    for (version, card_id) in members {
        let (app, game, gate) = (app.clone(), game.to_owned(), gate.clone());
        set.spawn(async move {
            let _permit = gate.acquire_owned().await?;
            let body = get(&app, &game, &format!("/api/marketplace-version-set?cardId={card_id}")).await?;
            let printings = body.get("printings").and_then(Value::as_array).cloned().unwrap_or_default();
            anyhow::ensure!(body.get("version").and_then(Value::as_str) == Some(version.as_str()), "version set {version} answered another key");
            anyhow::Ok(Page {
                key: version,
                head: json!({ "version": body["version"], "versionCount": body["versionCount"] }),
                rows: printings.iter().map(page_snapshot::text).collect(),
                c1: None,
            })
        });
    }
    let mut pages = Vec::new();
    let mut stored = 0;
    while let Some(done) = set.join_next().await {
        match done {
            Ok(Ok(page)) => pages.push(page),
            Ok(Err(error)) => tracing::warn!(%game, error = %format!("{error:#}"), "build-lists skipped a version set"),
            Err(error) => tracing::error!(%error, "build-lists version task failed"),
        }
        if pages.len() >= 200 {
            store_pages(pool, page_snapshot::VERSION, &std::mem::take(&mut pages)).await?;
            stored += 200;
        }
    }
    stored += pages.len();
    store_pages(pool, page_snapshot::VERSION, &pages).await?;
    if only.is_none() {
        prune_pages(pool, page_snapshot::VERSION).await;
    }
    Ok(stored)
}

/// The related-cards index (see `related.rs`). Returns (cards scored, pages
/// rewritten). A delta build scores everything too (it is seconds of CPU) but
/// builds tile rows and writes only for the cards a change can have touched.
async fn build_related(pool: &PgPool, delta: bool, dry_run: bool) -> anyhow::Result<(usize, usize)> {
    let cards = related::load_cards(pool).await?;
    let lists = related::neighbours(&cards);
    let targets: Vec<usize> = if delta {
        let since: Option<String> = sqlx::query_scalar(
            "select (max(checked_at) - interval '10 minutes')::text from public.marketplace_page_snapshots where kind = $1",
        )
        .bind(page_snapshot::RELATED)
        .fetch_one(pool)
        .await?;
        let Some(since) = since else {
            anyhow::bail!("related-delta needs a full build first (run --kind=related)");
        };
        let stored: std::collections::HashSet<i64> = sqlx::query_scalar::<_, String>(
            "select key from public.marketplace_page_snapshots where kind = $1",
        )
        .bind(page_snapshot::RELATED)
        .fetch_all(pool)
        .await?
        .into_iter()
        .filter_map(|k| k.parse().ok())
        .collect();
        let changed = related::changed_since(pool, &since).await?;
        related::affected(&cards, &lists, &changed, &stored)
    } else {
        (0..cards.len()).collect()
    };
    let language: std::collections::HashMap<i64, &str> = cards.iter().map(|c| (c.id, c.language.as_str())).collect();
    let mut written = 0;
    for chunk in targets.chunks(2_000) {
        let mut needed: Vec<i64> = chunk.iter().flat_map(|&i| lists[i].iter().map(|&j| cards[j as usize].id)).collect();
        needed.sort_unstable();
        needed.dedup();
        let tiles = related::tile_rows(pool, &needed, &language).await?;
        let pages: Vec<Page> = chunk
            .iter()
            .map(|&i| {
                let key = cards[i].id.to_string();
                let rows: Vec<String> = lists[i].iter().filter_map(|&j| tiles.get(&cards[j as usize].id).cloned()).collect();
                let c1 = related::related_c1(&key, &rows);
                Page { key, head: json!({}), rows, c1: Some(c1) }
            })
            .collect();
        if !dry_run {
            written += store_pages(pool, page_snapshot::RELATED, &pages).await?;
        }
    }
    if !delta && !dry_run {
        prune_pages(pool, page_snapshot::RELATED).await;
    }
    Ok((cards.len(), written))
}

fn tile_price_missing(card: &Value) -> bool {
    !["price", "lowest_price_pkn"].iter().any(|k| card.get(*k).and_then(Value::as_f64).is_some_and(|n| n > 0.0))
}

/// `applyLastMedianPrices`: cards without a tile price show the daily median.
pub(crate) async fn fill_medians(pool: &PgPool, body: &mut Value) {
    let Some(cards) = body.get_mut("cards").and_then(Value::as_array_mut) else { return };
    let ids: Vec<i64> = cards
        .iter()
        .filter(|c| tile_price_missing(c))
        .filter_map(|c| c.get("id").or_else(|| c.get("card_id")).and_then(|v| v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_i64())))
        .collect();
    if ids.is_empty() {
        return;
    }
    let Ok(rows) = sqlx::query_as::<_, (i64, f64)>(
        "select card_id, last_median_pkn::float8 from public.marketplace_card_daily_median where card_id = any($1)",
    )
    .bind(&ids)
    .fetch_all(pool)
    .await
    else {
        return;
    };
    let medians: std::collections::HashMap<String, f64> = rows.into_iter().map(|(id, pkn)| (id.to_string(), pkn)).collect();
    for card in cards.iter_mut().filter(|c| tile_price_missing(c)) {
        let id = card.get("id").or_else(|| card.get("card_id")).map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())).unwrap_or_default();
        if let Some(pkn) = medians.get(&id).copied().filter(|n| *n > 0.0) {
            card["price"] = json!(pkn);
            card["lowest_price_pkn"] = json!(pkn);
            card["lastMedianPkn"] = json!(pkn);
        }
    }
}

/// One key order for every card. c1 only builds a column table when each row's
/// keys are a subsequence of one order, and overlays (emoji, cheapest price)
/// insert keys at different positions; readers never depend on key order.
pub(crate) fn canonical_rows(body: &Value) -> Value {
    let mut body = body.clone();
    if let Some(cards) = body.get_mut("cards").and_then(Value::as_array_mut) {
        for card in cards.iter_mut() {
            if let Value::Object(map) = card {
                let mut entries: Vec<(String, Value)> = std::mem::take(map).into_iter().collect();
                entries.sort_by(|a, b| a.0.cmp(&b.0));
                map.extend(entries);
            }
        }
    }
    body
}

async fn upsert(pool: &PgPool, kind: &str, key: &str, body: &Value) -> anyhow::Result<()> {
    let body = &canonical_rows(body);
    let text = serde_json::to_string(body)?;
    let version = hex::encode(&Sha256::digest(text.as_bytes())[..8]);
    // Unchanged and already carrying every representation: nothing to redo
    // (brotli 11 is the expensive part of a build).
    let current: Option<(String, bool)> = sqlx::query_as(
        "select version, c1v2 is not null and br_c1v2 is not null and br_c1 is not null and br_json is not null
                and dcb_c1v2 is not null and dcb_dict is not distinct from $3
         from public.marketplace_list_snapshots where kind = $1 and key = $2",
    )
    .bind(kind)
    .bind(key)
    .bind(DICTIONARY.id())
    .fetch_optional(pool)
    .await?;
    if current.as_ref().is_some_and(|(v, complete)| *v == version && *complete) {
        return Ok(());
    }
    let c1 = compact::encode::encode_to_vec(body);
    let c1v2 = compact::encode::encode_to_vec_with(body, compact::encode::EncodeOptions { templates: true });
    let (br_json, br_c1, br_c1v2) = (brotli11(text.as_bytes()), brotli11(&c1), brotli11(&c1v2));
    let dictionary = &*DICTIONARY;
    let dcb_c1v2 = dictionary.compress(&c1v2, 11);
    let dcb_dict = dcb_c1v2.as_ref().map(|_| dictionary.id());
    let count = body.get("cards").and_then(Value::as_array).map_or(0, Vec::len) as i32;
    sqlx::query(
        "insert into public.marketplace_list_snapshots
           (kind, key, body, c1, c1v2, br_json, br_c1, br_c1v2, dcb_c1v2, dcb_dict, card_count, version, built_at)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now())
         on conflict (kind, key) do update set body = excluded.body, c1 = excluded.c1,
           c1v2 = excluded.c1v2, br_json = excluded.br_json, br_c1 = excluded.br_c1,
           br_c1v2 = excluded.br_c1v2, dcb_c1v2 = excluded.dcb_c1v2, dcb_dict = excluded.dcb_dict,
           card_count = excluded.card_count, version = excluded.version, built_at = now()",
    )
    .bind(kind)
    .bind(key)
    .bind(text)
    .bind(c1)
    .bind(c1v2)
    .bind(nonempty(br_json))
    .bind(nonempty(br_c1))
    .bind(nonempty(br_c1v2))
    .bind(dcb_c1v2)
    .bind(dcb_dict)
    .bind(count)
    .bind(version)
    .execute(pool)
    .await?;
    Ok(())
}

fn nonempty(bytes: Vec<u8>) -> Option<Vec<u8>> {
    (!bytes.is_empty()).then_some(bytes)
}

/// One display median per sold card: the last day of the card-sales series.
async fn build_medians(pool: &PgPool) -> anyhow::Result<usize> {
    use pokoin_catalog_api::sales::core::{read_oracle_card_sales_series, SoldSlice};
    // A game database without migration 131 has no sold graph yet.
    let has_sales: bool = sqlx::query_scalar("select to_regclass('public.cardtrader_sold_daily') is not null")
        .fetch_one(pool)
        .await?;
    if !has_sales {
        return Ok(0);
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "select distinct c.card_id from public.marketplace_search_candidates c
         where c.ct_id in (select distinct blueprint_id from public.cardtrader_sold_daily)",
    )
    .fetch_all(pool)
    .await?;
    let gate = Arc::new(Semaphore::new(8));
    let mut set = JoinSet::new();
    for id in ids {
        let pool = pool.clone();
        let gate = gate.clone();
        set.spawn(async move {
            let _permit = gate.acquire_owned().await.ok()?;
            let series = read_oracle_card_sales_series(&pool, id, &SoldSlice::default()).await.ok()?;
            let pkn = series.get("lastMedianPkn").and_then(Value::as_f64).filter(|n| *n > 0.0)?;
            let day = series.get("lastDay").and_then(Value::as_str).map(str::to_owned);
            Some((id, pkn, day))
        });
    }
    let mut rows = Vec::new();
    while let Some(done) = set.join_next().await {
        if let Ok(Some(row)) = done {
            rows.push(row);
        }
    }
    for chunk in rows.chunks(1000) {
        let ids: Vec<i64> = chunk.iter().map(|r| r.0).collect();
        let pkns: Vec<f64> = chunk.iter().map(|r| r.1).collect();
        let days: Vec<Option<String>> = chunk.iter().map(|r| r.2.clone()).collect();
        sqlx::query(
            "insert into public.marketplace_card_daily_median (card_id, last_median_pkn, last_day, refreshed_at)
             select id, pkn, day::date, now() from unnest($1::bigint[], $2::float8[], $3::text[]) as t(id, pkn, day)
             on conflict (card_id) do update set last_median_pkn = excluded.last_median_pkn,
               last_day = excluded.last_day, refreshed_at = now()",
        )
        .bind(&ids)
        .bind(&pkns)
        .bind(&days)
        .execute(pool)
        .await?;
    }
    Ok(rows.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_lists_stores_the_satellite_home_by_default() {
        let o = options(&[]);
        assert!(o.kinds.iter().any(|kind| kind == "home"));
        // An explicit `--kind=home` builds nothing else.
        let o = options(&["--kind=home".to_string()]);
        assert_eq!(o.kinds, vec!["home".to_string()]);
    }

    #[test]
    fn the_home_page_stores_every_card_and_the_rail_ids() {
        let snapshot = json!({
            "cards": [{ "id": "1" }, { "id": "2" }],
            "sections": { "bestSellerIds": ["1", "2"] },
            "source": "snapshot",
        });
        let page = home_snapshot_page("magic", &snapshot).expect("a built home is stored");
        assert_eq!(page.key, "default");
        assert_eq!(page.head["game"], json!("magic"));
        assert_eq!(page.head["sections"]["bestSellerIds"], json!(["1", "2"]));
        assert_eq!(page.rows.len(), 2);
        assert_eq!(
            serde_json::from_str::<Value>(&page.rows[0]).ok(),
            Some(json!({ "id": "1" }))
        );
    }

    #[test]
    fn a_home_build_that_produced_nothing_is_not_stored() {
        assert!(home_snapshot_page("magic", &json!({ "cards": [], "sections": {} })).is_none());
        assert!(home_snapshot_page("magic", &json!({ "sections": {} })).is_none());
        assert!(home_snapshot_page("magic", &json!({ "cards": [{ "id": "1" }] })).is_none());
    }

    #[test]
    fn a_tile_row_is_keyed_by_its_blueprint_id() {
        assert_eq!(card_blueprint_id(&json!({ "blueprint_id": 42 })), Some(42));
        assert_eq!(card_blueprint_id(&json!({ "ct_id": "42" })), Some(42));
        assert_eq!(card_blueprint_id(&json!({ "ct_id": 0 })), None);
        assert_eq!(card_blueprint_id(&json!({})), None);
    }
}
