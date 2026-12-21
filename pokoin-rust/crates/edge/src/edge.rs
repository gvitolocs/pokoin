//! Public origin of api.pokoin.com / api2.pokoin.com — port of the retired Node `pokoin-api-edge.js`.
//!
//! API paths go to the in-process API router, everything else to the in-process
//! disk CDN (`/card-images/*` is stripped like the old Oracle api2 Caddy site).
//! Public GETs are micro-cached for the API's own s-maxage and coalesced, so a
//! hot or expiring URL is built once, not once per visitor. The Node edge's
//! k3s overflow, rust-routes.json split and shadow comparison are gone: there
//! is one native origin now.

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{Duration, Instant},
};

use axum::{
    body::{to_bytes, Body, Bytes},
    extract::{Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri},
    response::Response,
    Router,
};
use regex::Regex;
use tokio::sync::watch;
use tower::ServiceExt;

#[derive(Clone, Debug)]
pub struct EdgeConfig {
    pub seo_dir: PathBuf,
    pub cache_max_bytes: usize,
    pub cache_max_ttl: u64,
    /// Longest a coalesced fetch may run, and a follower may wait for it,
    /// before both answer `504`. Below Cloudflare's 100 s origin timeout.
    pub flight_timeout: Duration,
    /// How long past its stale window the cache will still answer a failing
    /// origin with its last good copy. [`STALE_IF_ERROR`]; a field, not a use of
    /// the constant, so a test can watch the window close.
    pub stale_if_error: Duration,
}

impl EdgeConfig {
    /// `POKOIN_SEO_DIR` (/srv/pokoin/seo), `POKOIN_API_CACHE_MB` (64), `POKOIN_API_CACHE_MAX_TTL` (300),
    /// `POKOIN_API_FLIGHT_TIMEOUT_SECS` (60).
    pub fn from_env() -> Self {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Self {
            seo_dir: PathBuf::from(
                env("POKOIN_SEO_DIR").unwrap_or_else(|| "/srv/pokoin/seo".into()),
            ),
            cache_max_bytes: env("POKOIN_API_CACHE_MB")
                .and_then(|v| v.parse::<f64>().ok())
                .map(|mb| (mb * 1024.0 * 1024.0) as usize)
                .unwrap_or(64 * 1024 * 1024),
            cache_max_ttl: env("POKOIN_API_CACHE_MAX_TTL")
                .and_then(|v| v.parse().ok())
                .unwrap_or(300),
            flight_timeout: Duration::from_secs(
                env("POKOIN_API_FLIGHT_TIMEOUT_SECS")
                    .and_then(|v| v.parse().ok())
                    .filter(|s| *s > 0)
                    .unwrap_or(60),
            ),
            stale_if_error: STALE_IF_ERROR,
        }
    }
}

const CACHE_MAX_ENTRY: usize = 2 * 1024 * 1024;
const UNCACHEABLE_MS: u64 = 5 * 60 * 1000;
/// How long past its own stale window a cached entry may still answer, when the
/// origin is answering an error rather than being slow. The same ten minutes the
/// longest `stale-while-revalidate` buys (`cache_policy`'s 600 s cap): a copy the
/// shared caches were already allowed to serve while revalidating is good enough
/// to serve once revalidating has failed.
const STALE_IF_ERROR: Duration = Duration::from_secs(600);
/// The catalogue read routes a stale copy may answer when the origin fails.
/// Every other path passes its error through even when this cache holds a copy
/// of it: outside the catalogue reads there is no last-good answer whose being
/// a little stale beats knowing the request failed.
///
/// An entry without a trailing `/` is one exact pathname, not a prefix —
/// `/api/marketplace-list` is the prebuilt-list BFF, while
/// `/api/marketplace-listings` is a seller's own route and must not inherit the
/// catalogue's copy. `/api/marketplace-home/` is a prefix: the homepage rails
/// (`new-cards`, `best-sellers`, `spotlight`), one entry each.
const STALE_ERROR_PATHS: [&str; 12] = [
    "/api/marketplace-card-page",
    "/api/marketplace-card-tiles",
    "/api/marketplace-search-page",
    "/api/marketplace-list",
    "/api/marketplace-suggest",
    "/api/marketplace-version-set",
    "/api/marketplace-expansion-page",
    "/api/marketplace-card-url",
    "/api/marketplace-card-versions",
    "/api/marketplace-card-sales",
    "/api/marketplace-rails",
    "/api/marketplace-home/",
];

/// Whether `pathname` is one of [`STALE_ERROR_PATHS`]. A personal request never
/// gets this far: `cache_key` refuses `Authorization` and `Cookie`, so those are
/// forwarded and their error stays their own.
fn is_stale_error_path(pathname: &str) -> bool {
    STALE_ERROR_PATHS.iter().any(|route| {
        if route.ends_with('/') {
            pathname.starts_with(route)
        } else {
            pathname == *route
        }
    })
}
/// The four statuses the origin is failing rather than refusing: a server error
/// a last good copy is worth answering. `is_server_error` would take 501 and 505
/// as well, and those say the request itself was not something the origin does —
/// a copy of a page is the wrong answer to that, so they pass through.
fn answers_error(status: StatusCode) -> bool {
    matches!(status.as_u16(), 500 | 502 | 503 | 504)
}

/// The game this request resolves to, from the same resolver the catalogue page
/// routes use (`support::resolve_game` in `catalog_api::pages`, which is this
/// function over the `game` and `marketplaceGame` query parameters): query, then
/// `x-pokoin-game`/`x-marketplace-game`, then the host candidates.
fn request_game(req: &Request) -> String {
    let query = pokoin_api_common::http::Query::from_uri(req.uri());
    let game = query.first("game").filter(|value| !value.is_empty());
    let marketplace = query
        .first("marketplaceGame")
        .filter(|value| !value.is_empty());
    pokoin_api_common::game::parse_game_from_request(
        &pokoin_api_common::http::header_pairs(req.headers()),
        game,
        marketplace,
    )
}

const HOP_HEADERS: [&str; 5] = [
    "connection",
    "keep-alive",
    "transfer-encoding",
    "content-length",
    "date",
];
const SITEMAP_FILES: [&str; 4] = [
    "sitemap.xml",
    "sitemap-hubs.xml",
    "sitemap-pokemon.xml",
    "sitemap-sets.xml",
];
const ORIGIN_LABEL: &str = "rust";

/// `rewritePath(pathname)`.
pub fn rewrite_path(pathname: &str) -> String {
    if pathname == "/card-images" || pathname.starts_with("/card-images/") {
        let stripped = &pathname["/card-images".len()..];
        if stripped.is_empty() {
            return "/".into();
        }
        return if stripped.starts_with('/') {
            stripped.to_owned()
        } else {
            format!("/{stripped}")
        };
    }
    pathname.to_owned()
}

/// `isApiPath(pathname)`.
pub fn is_api_path(pathname: &str) -> bool {
    matches!(
        pathname,
        "/" | "/marketplace"
            | "/healthz"
            | "/livez"
            | "/readyz"
            | "/k8s/readyz"
            | "/api"
            | "/api/healthz"
            | "/api/livez"
            | "/api/readyz"
            | "/api/k8s/readyz"
    ) || (pathname.starts_with("/api/") && pathname != "/api/health")
}

fn sitemap_file(pathname: &str) -> Option<&'static str> {
    let name = pathname.strip_prefix('/').unwrap_or(pathname);
    SITEMAP_FILES.iter().copied().find(|f| *f == name)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CachePolicy {
    pub ttl: u64,
    pub swr: u64,
}

fn cc_num(cc: &str, name: &str) -> Option<u64> {
    static RES: OnceLock<HashMap<&'static str, Regex>> = OnceLock::new();
    let map = RES.get_or_init(|| {
        ["s-maxage", "max-age", "stale-while-revalidate"]
            .into_iter()
            .map(|n| {
                (
                    n,
                    Regex::new(&format!(r"\b{}=(\d+)", regex::escape(n))).expect("valid regex"),
                )
            })
            .collect()
    });
    map.get(name)?.captures(cc)?.get(1)?.as_str().parse().ok()
}

fn word(cc: &str, words: &[&str]) -> bool {
    static R: OnceLock<Regex> = OnceLock::new();
    let re = R.get_or_init(|| Regex::new(r"[a-z\-]+").expect("valid regex"));
    re.find_iter(cc).any(|m| words.contains(&m.as_str()))
}

/// `cachePolicy(status, headers, maxTtl)`.
pub fn cache_policy(status: StatusCode, headers: &HeaderMap, max_ttl: u64) -> Option<CachePolicy> {
    if status != StatusCode::OK || headers.contains_key(header::SET_COOKIE) {
        return None;
    }
    let cc = headers
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !word(&cc, &["public"]) || word(&cc, &["private", "no-store", "no-cache"]) {
        return None;
    }
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if ct.contains("text/event-stream") {
        return None;
    }
    let ttl = cc_num(&cc, "s-maxage").or_else(|| cc_num(&cc, "max-age"))?;
    if ttl == 0 {
        return None;
    }
    Some(CachePolicy {
        ttl: ttl.min(max_ttl),
        swr: cc_num(&cc, "stale-while-revalidate").unwrap_or(0).min(600),
    })
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
}

/// The longest a homepage rail lives in this cache, whatever its handler asked
/// for: the publisher rewrites the rails every few minutes and nothing else
/// notices a publish until this entry is gone.
const RAIL_MAX_TTL: u64 = 15;

/// The rail URLs the homepage paints, one per rail: the three dedicated
/// handlers and the shared `?id=` one. The `?id=` is not part of the pathname,
/// so every rail shares this entry space and is capped the same way.
fn is_rail_path(pathname: &str) -> bool {
    pathname.starts_with("/api/marketplace-home/") || pathname == "/api/marketplace-rails"
}

/// `cache_policy` with the edge's own per-path cap on top (`RAIL_MAX_TTL`).
/// A rail never has a stale window: this cache must refetch it rather than
/// replay an order the publisher has already replaced.
fn policy_for_path(
    pathname: &str,
    status: StatusCode,
    headers: &HeaderMap,
    max_ttl: u64,
) -> Option<CachePolicy> {
    let policy = cache_policy(status, headers, max_ttl)?;
    if !is_rail_path(pathname) {
        return Some(policy);
    }
    Some(CachePolicy {
        ttl: policy.ttl.min(RAIL_MAX_TTL),
        swr: 0,
    })
}

/// The `cache-control` of a replayed-stale answer: what the browser may still
/// use, and nothing a shared cache may store. `s-maxage` is pinned to 0 and
/// `stale-while-revalidate` is dropped, because an answer that is already stale
/// must not buy a second freshness window at every cache in front of this one.
/// Directives this function does not touch keep their spelling.
fn stale_cache_control(value: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut pinned = false;
    for part in value.split(',') {
        let directive = part.trim();
        let name = directive.split('=').next().unwrap_or("");
        match name.trim().to_ascii_lowercase().as_str() {
            "" | "stale-while-revalidate" => {}
            "s-maxage" => {
                pinned = true;
                parts.push("s-maxage=0".to_owned());
            }
            _ => parts.push(directive.to_owned()),
        }
    }
    if !pinned {
        parts.push("s-maxage=0".to_owned());
    }
    parts.join(", ")
}

/// `cacheKey(req, pathname, search)`: `None` when the request is personal.
/// The key carries `Accept` and the strongest content coding the client can
/// decode, so a `br` or `dcb` body is only ever replayed to a client that
/// asked for it (the origin negotiates both; see `encoding_variant`).
///
/// `game` is `request_game`'s canonical answer and belongs in the key: the two
/// header names the Node key read are not the only ways a request names its game
/// (`x-marketplace-game`, `Host`, `x-forwarded-host`, `x-original-host`, `Origin`,
/// `Referer`, the query). Two requests agreeing on every header the key reads can
/// still be asking for different games, and without this the second is served the
/// first's copy — a Pokémon desk on a Magic satellite. It also scopes
/// `Edge::start_flight`, so coalescing never joins two games of one card id.
pub fn cache_key(
    method: &Method,
    headers: &HeaderMap,
    pathname: &str,
    search: &str,
    game: &str,
) -> Option<String> {
    if method != Method::GET || pathname == "/api/marketplace-live" {
        return None;
    }
    if headers.contains_key(header::AUTHORIZATION) || headers.contains_key(header::COOKIE) {
        return None;
    }
    Some(format!(
        "{pathname}{search}\n{game}\n{}\n{}\n{}\n{}",
        header_str(headers, "x-pokoin-game"),
        header_str(headers, "x-pokoin-host"),
        header_str(headers, "accept"),
        encoding_variant(headers),
    ))
}

fn accepts_coding(headers: &HeaderMap, wanted: &str) -> bool {
    headers
        .get_all(header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|entry| {
            let mut parts = entry.split(';');
            parts
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case(wanted)
                && !parts.any(|param| param.trim().replace(' ', "") == "q=0")
        })
}

/// The coding a cached response may use for this request: `dcb` against the
/// dictionary the client named, else `br`, else none.
fn encoding_variant(headers: &HeaderMap) -> String {
    let dictionary = header_str(headers, "available-dictionary").trim();
    if !dictionary.is_empty() && accepts_coding(headers, "dcb") {
        format!("dcb {dictionary}")
    } else if accepts_coding(headers, "br") {
        "br".to_owned()
    } else {
        String::new()
    }
}

fn never_storable(headers: &HeaderMap) -> bool {
    let cc = header_str(headers, "cache-control").to_ascii_lowercase();
    !word(&cc, &["public"]) || word(&cc, &["private", "no-store"])
}

/// `browserCors(req)` is the shared `_cors_policy.corsHeaders` since the
/// 2026-10-08 security release.
pub fn browser_cors(headers: &HeaderMap) -> Vec<(HeaderName, HeaderValue)> {
    pokoin_api_common::security::cors_headers(headers)
}

#[derive(Debug)]
struct CacheEntry {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
    stored_at: Instant,
    fresh_until: Instant,
    stale_until: Instant,
    /// The game the request that stored this was resolved to, by the resolver the
    /// routes use ([`request_game`]). [`cache_key`] carries the same value, so this
    /// is the check behind it: an entry whose game disagrees with the asking
    /// request is never replayed as a `HIT`, a `STALE`, or a last good copy, even
    /// when the two keys are the same string.
    game: String,
}

/// Byte-capped LRU (`ResponseCache`).
#[derive(Default)]
struct ResponseCache {
    max_bytes: usize,
    bytes: usize,
    seq: u64,
    map: HashMap<String, (Arc<CacheEntry>, u64)>,
    order: BTreeMap<u64, String>,
}

impl ResponseCache {
    fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            ..Default::default()
        }
    }

    fn get(&mut self, key: &str) -> Option<Arc<CacheEntry>> {
        let (entry, old) = self.map.get(key).cloned()?;
        self.order.remove(&old);
        self.seq += 1;
        self.order.insert(self.seq, key.to_owned());
        self.map.insert(key.to_owned(), (entry.clone(), self.seq));
        Some(entry)
    }

    fn set(&mut self, key: &str, entry: Arc<CacheEntry>) {
        self.delete(key);
        self.seq += 1;
        self.bytes += entry.body.len();
        self.order.insert(self.seq, key.to_owned());
        self.map.insert(key.to_owned(), (entry, self.seq));
        while self.bytes > self.max_bytes {
            let Some((_, oldest)) = self.order.iter().next().map(|(s, k)| (*s, k.clone())) else {
                break;
            };
            self.delete(&oldest);
        }
    }

    fn delete(&mut self, key: &str) {
        if let Some((entry, seq)) = self.map.remove(key) {
            self.bytes -= entry.body.len();
            self.order.remove(&seq);
        }
    }
}

#[derive(Clone, Debug)]
enum Flight {
    Pending,
    /// Stored response: followers replay it.
    Entry(Arc<CacheEntry>),
    /// The leader's 5xx: followers replay it, nothing is stored.
    Error(Arc<CacheEntry>),
    /// The leader's answer came from the cache's last good copy while the
    /// origin failed: a follower of the same game replays that copy, and one of
    /// another game is answered by `status` — the failure the leader met.
    StaleError {
        copy: Arc<CacheEntry>,
        status: StatusCode,
    },
    /// Personal or not storable: each follower forwards its own request.
    Uncacheable,
    /// The leader went away without an answer (client disconnect): elect a new one.
    Abandoned,
    /// No upstream answer (timeout, unreadable body, edge panic) from a request
    /// whose head allowed the swap, or that never saw a head at all: followers
    /// send this status, and the cache's last good copy answers the one it can.
    Failed(StatusCode),
    /// The same failure under a head that refused the swap — a `Set-Cookie` meant
    /// for this client, or a status that is not one of [`answers_error`]'s four.
    /// The decision is the leader's and the followers obey it: a response whose
    /// own headers said no is never replaced by a copy for anyone, and every
    /// follower gets the status the leader was given.
    FailedWithoutCopy(StatusCode),
}

/// The leader's claim on a key in `flights`. Every way out of the leader —
/// `finish`, a timeout, an unwinding panic, the client hanging up — settles
/// the flight, so followers never wait on a key nobody is fetching.
struct FlightGuard {
    edge: Edge,
    key: String,
    tx: Option<watch::Sender<Flight>>,
    /// Whether the response head the leader has already seen refused to be
    /// answered from the cache's last good copy (`lead`'s `replaceable`, negated).
    /// A leader that unwinds never reaches the code that publishes that decision,
    /// so the guard has to hold it: no head, or a head that allowed the swap, is
    /// `false` and the failure stays one a copy may answer.
    refused: bool,
}

impl FlightGuard {
    fn finish(mut self, outcome: Flight) {
        self.settle(outcome);
    }

    fn settle(&mut self, outcome: Flight) {
        let Some(tx) = self.tx.take() else { return };
        self.edge
            .inner
            .flights
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
        let _ = tx.send(outcome);
    }
}

impl Drop for FlightGuard {
    fn drop(&mut self) {
        let outcome = if !std::thread::panicking() {
            Flight::Abandoned
        } else if self.refused {
            Flight::FailedWithoutCopy(StatusCode::BAD_GATEWAY)
        } else {
            Flight::Failed(StatusCode::BAD_GATEWAY)
        };
        self.settle(outcome);
    }
}

enum Role {
    Lead(FlightGuard),
    Follow(watch::Receiver<Flight>),
}

#[derive(Default)]
struct Stats {
    hits: AtomicU64,
    misses: AtomicU64,
    bypass: AtomicU64,
    /// Answers of the last good copy while the origin returned an error.
    stale_error: AtomicU64,
}

struct Inner {
    cfg: EdgeConfig,
    api: Router,
    cdn: Router,
    cache: Mutex<ResponseCache>,
    /// Running fetches by cache key; the sender lives in the leader's [`FlightGuard`].
    flights: Mutex<HashMap<String, watch::Receiver<Flight>>>,
    uncacheable: Mutex<HashMap<String, Instant>>,
    stats: Stats,
}

#[derive(Clone)]
struct Edge {
    inner: Arc<Inner>,
}

/// `edge_router(cfg, api, cdn)`: every path of api.pokoin.com.
pub fn edge_router(cfg: EdgeConfig, api: Router, cdn: Router) -> Router {
    let edge = Edge::new(cfg, api, cdn);
    let stats = edge.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(60)).await;
            let s = &stats.inner.stats;
            let (hits, misses, bypass, stale_error) = (
                s.hits.swap(0, Ordering::Relaxed),
                s.misses.swap(0, Ordering::Relaxed),
                s.bypass.swap(0, Ordering::Relaxed),
                s.stale_error.swap(0, Ordering::Relaxed),
            );
            if hits + misses + bypass + stale_error > 0 {
                let (entries, mb) = {
                    let cache = stats.inner.cache.lock().unwrap_or_else(|e| e.into_inner());
                    (cache.map.len(), cache.bytes as f64 / 1_048_576.0)
                };
                tracing::info!(
                    hits,
                    misses,
                    bypass,
                    stale_error,
                    entries,
                    mb = format!("{mb:.1}"),
                    "pokoin-api-edge minute"
                );
            }
        }
    });
    Router::new().fallback(proxy).with_state(edge)
}

fn with_uri(req: Request, path_and_query: &str) -> Request {
    let (mut parts, body) = req.into_parts();
    if let Ok(uri) = Uri::try_from(path_and_query) {
        parts.uri = uri;
    }
    Request::from_parts(parts, body)
}

/// `withNoindex` + the authoritative CORS merge (`mergeCorsIntoHeaders`).
fn decorate(response: &mut Response, api: bool, request: &HeaderMap) {
    if !api {
        return;
    }
    let headers = response.headers_mut();
    headers.insert(
        HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex"),
    );
    pokoin_api_common::security::merge_cors(headers, request);
}

async fn proxy(State(edge): State<Edge>, req: Request) -> Response {
    let pathname = rewrite_path(req.uri().path());
    let search = req
        .uri()
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let api = is_api_path(&pathname);
    let request_headers = if api {
        req.headers().clone()
    } else {
        HeaderMap::new()
    };
    if api && req.method() == Method::OPTIONS {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NO_CONTENT;
        for (k, v) in browser_cors(&request_headers) {
            response.headers_mut().insert(k, v);
        }
        return response;
    }
    if let Some(name) = sitemap_file(&pathname) {
        if req.method() == Method::GET || req.method() == Method::HEAD {
            return send_sitemap(&edge.inner.cfg.seo_dir, name, req.method() == Method::HEAD).await;
        }
    }
    let target = format!("{pathname}{search}");
    if !api {
        let req = with_uri(req, &target);
        return edge
            .inner
            .cdn
            .clone()
            .oneshot(req)
            .await
            .unwrap_or_else(|never| match never {});
    }
    let game = request_game(&req);
    let key = if edge.inner.cfg.cache_max_bytes > 0 && !edge.known_uncacheable(&pathname) {
        cache_key(req.method(), req.headers(), &pathname, &search, &game)
    } else {
        None
    };
    let mut response = match key {
        Some(key) => {
            edge.serve_cacheable(req, key, &pathname, &target, &game)
                .await
        }
        None => edge.forward_api(req, &target).await,
    };
    decorate(&mut response, true, &request_headers);
    response
}

impl Edge {
    /// The API router is called in-process, so its panics are caught here: a
    /// panic answers `500` (never cached) instead of unwinding through a flight.
    fn new(cfg: EdgeConfig, api: Router, cdn: Router) -> Self {
        Self {
            inner: Arc::new(Inner {
                cache: Mutex::new(ResponseCache::new(cfg.cache_max_bytes)),
                cfg,
                api: api.layer(axum::middleware::from_fn(
                    pokoin_api_common::panic::catch_panic,
                )),
                cdn,
                flights: Mutex::new(HashMap::new()),
                uncacheable: Mutex::new(HashMap::new()),
                stats: Stats::default(),
            }),
        }
    }

    fn known_uncacheable(&self, pathname: &str) -> bool {
        let mut map = self
            .inner
            .uncacheable
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match map.get(pathname) {
            Some(until) if Instant::now() < *until => true,
            Some(_) => {
                map.remove(pathname);
                false
            }
            None => false,
        }
    }

    fn mark_uncacheable(&self, pathname: &str) {
        let mut map = self
            .inner
            .uncacheable
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if map.len() > 500 {
            map.clear();
        }
        map.insert(
            pathname.to_owned(),
            Instant::now() + Duration::from_millis(UNCACHEABLE_MS),
        );
    }

    /// `parse_game_from_request`'s answer for a request. Only a copy of the same
    /// game may answer it: the direct lookup, the stale-error follower and the
    /// last good copy are all compared here, or a satellite would be handed the
    /// Pokémon page that shares its key.
    fn copy_answers(entry: &CacheEntry, game: &str) -> bool {
        entry.game == game
    }

    /// The cache's last good copy of `key`, when its stale window closed no more
    /// than `stale_if_error` ago: what answers an origin that is answering
    /// errors rather than being slow. A copy past that is a copy about a page
    /// nobody has seen in ten minutes, and the error is the truer answer.
    /// Reading a copy leaves its `fresh_until` and `stale_until` as they were.
    /// Only a path in [`STALE_ERROR_PATHS`] is answered from a copy at all, and
    /// only by a copy of the same game ([`copy_answers`]).
    fn last_good(&self, pathname: &str, game: &str, key: &str) -> Option<Arc<CacheEntry>> {
        if !is_stale_error_path(pathname) {
            return None;
        }
        let mut cache = self.inner.cache.lock().unwrap_or_else(|e| e.into_inner());
        let entry = cache.get(key)?;
        if !Self::copy_answers(&entry, game) {
            return None;
        }
        let overdue = Instant::now().saturating_duration_since(entry.stale_until);
        (overdue <= self.inner.cfg.stale_if_error).then_some(entry)
    }

    /// [`last_good`]'s answer: the entry's own status and body, `age` telling how
    /// old it is, and the stale replay's `cache-control` so no cache downstream
    /// keeps an answer this one already knows is out of date.
    fn send_last_good(&self, entry: &CacheEntry) -> Response {
        self.inner.stats.stale_error.fetch_add(1, Ordering::Relaxed);
        send_entry(entry, "STALE-ERROR")
    }

    /// A flight that got no answer from the API at all (timed out, unreadable
    /// body): the last good copy if the cache holds one and [`lead`] was allowed
    /// to replace this response with one (`replaceable`), `502`/`504` if it does
    /// not or if the headers already refused the swap. Either way the flight is
    /// settled, so every follower is told the same thing this request was.
    fn fail_flight(
        &self,
        pathname: &str,
        game: &str,
        flight: FlightGuard,
        status: StatusCode,
        replaceable: bool,
    ) -> Response {
        let copy = if replaceable {
            self.last_good(pathname, game, &flight.key)
        } else {
            None
        };
        match copy {
            Some(entry) => {
                flight.finish(Flight::StaleError {
                    copy: entry.clone(),
                    status,
                });
                self.send_last_good(&entry)
            }
            None if replaceable => {
                flight.finish(Flight::Failed(status));
                gateway_error(status)
            }
            None => {
                // The head's decision travels with the failure: the followers of a
                // head that refused the swap get this status too, never the copy
                // that head refused.
                flight.finish(Flight::FailedWithoutCopy(status));
                gateway_error(status)
            }
        }
    }

    /// Streamed request (writes, personal or uncacheable GETs, SSE).
    async fn forward_api(&self, req: Request, target: &str) -> Response {
        self.inner.stats.bypass.fetch_add(1, Ordering::Relaxed);
        let req = with_uri(req, target);
        let mut response = self
            .inner
            .api
            .clone()
            .oneshot(req)
            .await
            .unwrap_or_else(|never| match never {});
        response.headers_mut().insert(
            HeaderName::from_static("x-pokoin-origin"),
            HeaderValue::from_static(ORIGIN_LABEL),
        );
        response
    }

    async fn serve_cacheable(
        &self,
        req: Request,
        key: String,
        pathname: &str,
        target: &str,
        game: &str,
    ) -> Response {
        let now = Instant::now();
        let hit = self
            .inner
            .cache
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key);
        // The key is game-scoped, so this only ever refuses an entry the resolver
        // disagrees with; a mismatch is a miss, never another game's copy.
        if let Some(hit) = hit.as_deref().filter(|hit| Self::copy_answers(hit, game)) {
            if now < hit.fresh_until {
                self.inner.stats.hits.fetch_add(1, Ordering::Relaxed);
                return send_entry(hit, "HIT");
            }
            if now < hit.stale_until {
                self.inner.stats.hits.fetch_add(1, Ordering::Relaxed);
                // Refresh in the background unless a fetch for this key is already running.
                if let Role::Lead(flight) = self.start_flight(&key) {
                    let (parts, _) = req.into_parts();
                    let request = rebuild(&parts, target);
                    let (me, pathname, game) = (self.clone(), pathname.to_owned(), game.to_owned());
                    tokio::spawn(async move {
                        let _ = me.lead(request, flight, &pathname, &game).await;
                    });
                }
                return send_entry(hit, "STALE");
            }
        }
        self.inner.stats.misses.fetch_add(1, Ordering::Relaxed);
        let deadline = tokio::time::Instant::now() + self.inner.cfg.flight_timeout;
        let outcome = loop {
            match self.start_flight(&key) {
                // Leader: fetch, store, answer (or stream an uncacheable answer straight through).
                Role::Lead(flight) => return self.lead(req, flight, pathname, &game).await,
                Role::Follow(rx) => match follow(rx, deadline).await {
                    Flight::Abandoned => continue,
                    outcome => break outcome,
                },
            }
        };
        match outcome {
            Flight::Entry(entry) | Flight::Error(entry) => send_entry(&entry, "COALESCED"),
            // The leader answered the failing origin out of the cache. This
            // follower is the same request when it is the same game, and gets
            // the same copy; of another game it must not be answered with that
            // copy, and it does not fetch behind the leader either — the failure
            // the leader met is its own answer.
            Flight::StaleError { copy, status } => {
                if Self::copy_answers(&copy, &game) {
                    self.send_last_good(&copy)
                } else {
                    gateway_error(status)
                }
            }
            Flight::Failed(status) => match self.last_good(pathname, &game, &key) {
                Some(entry) => self.send_last_good(&entry),
                None => gateway_error(status),
            },
            // The leader's head refused the swap, so this follower answers with the
            // same synthetic status the leader was given — a copy that head said no
            // to is not served to the next client either.
            Flight::FailedWithoutCopy(status) => gateway_error(status),
            Flight::Uncacheable | Flight::Pending | Flight::Abandoned => {
                self.forward_api(req, target).await
            }
        }
    }

    /// Register a pending flight for `key` (the caller leads it) or join the running one.
    fn start_flight(&self, key: &str) -> Role {
        let mut flights = self.inner.flights.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(rx) = flights.get(key) {
            return Role::Follow(rx.clone());
        }
        let (tx, rx) = watch::channel(Flight::Pending);
        flights.insert(key.to_owned(), rx);
        Role::Lead(FlightGuard {
            edge: self.clone(),
            key: key.to_owned(),
            tx: Some(tx),
            refused: false,
        })
    }

    /// One buffered upstream fetch for a cacheable key (`fetchEntry` + `refresh`),
    /// bounded by `flight_timeout`. A background stale refresh drops the answer.
    async fn lead(
        &self,
        req: Request,
        mut flight: FlightGuard,
        pathname: &str,
        game: &str,
    ) -> Response {
        let deadline = tokio::time::Instant::now() + self.inner.cfg.flight_timeout;
        let target = format!(
            "{}{}",
            pathname,
            req.uri()
                .query()
                .map(|q| format!("?{q}"))
                .unwrap_or_default()
        );
        let req = with_uri(req, &target);
        let Ok(response) =
            tokio::time::timeout_at(deadline, self.inner.api.clone().oneshot(req)).await
        else {
            tracing::warn!(
                path = pathname,
                timeout_s = self.inner.cfg.flight_timeout.as_secs(),
                "edge flight timed out"
            );
            // No headers came at all, so nothing has refused a copy.
            return self.fail_flight(pathname, game, flight, StatusCode::GATEWAY_TIMEOUT, true);
        };
        let response = response.unwrap_or_else(|never| match never {});
        let status = response.status();
        // Whether this response may be answered from the cache's last good copy
        // is decided from the headers, before the body is read: one of
        // [`answers_error`]'s four, and no `Set-Cookie` meant for this client —
        // a cookie is about the request that failed, and the copy would drop it.
        // A body that then fails or runs out the deadline must not unlock the
        // copy the headers refused: the swap belongs to the response the origin
        // was actually giving, not to whatever the edge manages to buffer.
        let replaceable =
            answers_error(status) && !response.headers().contains_key(header::SET_COOKIE);
        // And the guard holds it too: a body that unwinds the leader leaves no
        // code behind to publish this decision, only the drop.
        flight.refused = !replaceable;
        let max_ttl = self.inner.cfg.cache_max_ttl;
        let policy = policy_for_path(pathname, status, response.headers(), max_ttl);
        if policy.is_none() && !answers_error(status) {
            // An error says nothing about the path, so only answers mark it uncacheable.
            // Of the errors, only [`answers_error`]'s four go on to the last good copy:
            // a 501 or 505 is streamed as the answer it is.
            if status.as_u16() < 400 && never_storable(response.headers()) {
                self.mark_uncacheable(pathname);
            }
            flight.finish(Flight::Uncacheable);
            let mut response = response;
            response.headers_mut().insert(
                HeaderName::from_static("x-pokoin-origin"),
                HeaderValue::from_static(ORIGIN_LABEL),
            );
            response.headers_mut().insert(
                HeaderName::from_static("x-pokoin-edge-cache"),
                HeaderValue::from_static("BYPASS"),
            );
            return response;
        }
        let (parts, body) = response.into_parts();
        let body = match tokio::time::timeout_at(deadline, to_bytes(body, usize::MAX)).await {
            Ok(Ok(body)) => body,
            Ok(Err(_)) => {
                return self.fail_flight(
                    pathname,
                    game,
                    flight,
                    StatusCode::BAD_GATEWAY,
                    replaceable,
                )
            }
            Err(_) => {
                tracing::warn!(
                    path = pathname,
                    timeout_s = self.inner.cfg.flight_timeout.as_secs(),
                    "edge flight body timed out"
                );
                return self.fail_flight(
                    pathname,
                    game,
                    flight,
                    StatusCode::GATEWAY_TIMEOUT,
                    replaceable,
                );
            }
        };
        let mut headers = HeaderMap::new();
        for (name, value) in parts.headers.iter() {
            if !HOP_HEADERS.contains(&name.as_str()) {
                headers.append(name.clone(), value.clone());
            }
        }
        headers.insert(
            HeaderName::from_static("x-robots-tag"),
            HeaderValue::from_static("noindex"),
        );
        let now = Instant::now();
        let Some(policy) = policy else {
            // One of the four, and [`replaceable`] is what its headers said: every
            // waiting follower gets this answer; the next request fetches again.
            // The cache's last good copy answers instead when the swap is allowed
            // and the cache holds one, and this error is never stored.
            if replaceable {
                if let Some(entry) = self.last_good(pathname, game, &flight.key) {
                    flight.finish(Flight::StaleError {
                        copy: entry.clone(),
                        status,
                    });
                    return self.send_last_good(&entry);
                }
            }
            let entry = Arc::new(CacheEntry {
                status: parts.status,
                headers,
                body,
                stored_at: now,
                fresh_until: now,
                stale_until: now,
                game: game.to_owned(),
            });
            flight.finish(Flight::Error(entry.clone()));
            return send_entry(&entry, "BYPASS");
        };
        let entry = Arc::new(CacheEntry {
            status: parts.status,
            headers,
            body,
            stored_at: now,
            fresh_until: now + Duration::from_secs(policy.ttl),
            stale_until: now + Duration::from_secs(policy.ttl + policy.swr),
            game: game.to_owned(),
        });
        if entry.body.len() <= CACHE_MAX_ENTRY {
            self.inner
                .cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .set(&flight.key, entry.clone());
        }
        flight.finish(Flight::Entry(entry.clone()));
        send_entry(&entry, "MISS")
    }
}

/// A follower's wait for the leader, bounded by the follower's own deadline.
async fn follow(mut rx: watch::Receiver<Flight>, deadline: tokio::time::Instant) -> Flight {
    match tokio::time::timeout_at(
        deadline,
        rx.wait_for(|flight| !matches!(flight, Flight::Pending)),
    )
    .await
    {
        Ok(Ok(outcome)) => outcome.clone(),
        // The sender is gone without an outcome (cannot happen with FlightGuard): fetch it yourself.
        Ok(Err(_)) => Flight::Uncacheable,
        // Its own deadline, so it never saw a head and no decision to obey: this
        // failure stays one a last good copy may answer.
        Err(_) => Flight::Failed(StatusCode::GATEWAY_TIMEOUT),
    }
}

fn rebuild(parts: &axum::http::request::Parts, target: &str) -> Request {
    let mut builder = Request::builder().method(parts.method.clone()).uri(target);
    if let Some(headers) = builder.headers_mut() {
        *headers = parts.headers.clone();
    }
    builder
        .body(Body::empty())
        .unwrap_or_else(|_| Request::new(Body::empty()))
}

fn send_entry(entry: &CacheEntry, label: &'static str) -> Response {
    let mut response = Response::new(Body::from(entry.body.clone()));
    *response.status_mut() = entry.status;
    let headers = response.headers_mut();
    *headers = entry.headers.clone();
    if label == "STALE-ERROR" {
        // The copy's `x-request-id` is the id of the request that stored it, and
        // this answer belongs to a different one — the request that failed. The
        // origin's id is only ever set by its own middleware (`request_log`),
        // which this response never reached, so the honest answer is no id: an
        // id that points at another request is a false trail in the log.
        headers.remove(HeaderName::from_static("x-request-id"));
    }
    if label == "STALE" || label == "STALE-ERROR" {
        let rewritten = headers
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            .map(stale_cache_control);
        if let Some(value) = rewritten.and_then(|v| HeaderValue::from_str(&v).ok()) {
            headers.insert(header::CACHE_CONTROL, value);
        }
    }
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(entry.body.len()));
    headers.insert(
        header::AGE,
        HeaderValue::from(entry.stored_at.elapsed().as_secs()),
    );
    headers.insert(
        HeaderName::from_static("x-pokoin-origin"),
        HeaderValue::from_static(ORIGIN_LABEL),
    );
    headers.insert(
        HeaderName::from_static("x-pokoin-edge-cache"),
        HeaderValue::from_static(label),
    );
    response
}

/// `502` / `504` when no upstream answer came back; never cached.
fn gateway_error(status: StatusCode) -> Response {
    let mut response = Response::new(Body::from(
        status.canonical_reason().unwrap_or("Bad Gateway"),
    ));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        HeaderName::from_static("x-pokoin-origin"),
        HeaderValue::from_static(ORIGIN_LABEL),
    );
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}

async fn send_sitemap(dir: &std::path::Path, name: &str, head: bool) -> Response {
    let file = dir.join(name);
    let meta = match tokio::fs::metadata(&file).await {
        Ok(meta) if meta.is_file() => meta,
        _ => {
            let mut response = Response::new(Body::from("Not Found"));
            *response.status_mut() = StatusCode::NOT_FOUND;
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/plain; charset=utf-8"),
            );
            return response;
        }
    };
    let body = if head {
        Body::empty()
    } else {
        match tokio::fs::File::open(&file).await {
            Ok(f) => Body::from_stream(tokio_util::io::ReaderStream::new(f)),
            Err(_) => Body::empty(),
        }
    };
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("public, max-age=3600"),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(meta.len()));
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATHNAME: &str = "/api/marketplace-card-page";
    const SEARCH: &str = "?id=755072";

    fn get(uri: &str, headers: &[(&'static str, &'static str)]) -> Request {
        let mut builder = Request::builder().method(Method::GET).uri(uri);
        let parts = builder.headers_mut().expect("request builder");
        for (name, value) in headers {
            parts.insert(
                HeaderName::from_static(name),
                HeaderValue::from_static(value),
            );
        }
        builder.body(Body::empty()).expect("request")
    }

    fn key_for(req: &Request) -> String {
        cache_key(
            req.method(),
            req.headers(),
            PATHNAME,
            SEARCH,
            &request_game(req),
        )
        .expect("a public GET is cacheable")
    }

    /// The header the Node key never read (`x-marketplace-game`) is the only
    /// difference between the two requests, so the keys must still differ.
    #[test]
    fn marketplace_game_header_is_part_of_the_cache_key() {
        let uri = format!("{PATHNAME}{SEARCH}");
        let pokemon = get(&uri, &[("x-pokoin-game", "pokemon")]);
        let magic = get(&uri, &[("x-marketplace-game", "magic")]);
        assert_eq!(pokemon.uri(), magic.uri());
        assert_eq!(request_game(&pokemon), "pokemon");
        assert_eq!(request_game(&magic), "magic");
        assert_ne!(key_for(&pokemon), key_for(&magic));
    }

    /// A satellite host names its game without any game header at all.
    #[test]
    fn original_host_header_is_part_of_the_cache_key() {
        let uri = format!("{PATHNAME}{SEARCH}");
        let pokemon = get(&uri, &[]);
        let satellite = get(&uri, &[("x-original-host", "magic.pokoin.com")]);
        assert_eq!(pokemon.uri(), satellite.uri());
        assert_eq!(request_game(&pokemon), "pokemon");
        assert_eq!(request_game(&satellite), "magic");
        assert_ne!(key_for(&pokemon), key_for(&satellite));
    }

    /// Distinct keys mean a stored copy can only be read back by the game that
    /// stored it: the satellite's lookup of its own key finds nothing, so it
    /// cannot be handed the Pokémon copy that shares its URL.
    #[test]
    fn a_copy_is_never_read_back_under_the_other_games_key() {
        let pokemon = get(
            &format!("{PATHNAME}{SEARCH}"),
            &[("x-pokoin-game", "pokemon")],
        );
        let satellite = get(
            &format!("{PATHNAME}{SEARCH}"),
            &[("x-original-host", "magic.pokoin.com")],
        );
        let now = Instant::now();
        let mut cache = ResponseCache::new(1024 * 1024);
        cache.set(
            &key_for(&pokemon),
            Arc::new(CacheEntry {
                status: StatusCode::OK,
                headers: HeaderMap::new(),
                body: Bytes::from_static(b"pokemon copy"),
                stored_at: now,
                fresh_until: now + Duration::from_secs(60),
                stale_until: now + Duration::from_secs(60),
                game: request_game(&pokemon),
            }),
        );
        assert!(cache.get(&key_for(&satellite)).is_none());
        assert!(cache.get(&key_for(&pokemon)).is_some());
    }
}
