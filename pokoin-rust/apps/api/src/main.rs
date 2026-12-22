mod body_validation;
mod card_identity;
mod game_search;

mod catalog_api;
mod ct_deals;
mod http_cache;
mod jobs;
mod lists;
mod rails;
mod read_cache;
mod related;
mod request_log;
mod scan_ownership;
mod search_page;
mod stall_watchdog;
mod suggest;
mod system;
mod visual_theme;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::RwLock;

use axum::extract::State;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{any, get};
use axum::{Json, Router};
use pokoin_config::Config;
use serde_json::{json, Value};
use sqlx::PgPool;

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) config: Config,
    pub(crate) commerce: Arc<RwLock<Option<pokoin_commerce::DomainState>>>,
    pub(crate) db: Arc<RwLock<Option<PgPool>>>,
    pub(crate) http: reqwest::Client,
    pub(crate) redis: Arc<RwLock<Option<redis::aio::ConnectionManager>>>,
    pub(crate) read_cache: Arc<read_cache::Coordinator>,
    pub(crate) requests: Arc<AtomicU64>,
    pub(crate) meili_ms: Arc<AtomicU64>,
    pub(crate) sql_ms: Arc<AtomicU64>,
    pub(crate) errors: Arc<AtomicU64>,
    /// How much of the catalogue pool search-page may hold at once, and what it
    /// counted while waiting (`search_page::default_slots`).
    pub(crate) search_page_gate: Arc<pokoin_db::Gate>,
    pub(crate) booted: Instant,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if std::env::args().any(|s| s == "--version") {
        println!(
            "{}",
            json!({"service":"pokoin-rust","commit":env!("POKOIN_BUILD_COMMIT"),"dirty":env!("POKOIN_BUILD_DIRTY")=="true"})
        );
        return Ok(());
    }
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("job") {
        // `pokoin-api job <name> [--dry-run] [--since=...]`: one-shot timer job,
        // no listeners; a failure exits non-zero for systemd.
        tracing_subscriber::fmt()
            .json()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "info".into()),
            )
            .init();
        let name = args.get(2).cloned().unwrap_or_default();
        let result = if name == "build-lists" {
            build_lists(&args[3.min(args.len())..]).await
        } else {
            jobs::run(&name).await
        };
        if let Err(error) = result {
            tracing::error!(job = %name, error = %format!("{error:#}"), "job failed");
            std::process::exit(1);
        }
        return Ok(());
    }
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let booted = Instant::now();
    tracing::info!(phase = "process", elapsed_ms = 0, "startup");
    stall_watchdog::start();
    let config = Config::from_env();
    tracing::info!(phase = "config", elapsed_ms = elapsed_ms(booted), "startup");
    // The journey storage switch is read here, once, and said out loud: which
    // ceiling this process runs under must be readable from its own boot log.
    pokoin_commerce::handlers::ux_events::log_ux_events_switch();
    let state = new_state(config.clone(), booted)?;
    let warm = state.clone();
    tokio::spawn(async move {
        warm_dependencies(warm).await;
    });
    let app = build_full_router(state.clone()).await;
    let listener = tokio::net::TcpListener::bind(&config.bind).await?;
    let (stop, stopping) = tokio::sync::watch::channel(false);
    let mut servers = tokio::task::JoinSet::new();
    spawn_edge_listeners(app.clone(), &mut servers, &stopping).await?;
    tracing::info!(
        phase = "bind",
        bind = %config.bind,
        elapsed_ms = elapsed_ms(booted),
        "startup"
    );
    servers.spawn(serve_listener("api", listener, app, stopping));
    shutdown_signal().await;
    tracing::info!("shutdown");
    let _ = stop.send(true);
    // Every listener stops accepting and finishes its in-flight requests, but an
    // open stream or a stuck request must not hold the stop until systemd's
    // TimeoutStopSec SIGKILL.
    if !drain(&mut servers, SHUTDOWN_DRAIN).await {
        tracing::warn!(
            listeners = servers.len(),
            drain_s = SHUTDOWN_DRAIN.as_secs(),
            "shutdown drain deadline passed; dropping open connections"
        );
    }
    // Returning would drop the runtime, which waits for every blocking-pool task
    // (a CDN read on a stalled disk) without a deadline.
    std::process::exit(0);
}

/// How long a stop waits for in-flight requests (the unit's TimeoutStopSec is 20 s).
const SHUTDOWN_DRAIN: Duration = Duration::from_secs(10);

/// Wait up to `deadline` for every listener to finish its graceful stop;
/// `false` when some are still open.
async fn drain(servers: &mut tokio::task::JoinSet<()>, deadline: Duration) -> bool {
    tokio::time::timeout(deadline, async {
        while servers.join_next().await.is_some() {}
    })
    .await
    .is_ok()
}

/// SIGTERM (systemd stop) or Ctrl-C.
async fn shutdown_signal() {
    let ctrl_c = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        let mut terminate =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .expect("install SIGTERM handler");
        tokio::select! {
            _ = ctrl_c => {}
            _ = terminate.recv() => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = ctrl_c.await;
    }
}

/// Serve until `stopping` turns true, then drain gracefully. A listener that
/// fails is fatal, so health can never claim a cutover a dead port cannot serve.
async fn serve_listener(
    name: &'static str,
    listener: tokio::net::TcpListener,
    app: Router,
    mut stopping: tokio::sync::watch::Receiver<bool>,
) {
    let stop = async move {
        let _ = stopping.wait_for(|stop| *stop).await;
    };
    if let Err(error) = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(stop)
    .await
    {
        tracing::error!(listener = name, %error, "required listener stopped");
        std::process::exit(1);
    }
}

/// The longest a search-page request waits for a gate slot. Past this the gate
/// is not shedding anything: callers queue behind a saturated pool instead of
/// being told to come back, which is the only thing it can do for them.
const MAX_SEARCH_PAGE_WAIT_MS: u64 = 10_000;

/// The search-page gate's (slots, wait ms) as the settings ask for them, bounded
/// by what the pool can carry.
///
/// The ceiling on slots is [`search_page::default_slots`] — the derived number
/// itself, the pool's reserve divided by the statements one search-page request
/// runs at once. A setting may only LOWER it: `POKOIN_RUST_SEARCH_PAGE_SLOTS=8` on
/// the Pi's pool of 16 asks for 8 requests of four statements each, which is the
/// whole pool, and the shed then arrives only after the pool is gone — the failure
/// this gate exists to prevent, with the setting pointed at it. So a larger
/// setting is clamped to the derived value and said once. 0 still means "derive
/// it". `POKOIN_RUST_SEARCH_PAGE_WAIT_MS` is clamped to
/// 0..=[`MAX_SEARCH_PAGE_WAIT_MS`] for the same reason.
///
/// A value that does not parse at all is not a huge one: [`Config::from_env`]
/// falls back to the default and keeps the variable's name, and
/// [`new_state`] says that line too.
fn bounded_gate(pool_max: u32, asked_slots: u32, asked_wait_ms: u64) -> (u32, u64) {
    let ceiling = search_page::default_slots(pool_max);
    let slots = if asked_slots == 0 {
        ceiling
    } else {
        asked_slots.min(ceiling)
    };
    if asked_slots > ceiling {
        tracing::warn!(
            asked_slots,
            slots,
            pool_max,
            "search-page gate slots above the reserve derived from the catalogue pool are clamped to it"
        );
    }
    let wait_ms = asked_wait_ms.min(MAX_SEARCH_PAGE_WAIT_MS);
    if asked_wait_ms > MAX_SEARCH_PAGE_WAIT_MS {
        tracing::warn!(
            asked_wait_ms,
            wait_ms,
            "search-page gate wait above ten seconds queues callers instead of shedding them, so it is clamped"
        );
    }
    (slots, wait_ms)
}

fn new_state(config: Config, booted: Instant) -> anyhow::Result<AppState> {
    // A `POKOIN_RUST_SEARCH_PAGE_*` variable that does not parse leaves its
    // default standing, which is the right fallback and the wrong silence: the
    // operator believes they moved a knob that never moved. The name is what the
    // line carries, never the value — that belongs to their file, not to the log.
    for variable in &config.gate_settings_ignored {
        tracing::warn!(
            variable = *variable,
            "search-page gate setting does not parse, so its default stands"
        );
    }
    // 0 in the setting means "derive it": the catalogue pool's reserve divided by
    // the statements one search-page request runs at once. What the settings do
    // ask for is bounded by that derivation ([`bounded_gate`]).
    let (slots, wait_ms) = bounded_gate(
        config.db_pool_max,
        config.search_page_slots,
        config.search_page_wait_ms,
    );
    let wait = Duration::from_millis(wait_ms);
    Ok(AppState {
        config,
        commerce: Arc::new(RwLock::new(None)),
        db: Arc::new(RwLock::new(None)),
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()?,
        redis: Arc::new(RwLock::new(None)),
        read_cache: Arc::new(read_cache::Coordinator::default()),
        requests: Arc::new(AtomicU64::new(0)),
        meili_ms: Arc::new(AtomicU64::new(0)),
        sql_ms: Arc::new(AtomicU64::new(0)),
        errors: Arc::new(AtomicU64::new(0)),
        search_page_gate: Arc::new(pokoin_db::Gate::new(slots, wait)),
        booted,
    })
}

/// `pokoin-api job build-lists ...`: the list builder calls the full API
/// router in-process, so it needs the server state with its pools connected.
async fn build_lists(args: &[String]) -> anyhow::Result<()> {
    let mut config = Config::from_env();
    // A batch job, not a server: few connections per game database.
    config.db_pool_max = config.db_pool_max.min(3);
    let state = new_state(config, Instant::now())?;
    if let Some(url) = state.config.database_url.clone() {
        *state.db.write().await = Some(pokoin_db::pool(&url, state.config.db_pool_max).await?);
    }
    if let Some(url) = state.config.valkey_url.clone() {
        if let Ok(Ok(conn)) =
            tokio::time::timeout(Duration::from_secs(3), connect_redis(&url)).await
        {
            *state.redis.write().await = Some(conn);
        }
    }
    let app = build_full_router(state.clone()).await;
    lists::build(app, state, args).await
}

fn elapsed_ms(booted: Instant) -> u64 {
    booted.elapsed().as_millis() as u64
}

/// Outer deadline for the startup Postgres connect; longer than the pool's
/// own acquire timeout so sqlx reports the real error, not our timeout.
const WARM_POSTGRES_TIMEOUT: Duration = Duration::from_secs(5);

/// Startup retry delay: 2 s doubling to a 30 s cap, ±25 % jitter, so pods
/// restarting together do not hammer a full database in lockstep.
#[derive(Debug)]
struct WarmBackoff {
    next: Duration,
}

impl WarmBackoff {
    const FIRST: Duration = Duration::from_secs(2);
    const CAP: Duration = Duration::from_secs(30);

    fn new() -> Self {
        Self { next: Self::FIRST }
    }

    /// The delay to sleep now; `unit` in [0, 1) picks the jitter.
    fn delay(&mut self, unit: f64) -> Duration {
        let base = self.next;
        self.next = (base * 2).min(Self::CAP);
        base.mul_f64(0.75 + 0.5 * unit.clamp(0.0, 1.0))
    }
}

/// A process-random value in [0, 1) without a rand dependency.
fn jitter_unit() -> f64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0),
    );
    (hasher.finish() >> 11) as f64 / (1u64 << 53) as f64
}

async fn warm_dependencies(state: AppState) {
    let mut backoff = WarmBackoff::new();
    loop {
        if state.db.read().await.is_none() {
            if let Some(url) = state.config.database_url.clone() {
                match tokio::time::timeout(
                    WARM_POSTGRES_TIMEOUT,
                    pokoin_db::pool(&url, state.config.db_pool_max),
                )
                .await
                {
                    Ok(Ok(pool)) => {
                        *state.db.write().await = Some(pool);
                        tracing::info!(
                            phase = "postgres",
                            elapsed_ms = elapsed_ms(state.booted),
                            "startup"
                        );
                    }
                    Ok(Err(error)) => {
                        tracing::warn!(phase = "postgres", %error, "startup");
                    }
                    Err(_) => {
                        tracing::warn!(phase = "postgres", error = "timeout", "startup");
                    }
                }
            }
        }
        if state.redis.read().await.is_none() {
            if let Some(url) = state.config.valkey_url.clone() {
                match tokio::time::timeout(Duration::from_secs(2), connect_redis(&url)).await {
                    Ok(Ok(conn)) => {
                        *state.redis.write().await = Some(conn);
                        tracing::info!(
                            phase = "redis",
                            elapsed_ms = elapsed_ms(state.booted),
                            "startup"
                        );
                    }
                    Ok(Err(error)) => {
                        tracing::warn!(phase = "redis", %error, "startup");
                    }
                    Err(_) => {
                        tracing::warn!(phase = "redis", error = "timeout", "startup");
                    }
                }
            }
        }
        let ready = state.db.read().await.is_some() && state.redis.read().await.is_some();
        if ready {
            tracing::info!(
                phase = "ready",
                elapsed_ms = elapsed_ms(state.booted),
                "startup"
            );
            break;
        }
        tokio::time::sleep(backoff.delay(jitter_unit())).await;
    }
}

async fn connect_redis(url: &str) -> Result<redis::aio::ConnectionManager, redis::RedisError> {
    let client = redis::Client::open(url)?;
    let config = redis::aio::ConnectionManagerConfig::new()
        .set_number_of_retries(1)
        .set_connection_timeout(Duration::from_millis(500));
    redis::aio::ConnectionManager::new_with_config(client, config).await
}

async fn metrics(State(state): State<AppState>) -> Json<Value> {
    let (pool_size, idle) = match state.db.read().await.as_ref() {
        Some(pool) => (pool.size(), pool.num_idle() as u32),
        None => (0, 0),
    };
    let (game_pools, game_size, game_idle) = pokoin_db::satellite_stats();
    Json(json!({
        "requests": state.requests.load(Ordering::Relaxed),
        "errors": state.errors.load(Ordering::Relaxed),
        "meiliMsTotal": state.meili_ms.load(Ordering::Relaxed),
        "sqlMsTotal": state.sql_ms.load(Ordering::Relaxed),
        "dbPoolSize": pool_size,
        "dbPoolIdle": idle,
        "dbPoolMax": state.config.db_pool_max,
        "gameDbPools": game_pools,
        "gameDbPoolSize": game_size,
        "gameDbPoolIdle": game_idle,
        "gameDbPoolMax": pokoin_db::satellite_budget().max_connections,
        "searchPageSlots": state.search_page_gate.slots(),
        "searchPageWaited": state.search_page_gate.waited(),
        "searchPageShed": state.search_page_gate.shed(),
    }))
}

async fn health(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    let db = match state.db.read().await.clone() {
        Some(pool) => sqlx::query_scalar::<_, i32>("select 1")
            .fetch_one(&pool)
            .await
            .is_ok(),
        None => false,
    };
    let redis_ok = match state.redis.read().await.clone() {
        Some(mut conn) => redis::cmd("PING")
            .query_async::<String>(&mut conn)
            .await
            .map(|pong| pong.eq_ignore_ascii_case("PONG"))
            .unwrap_or(false),
        None => false,
    };
    let ok = db && redis_ok;
    (
        if ok {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        Json(json!({
            "ok": ok,
            "ready": ok,
            "service": "pokoin-rust",
            "db": db,
            "redis": redis_ok,
            "search": state.config.search_engine,
            "release": state.config.release,
            "retired": ["meili", "valkey"],
        })),
    )
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/metrics", get(metrics))
        .route(
            "/api/marketplace-suggest",
            get(suggest::suggest).options(suggest::options),
        )
        .route(
            "/api/marketplace-card-page",
            get(catalog_api::card_page).options(search_page::options),
        )
        .route(
            "/api/marketplace-card-tiles",
            get(catalog_api::card_tiles).options(search_page::options),
        )
        .route(
            "/api/marketplace-search-page",
            get(search_page::search_page).options(search_page::options),
        )
        .route(
            "/api/marketplace-home/new-cards",
            get(rails::new_cards).options(rails::options),
        )
        .route(
            "/api/marketplace-home/best-sellers",
            get(rails::best_sellers).options(rails::options),
        )
        .route(
            "/api/marketplace-home/spotlight",
            get(rails::spotlight).options(rails::options),
        )
        .route(
            "/api/marketplace-list",
            get(lists::list).options(rails::options),
        )
        .route(
            "/api/c1-dictionary",
            get(lists::dictionary).options(rails::options),
        )
        .route(
            "/api/marketplace-daily-medians",
            get(lists::daily_medians).options(rails::options),
        )
        .route(
            "/api/marketplace-related",
            get(related::handler).options(rails::options),
        )
        .route(
            "/api/client-error",
            axum::routing::post(request_log::client_error).options(rails::options),
        )
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            read_cache::read_cache,
        ))
        .layer(axum::middleware::from_fn(card_identity::guard))
        .layer(tower::limit::ConcurrencyLimitLayer::new(64))
        .with_state(state)
}

async fn build_full_router(state: AppState) -> Router {
    let pool_max = std::env::var("POKOIN_RUST_DOMAIN_DB_POOL_MAX")
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(12)
        .max(1);
    let read_url = std::env::var("MARKETPLACE_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .ok()
        .filter(|value| !value.trim().is_empty());

    // One shared runtime for the route crates; accounts counts its limits in the
    // global store like Node's limitGlobal.
    let api_state = pokoin_api_common::ApiState::from_env();
    let mut accounts_state = pokoin_accounts::DomainState::from_env();
    if let Ok(api) = &api_state {
        accounts_state = accounts_state.with_limiter(Arc::new(
            pokoin_api_common::limits::GlobalRateLimiter::new(api.clone()),
        ));
    }
    let accounts = pokoin_accounts::router(accounts_state.clone());
    // Scan submit writes the same `user_card_collections` documents the accounts
    // routes read, so it goes through this crate's Firestore client — the one
    // instance, with the credentials and endpoint that client already has.
    let accounts_firestore = accounts_state.firestore().ok();
    let commerce_redis = match state.config.valkey_url.as_deref() {
        Some(url) => tokio::time::timeout(Duration::from_secs(2), connect_redis(url))
            .await
            .ok()
            .and_then(Result::ok),
        None => None,
    };
    let (commerce, external) = match read_url {
        Some(read_url) => {
            let write_url = std::env::var("MARKETPLACE_WRITER_DATABASE_URL")
                .unwrap_or_else(|_| read_url.clone());
            // Where reads and writes share one database (the nezopt overflow
            // pods), one pool serves both instead of two at the same address.
            let shared = write_url.trim() == read_url.trim();
            let read_pool = lazy_pool(&read_url, pool_max);
            let write_pool = match (&read_pool, shared) {
                (Ok(pool), true) => Ok(pool.clone()),
                _ => lazy_pool(&write_url, pool_max),
            };
            match (read_pool, write_pool) {
                (Ok(read_db), Ok(write_db)) => {
                    let commerce_config = pokoin_commerce::CommerceConfig::from_env();
                    // The four PKN pause switches are read here, once, and said
                    // out loud at start; a change needs a restart, not a rebuild.
                    pokoin_commerce::config::log_pkn_switches(&commerce_config);
                    let commerce_state = pokoin_commerce::DomainState::with_pools(
                        commerce_config,
                        read_db.clone(),
                        write_db.clone(),
                        commerce_redis,
                        Arc::new(pokoin_commerce::FirebaseVerifier::new(
                            std::env::var("FIREBASE_PROJECT_ID").unwrap_or_default(),
                            reqwest::Client::new(),
                        )),
                        pokoin_commerce::FirestoreClient::from_env(reqwest::Client::new()).ok(),
                    );
                    // Paid-order fulfilment drives CardTrader inline like Node's
                    // webhook; without credentials the steps stay retryable.
                    let commerce_state =
                        match pokoin_commerce::cardtrader_adapter::NativeCardTrader::from_env() {
                            Ok(adapter) => commerce_state.with_cardtrader(Arc::new(adapter)),
                            Err(error) => {
                                tracing::warn!(error = %error.message, "CardTrader fulfilment adapter not configured");
                                commerce_state
                            }
                        };
                    *state.commerce.write().await = Some(commerce_state.clone());
                    let commerce = pokoin_commerce::router(commerce_state);
                    let external = match build_external_router(
                        &read_db,
                        &write_db,
                        api_state.as_ref().ok().cloned(),
                        accounts_firestore,
                    ) {
                        Ok(router) => router,
                        Err(error) => {
                            tracing::error!(domain = "external", %error, "domain disabled");
                            external_fallback_router()
                        }
                    };
                    (commerce, external)
                }
                (Err(error), _) | (_, Err(error)) => {
                    tracing::error!(domain = "commerce", %error, "domain disabled");
                    (commerce_fallback_router(), external_fallback_router())
                }
            }
        }
        None => {
            let error = "MARKETPLACE_DATABASE_URL is not configured";
            tracing::error!(domain = "commerce", %error, "domain disabled");
            (commerce_fallback_router(), external_fallback_router())
        }
    };

    let security_api = api_state.as_ref().ok().cloned();
    let routes = match api_state.map(|api| pokoin_api_common::RouteState::new(api, accounts_state))
    {
        Ok(route_state) => Router::new()
            .merge(pokoin_catalog_api::router(route_state.clone()))
            .merge(pokoin_search_api::router(route_state.clone()))
            .merge(pokoin_admin_api::router(route_state.clone()))
            .merge(pokoin_assistant_api::router(route_state)),
        Err(error) => {
            tracing::error!(domain = "routes", %error, "domain disabled");
            Router::new()
        }
    };

    let core = router(state.clone());
    let mut inner = core
        .merge(routes)
        .merge(accounts)
        .merge(commerce)
        .merge(external)
        .merge(system::router(state.clone()))
        .fallback(system::fallback)
        .layer(axum::extract::DefaultBodyLimit::max(
            pokoin_api_common::http::JSON_LIMIT_BYTES,
        ))
        .layer(axum::middleware::from_fn(
            pokoin_api_common::public_error::sanitize_layer,
        ));
    inner = inner.layer(axum::middleware::from_fn(body_validation::validate));
    // _http_security.prepareRequest + _route_limits: trusted client IP, preflight,
    // the authoritative CORS pass and the global route limits wrap every route.
    if let Some(api) = security_api {
        inner = inner.layer(axum::middleware::from_fn_with_state(
            api,
            security_middleware,
        ));
    }
    // Node normalised the path (trailing slash, `/api/x.js`, `:params` -> query)
    // before routing, so the normaliser wraps the whole router.
    let normalized =
        tower::Layer::layer(&axum::middleware::from_fn(system::normalize_request), inner);
    Router::new()
        .fallback_service(normalized)
        // A panicking handler answers 500 (logged with its path) instead of
        // unwinding the connection task.
        .layer(axum::middleware::from_fn(
            pokoin_api_common::panic::catch_panic,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state,
            request_log::log_request,
        ))
        .layer(axum::middleware::from_fn(http_cache::conditional))
}

async fn security_middleware(
    State(api): State<pokoin_api_common::ApiState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    pokoin_api_common::security::security_layer(api, req, next).await
}

/// The public edge (api.pokoin.com origin, `POKOIN_EDGE_BIND`, Pi :18079) and the
/// disk CDN (cdn.pokoin.com origin, `POKOIN_CDN_BIND`, Pi :18081). Both are off
/// unless their bind variable is set, so the binary can run beside the Node edge.
async fn spawn_edge_listeners(
    api: Router,
    servers: &mut tokio::task::JoinSet<()>,
    stopping: &tokio::sync::watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let env = |key: &str| std::env::var(key).ok().filter(|v| !v.trim().is_empty());
    let edge_bind = env("POKOIN_EDGE_BIND");
    let cdn_bind = env("POKOIN_CDN_BIND");
    // Bind every requested listener before announcing startup. A failed edge/CDN
    // must fail the service, so health can never claim a successful cutover.
    let mut listeners = Vec::new();
    if edge_bind.is_some() || cdn_bind.is_some() {
        let cdn = pokoin_edge::Cdn::start(pokoin_edge::CdnConfig::from_env()).await;
        if let Some(bind) = cdn_bind {
            let listener = tokio::net::TcpListener::bind(&bind).await?;
            listeners.push(("cdn", bind, listener, cdn.router()));
        }
        if let Some(bind) = edge_bind {
            let listener = tokio::net::TcpListener::bind(&bind).await?;
            let edge = pokoin_edge::edge_router(
                pokoin_edge::EdgeConfig::from_env(),
                api.clone(),
                cdn.router(),
            )
            .layer(axum::middleware::from_fn(http_cache::edge));
            listeners.push(("edge", bind, listener, edge));
        }
    }
    if let Some(bind) = env("POKOIN_CT_DEALS_BIND") {
        let listener = tokio::net::TcpListener::bind(&bind).await?;
        listeners.push(("ct-deals", bind, listener, ct_deals::router(api)));
    }
    for (name, bind, listener, app) in listeners {
        tracing::info!(phase="bind",listener=name,%bind,"startup");
        servers.spawn(serve_listener(name, listener, app, stopping.clone()));
    }
    Ok(())
}

fn lazy_pool(url: &str, max: u32) -> anyhow::Result<PgPool> {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(max)
        .acquire_timeout(Duration::from_secs(3))
        .connect_lazy(url)
        .map_err(Into::into)
}

fn build_external_router(
    read_db: &PgPool,
    write_db: &PgPool,
    api: Option<pokoin_api_common::ApiState>,
    accounts_firestore: Option<pokoin_accounts::Firestore>,
) -> anyhow::Result<Router> {
    use pokoin_external::firebase::{
        FirebaseJwksVerifier, FirestoreRest, FirestoreStore, TokenVerifier,
    };
    let project_id = std::env::var("FIREBASE_PROJECT_ID")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("FIREBASE_PROJECT_ID is not configured"))?;
    let firestore = FirestoreRest::from_env()
        .ok_or_else(|| anyhow::anyhow!("Firebase Admin credentials are not configured"))?;
    let db = pokoin_external::db::DbPools::lazy(read_db.clone(), write_db.clone());
    let firestore_arc: Arc<dyn FirestoreStore> = Arc::new(firestore);
    // Warm Pokémon PKP3 price book + Pokoin sold feed in the background so the
    // very first price-check / scan-price-comps request hits RAM immediately.
    let firestore_warm = firestore_arc.clone();
    tokio::spawn(async move {
        tokio::join!(
            async {
                let _ = pokoin_external::price_book::ct_asks("pokemon").await;
            },
            async {
                let _ = pokoin_external::pokoin_sold::recent_arc(firestore_warm).await;
            },
        );
    });
    let mut state = pokoin_external::DomainState::new(
        firestore_arc,
        Arc::new(FirebaseJwksVerifier::new(project_id)) as Arc<dyn TokenVerifier>,
        db,
        None,
    );
    // Without the accounts client there is no ownership writer to install, and
    // submit keeps failing closed exactly as before.
    if let Some(firestore) = accounts_firestore {
        state.scan_ownership = Arc::new(scan_ownership::AccountsScanOwnership::new(firestore))
            as Arc<dyn pokoin_external::scan_store::ScanOwnership>;
    }
    // Route limits (live CardTrader listings) count in the origin Redis.
    if let Some(api) = api {
        state = state.with_api_state(api);
    }
    Ok(pokoin_external::router(state))
}

fn fallback_router(paths: &[&str]) -> Router {
    paths.iter().fold(Router::new(), |router, path| {
        router.route(path, any(domain_unavailable))
    })
}

fn external_fallback_router() -> Router {
    fallback_router(&[
        "/api/cardtrader-connect",
        "/api/cardtrader-status",
        "/api/cardtrader-disconnect",
        "/api/cardtrader-import-dry-run",
        "/api/cardtrader-sync",
        "/api/cardtrader-sync-decisions",
        "/api/cardtrader-assets",
        "/api/cardtrader-zero",
        "/api/cardtrader-zero-sort",
        "/api/cardtrader-zero-pt-sort",
        "/api/cardtrader-clean-listings",
        "/api/cardtrader-webhook/{uid}",
        "/api/cardtrader-blueprint-listings",
        "/api/cardtrader-live-listings",
        "/api/cardtrader-daily-listings-refresh",
        "/api/cardtrader-game-ingest",
        "/api/powertools-connect",
        "/api/marketplace-pricing-strategies",
        "/api/marketplace-pricing-groups",
        "/api/marketplace-price-check",
        "/api/scan-price-comps",
        "/api/marketplace-cm-fetch",
        "/api/scan/identify",
        "/api/scan/identify-album",
        "/api/scan/print",
        "/api/scan/catalogs",
        "/api/scan/health",
        "/api/scan-batch",
        "/api/scan-pair",
        "/api/scan-phone",
        "/api/scan-session",
        "/api/scan-stream",
        "/api/user-photos/{kind}/{uid}/{file}",
        "/api/upload-profile-picture",
        "/api/remove-profile-picture",
        "/api/cache-google-profile-picture",
        "/api/cardtrader-redirect",
        "/api/tcgplayer-redirect",
        "/api/cardmarket-redirect",
        "/api/social-autopost",
        "/api/social-autopost/hot-card",
        "/api/social-post-agent",
        "/api/client-country",
    ])
}

fn commerce_fallback_router() -> Router {
    fallback_router(&[
        "/api/marketplace-listings",
        "/api/marketplace-listings-csv",
        "/api/marketplace-cart",
        "/api/marketplace-watchlist",
        "/api/marketplace-cart-sync",
        "/api/marketplace-recents",
        "/api/marketplace-event",
        "/api/marketplace-ux-event",
        "/api/marketplace-seller-shop",
        "/api/marketplace-seller-settings",
        "/api/seller-api-grants",
        "/api/cardrails/connector",
        "/api/seller-api/v1",
        "/api/marketplace-pricing-groups/apply",
        "/api/marketplace-price-drop-alerts",
        "/api/account-addresses",
        "/api/marketplace-shipping-options",
        "/api/marketplace-checkout-quote",
        "/api/marketplace-orders",
        "/api/marketplace-wallet-activity",
        "/api/marketplace-native-sales",
        "/api/stripe-connect-onboard",
        "/api/create-order-checkout-session",
        "/api/create-pkn-checkout-session",
        "/api/stripe-webhook",
        "/api/crypto-pkn-purchase/{action}",
        "/api/crypto-pkn-sale/{action}",
        "/api/wpkn-exchange/{action}",
        "/api/wpkn-pkn-quote",
        "/api/top-up-account-balance",
        "/api/transfer-account-balance",
        "/api/request-pkn-withdraw",
        "/api/unlock-silver",
        "/api/extension-download",
        "/api/money-request",
        "/api/earn-pkn",
        "/api/cardtrader-zero-pick",
        "/api/cardtrader-zero-picked",
    ])
}

async fn domain_unavailable() -> axum::response::Response {
    let mut response = (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(json!({"error": "Service temporarily unavailable."})),
    )
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}
