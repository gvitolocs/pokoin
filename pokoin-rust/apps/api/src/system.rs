//! System paths of the retired Node runtime (`oracle-api-server.js`):
//! liveness/readiness (`api/_pipeline_health.js`), the staging page, the
//! opt-in route manifest (`api-route-families.js`), the client contract, the
//! JSON 404, and Node's path normalisation (trailing slash, `/api/x.js`, path
//! params mirrored into the query).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use axum::{
    body::Body,
    extract::{Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode, Uri},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::get,
    Router,
};
use regex::Regex;
use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::AppState;

const MANIFEST: &str = include_str!("../fixtures/route-manifest.json");
const CONTRACT: &str = include_str!("../fixtures/client-contract.json");
const STAGING_HTML: &str = include_str!("../fixtures/staging.html");
const PROBE_TIMEOUT_DEFAULT_MS: u64 = 800;
const PROBE_TIMEOUT_MIN_MS: u64 = 200;
const PROBE_TIMEOUT_MAX_MS: u64 = 10_000;

const FAMILIES: [(&str, &str); 14] = [
    ("page-bff", "React page BFFs"),
    ("search", "Search"),
    ("card", "Card identity"),
    ("catalog", "Catalog / sets"),
    ("commerce", "Listings / cart / orders"),
    ("scan", "Scan Connect"),
    ("cardtrader", "CardTrader"),
    ("cardmarket", "Cardmarket"),
    ("auth", "Auth"),
    ("payments", "PKN / Stripe"),
    ("assistant", "Assistant"),
    ("social", "Social"),
    ("debug", "Debug / ops"),
    ("other", "Other"),
];

fn manifest() -> Vec<Value> {
    serde_json::from_str(MANIFEST).unwrap_or_default()
}

/// Number of routes the runtime hosts (`routeDefinitions.length`).
pub(crate) fn route_count() -> usize {
    manifest().len()
}

fn json(status: StatusCode, body: Value) -> Response {
    let mut response = (status, Body::from(body.to_string())).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}

fn service_name() -> String {
    std::env::var("POKOIN_API_SERVICE_NAME")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "pokoin-oracle-api".into())
}

/// `liveness()`.
pub(crate) async fn liveness() -> Response {
    json(
        StatusCode::OK,
        json!({"ok": true, "live": true, "service": service_name()}),
    )
}

/// `sanitizeCheckError(text)`.
fn sanitize_check_error(raw: &str) -> String {
    let raw = raw.trim();
    if raw.is_empty() {
        return "down".into();
    }
    let lower = raw.to_ascii_lowercase();
    if lower.contains("econnrefused") || lower.contains("connection refused") {
        return "econnrefused".into();
    }
    if lower.contains("etimedout") || lower.contains("timeout") || lower.contains("timed out") {
        return "timeout".into();
    }
    if lower.contains("enotfound")
        || lower.contains("eai_again")
        || lower.contains("failed to lookup")
    {
        return "unresolved".into();
    }
    if pokoin_api_common::public_error::is_pipeline_failure(raw) {
        return "down".into();
    }
    raw.chars().take(80).collect()
}

fn fail(text: impl std::fmt::Display) -> Value {
    json!({"ok": false, "error": sanitize_check_error(&text.to_string())})
}

/// `PIPELINE_HEALTH_TIMEOUT_MS`, clamped to 200-10000; unset, empty or unparsable uses the
/// Node default. The manifests set it (2000 on the api pods, 4000 on the CardTrader oracle),
/// so a variable the runtime ignores there is a probe that never times out.
fn parse_probe_timeout(raw: Option<&str>) -> Duration {
    let ms = raw
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(PROBE_TIMEOUT_DEFAULT_MS);
    Duration::from_millis(ms.clamp(PROBE_TIMEOUT_MIN_MS, PROBE_TIMEOUT_MAX_MS))
}

fn probe_timeout() -> Duration {
    parse_probe_timeout(std::env::var("PIPELINE_HEALTH_TIMEOUT_MS").ok().as_deref())
}

async fn probe_postgres(state: &AppState) -> Value {
    if state.config.database_url.is_none() {
        return json!({"ok": false, "error": "not_configured"});
    }
    let Some(pool) = state.db.read().await.clone() else {
        return fail("connection refused");
    };
    match tokio::time::timeout(
        probe_timeout(),
        sqlx::query_scalar::<_, i32>("SELECT 1 AS ok").fetch_one(&pool),
    )
    .await
    {
        Ok(Ok(v)) => json!({"ok": v == 1}),
        Ok(Err(error)) => fail(error),
        Err(_) => json!({"ok": false, "error": "timeout"}),
    }
}

fn redis_target() -> (String, u16) {
    let host = std::env::var("REDIS_HOST")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "127.0.0.1".into());
    let port = std::env::var("REDIS_PORT")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var("POKOIN_REDIS_PORT").ok())
        .and_then(|v| v.parse().ok())
        .unwrap_or(6380);
    (host, port)
}

/// Dedicated `PING` on its own socket, like `probeRedis()`.
async fn probe_redis() -> Value {
    let (host, port) = redis_target();
    let probe = async {
        let mut socket = tokio::net::TcpStream::connect((host.as_str(), port))
            .await
            .map_err(|e| e.to_string())?;
        socket
            .write_all(b"*1\r\n$4\r\nPING\r\n")
            .await
            .map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        let mut chunk = [0u8; 64];
        while !buf.contains(&b'\n') {
            let n = socket.read(&mut chunk).await.map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("closed".to_string());
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        Ok::<_, String>(
            String::from_utf8_lossy(&buf)
                .split("\r\n")
                .next()
                .unwrap_or("")
                .to_owned(),
        )
    };
    match tokio::time::timeout(probe_timeout(), probe).await {
        Ok(Ok(line)) if line == "+PONG" => json!({"ok": true}),
        Ok(Ok(_)) => json!({"ok": false, "error": "unexpected"}),
        Ok(Err(error)) => fail(error),
        Err(_) => json!({"ok": false, "error": "timeout"}),
    }
}

async fn probe_cdn(state: &AppState) -> Value {
    let url = std::env::var("POKOIN_CDN_HEALTH_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:18081/health".into());
    match tokio::time::timeout(probe_timeout(), state.http.get(&url).send()).await {
        Ok(Ok(response)) if response.status().is_success() => json!({"ok": true}),
        Ok(Ok(response)) => {
            json!({"ok": false, "error": format!("http_{}", response.status().as_u16())})
        }
        Ok(Err(error)) => fail(if error.is_connect() {
            "ECONNREFUSED".to_string()
        } else {
            error.to_string()
        }),
        Err(_) => json!({"ok": false, "error": "timeout"}),
    }
}

fn with(mut row: Value, extra: Value) -> Value {
    if let (Some(map), Value::Object(add)) = (row.as_object_mut(), extra) {
        for (k, v) in add {
            map.insert(k, v);
        }
    }
    row
}

/// The public Redis entry: probe result, role and cache, no connection details.
fn redis_check(probe: Value) -> Value {
    // Node reported its Redis cache counters here; the native runtime has none.
    with(probe, json!({"role": "required", "cache": null}))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct HostPressureThresholds {
    min_avail_mem_mb: Option<u64>,
    max_load_ratio: Option<f64>,
    max_mem_psi_avg10: Option<f64>,
}

impl HostPressureThresholds {
    fn from_env() -> Self {
        let env_u64 = |k: &str| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
                .filter(|&n| n > 0)
        };
        let env_f64 = |k: &str| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.trim().parse::<f64>().ok())
                .filter(|v| v.is_finite() && *v > 0.0)
        };
        Self {
            min_avail_mem_mb: env_u64("POKOIN_SHED_MIN_AVAIL_MEM_MB"),
            max_load_ratio: env_f64("POKOIN_SHED_MAX_LOAD_RATIO"),
            max_mem_psi_avg10: env_f64("POKOIN_SHED_MAX_MEM_PSI_AVG10"),
        }
    }

    fn is_active(&self) -> bool {
        self.min_avail_mem_mb.is_some()
            || self.max_load_ratio.is_some()
            || self.max_mem_psi_avg10.is_some()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct HostPressureSample {
    avail_mem_mb: Option<u64>,
    load_1m: Option<f64>,
    host_cpus: Option<usize>,
    mem_psi_avg10: Option<f64>,
}

fn parse_mem_available_mb(text: &str) -> Option<u64> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemAvailable:") {
            let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
            return Some(kb / 1024);
        }
    }
    None
}

fn parse_load_1m(text: &str) -> Option<f64> {
    let val: f64 = text.split_whitespace().next()?.parse().ok()?;
    val.is_finite().then_some(val)
}

fn parse_host_cpus(cpuinfo: &str) -> Option<usize> {
    let count = cpuinfo
        .lines()
        .filter(|line| {
            line.strip_prefix("processor")
                .is_some_and(|rest| rest.trim_start().starts_with(':'))
        })
        .count();
    (count > 0).then_some(count)
}

fn parse_mem_psi_avg10(text: &str) -> Option<f64> {
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("some ") {
            for token in rest.split_whitespace() {
                if let Some(raw) = token.strip_prefix("avg10=") {
                    let val: f64 = raw.parse().ok()?;
                    return val.is_finite().then_some(val);
                }
            }
        }
    }
    None
}

/// Recovery margins: the latch only releases once the host is comfortably back inside the
/// thresholds, so a metric sitting on a boundary cannot flap `/readyz` between 200 and 503
/// and make the Cloudflare LB drop an origin that is still serving.
const SHED_RECOVER_AVAIL_MARGIN_MB: u64 = 256;
const SHED_RECOVER_LOAD_RATIO_FACTOR: f64 = 0.85;
const SHED_RECOVER_MEM_PSI_FACTOR: f64 = 0.75;
/// A shed always lasts at least this long, even when the host already looks recovered.
const SHED_MIN_HOLD_MS: u64 = 30_000;
/// `0` means "never entered a shed"; the hold window is measured from the entry stamp.
const SHED_NEVER: u64 = 0;
/// One warning per minute, never one per request.
const WARN_INTERVAL_MS: u64 = 60_000;
/// The peer verdict is cached this long, so `/readyz` costs one peer request per 15 s.
const PEER_HEALTH_TTL_MS: u64 = 15_000;
/// Short on purpose: a dead peer must not hold `/readyz` open.
const PEER_HEALTH_TIMEOUT: Duration = Duration::from_millis(800);

static SHED_ACTIVE: AtomicBool = AtomicBool::new(false);
static SHED_ENTERED_AT_MS: AtomicU64 = AtomicU64::new(SHED_NEVER);
static PROC_WARN_AT: AtomicU64 = AtomicU64::new(0);
static PEER_WARN_AT: AtomicU64 = AtomicU64::new(0);

/// The cached verdict on the peer origin, when `POKOIN_SHED_PEER_HEALTH_URL` names one.
#[derive(Clone, Copy, Debug)]
struct PeerHealth {
    checked_at_ms: u64,
    healthy: bool,
}

static PEER_HEALTH: Mutex<Option<PeerHealth>> = Mutex::new(None);

fn monotonic_ms() -> u64 {
    static EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
    EPOCH
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}

/// True once per `interval_ms`: the throttle behind the two warnings below.
fn warn_due(stamp: &AtomicU64, interval_ms: u64, now_ms: u64) -> bool {
    if now_ms < stamp.load(Ordering::Relaxed) {
        return false;
    }
    stamp.store(now_ms.saturating_add(interval_ms), Ordering::Relaxed);
    true
}

fn peer_health_url() -> Option<String> {
    let raw = std::env::var("POKOIN_SHED_PEER_HEALTH_URL").ok();
    raw.filter(|v| !v.trim().is_empty())
}

/// Pure: suppress the shed only when this host would shed **and** the peer is known
/// unhealthy. An unknown peer (`None`) sheds exactly as before.
fn shed_suppression(would_shed: bool, peer_healthy: Option<bool>) -> Option<&'static str> {
    if would_shed && peer_healthy == Some(false) {
        Some("peer_unhealthy")
    } else {
        None
    }
}

fn peer_health_cached(now_ms: u64) -> Option<bool> {
    let guard = PEER_HEALTH.lock().ok()?;
    let health = guard.as_ref()?;
    if now_ms.saturating_sub(health.checked_at_ms) > PEER_HEALTH_TTL_MS {
        return None;
    }
    Some(health.healthy)
}

/// One peer request per `PEER_HEALTH_TTL_MS`, bounded by `PEER_HEALTH_TIMEOUT`. An
/// unreachable peer counts as unhealthy, which is the case this guard exists for.
async fn peer_health_refresh(state: &AppState, url: &str, now_ms: u64) {
    let request = state.http.get(url).send();
    let healthy = match tokio::time::timeout(PEER_HEALTH_TIMEOUT, request).await {
        Ok(Ok(response)) => response.status().is_success(),
        _ => false,
    };
    if let Ok(mut guard) = PEER_HEALTH.lock() {
        *guard = Some(PeerHealth {
            checked_at_ms: now_ms,
            healthy,
        });
    }
}

async fn peer_health_verdict(state: &AppState, url: &str, now_ms: u64) -> Option<bool> {
    if let Some(cached) = peer_health_cached(now_ms) {
        return Some(cached);
    }
    peer_health_refresh(state, url, now_ms).await;
    peer_health_cached(now_ms)
}

/// Reads the four `/proc` files behind the sample and names the ones that could not be
/// read, so a missing metric is logged instead of silently read as "healthy".
fn read_host_pressure() -> (HostPressureSample, Vec<&'static str>) {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok();
    let loadavg = std::fs::read_to_string("/proc/loadavg").ok();
    let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").ok();
    let pressure = std::fs::read_to_string("/proc/pressure/memory").ok();
    let mut unreadable: Vec<&'static str> = Vec::new();
    if meminfo.is_none() {
        unreadable.push("/proc/meminfo");
    }
    if loadavg.is_none() {
        unreadable.push("/proc/loadavg");
    }
    if cpuinfo.is_none() {
        unreadable.push("/proc/cpuinfo");
    }
    if pressure.is_none() {
        unreadable.push("/proc/pressure/memory");
    }
    let avail_mem_mb = meminfo.as_deref().and_then(parse_mem_available_mb);
    let load_1m = loadavg.as_deref().and_then(parse_load_1m);
    let host_cpus = cpuinfo
        .as_deref()
        .and_then(parse_host_cpus)
        .or_else(|| std::thread::available_parallelism().ok().map(usize::from));
    let mem_psi_avg10 = pressure.as_deref().and_then(parse_mem_psi_avg10);
    let sample = HostPressureSample {
        avail_mem_mb,
        load_1m,
        host_cpus,
        mem_psi_avg10,
    };
    (sample, unreadable)
}

/// `load_1m / cpus`, rounded the way the row prints it.
fn host_load_ratio(sample: &HostPressureSample) -> Option<f64> {
    match (sample.load_1m, sample.host_cpus) {
        (Some(load), Some(cpus)) if cpus > 0 => Some((load / cpus as f64 * 100.0).round() / 100.0),
        _ => None,
    }
}

/// The reasons the host is over its thresholds right now.
fn shed_reasons(
    sample: &HostPressureSample,
    thresholds: &HostPressureThresholds,
) -> Vec<&'static str> {
    let load_ratio = host_load_ratio(sample);
    let mut reasons: Vec<&'static str> = Vec::new();
    if let (Some(min_mb), Some(avail_mb)) = (thresholds.min_avail_mem_mb, sample.avail_mem_mb) {
        if avail_mb < min_mb {
            reasons.push("low_mem");
        }
    }
    if let (Some(max_ratio), Some(ratio)) = (thresholds.max_load_ratio, load_ratio) {
        if ratio > max_ratio {
            reasons.push("high_load");
        }
    }
    if let (Some(max_psi), Some(psi)) = (thresholds.max_mem_psi_avg10, sample.mem_psi_avg10) {
        if psi > max_psi {
            reasons.push("high_mem_psi");
        }
    }
    reasons
}

/// Comfortably recovered: every threshold that could be measured is back inside its
/// recovery margin. A threshold whose `/proc` file is unreadable never counts as measured,
/// so a missing metric cannot release the latch on its own.
fn shed_recovered(sample: &HostPressureSample, thresholds: &HostPressureThresholds) -> bool {
    let load_ratio = host_load_ratio(sample);
    let mut measured = 0;
    let mut recovered = 0;
    if let (Some(min_mb), Some(avail_mb)) = (thresholds.min_avail_mem_mb, sample.avail_mem_mb) {
        measured += 1;
        if avail_mb >= min_mb.saturating_add(SHED_RECOVER_AVAIL_MARGIN_MB) {
            recovered += 1;
        }
    }
    if let (Some(max_ratio), Some(ratio)) = (thresholds.max_load_ratio, load_ratio) {
        measured += 1;
        if ratio <= max_ratio * SHED_RECOVER_LOAD_RATIO_FACTOR {
            recovered += 1;
        }
    }
    if let (Some(max_psi), Some(psi)) = (thresholds.max_mem_psi_avg10, sample.mem_psi_avg10) {
        measured += 1;
        if psi <= max_psi * SHED_RECOVER_MEM_PSI_FACTOR {
            recovered += 1;
        }
    }
    measured > 0 && recovered == measured
}

/// Pure latch step: entering needs a breach, leaving needs recovery **and** the hold
/// window to have passed. `shedding` is the state from the previous call.
fn shed_transition(shedding: bool, breach: bool, recovered: bool, hold_passed: bool) -> bool {
    if shedding {
        !recovered || !hold_passed
    } else {
        breach
    }
}

fn shed_hold_passed(entered_at_ms: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(entered_at_ms) >= SHED_MIN_HOLD_MS
}

/// Reads the latch, applies `shed_transition`, and stamps the entry time when it flips.
fn shed_latch_step(breach: bool, recovered: bool, now_ms: u64) -> bool {
    let shedding = SHED_ACTIVE.load(Ordering::Relaxed);
    let entered_at = SHED_ENTERED_AT_MS.load(Ordering::Relaxed);
    let hold_passed = shed_hold_passed(entered_at, now_ms);
    let next = shed_transition(shedding, breach, recovered, hold_passed);
    if next != shedding {
        SHED_ENTERED_AT_MS.store(if next { now_ms } else { SHED_NEVER }, Ordering::Relaxed);
        SHED_ACTIVE.store(next, Ordering::Relaxed);
    }
    next
}

/// The `checks.host` row for one readiness call: the sample, the latch state, and the peer
/// verdict. A suppressed shed answers 200 while the other origin is known down, so the LB
/// pool never loses both origins and every request 502s instead of one origin shedding.
async fn host_pressure_check(state: &AppState, thresholds: &HostPressureThresholds) -> Value {
    let now_ms = monotonic_ms();
    let (sample, unreadable) = read_host_pressure();
    let shedding = shed_latch_step(
        !shed_reasons(&sample, thresholds).is_empty(),
        shed_recovered(&sample, thresholds),
        now_ms,
    );
    let peer_url = peer_health_url();
    let peer_healthy = match peer_url.as_deref() {
        Some(url) => peer_health_verdict(state, url, now_ms).await,
        None => None,
    };
    let suppressed = shed_suppression(shedding, peer_healthy);
    if shedding && !unreadable.is_empty() && warn_due(&PROC_WARN_AT, WARN_INTERVAL_MS, now_ms) {
        tracing::warn!(paths = ?unreadable, "host pressure: /proc read failed while shedding");
    }
    if suppressed.is_some() && warn_due(&PEER_WARN_AT, WARN_INTERVAL_MS, now_ms) {
        tracing::warn!("host pressure: shed suppressed, the peer origin is unhealthy");
    }
    let shed = shedding && suppressed.is_none();
    let mut row = evaluate_host_pressure(&sample, thresholds, shed);
    if let Some(why) = suppressed {
        row = with(row, json!({"suppressed": why}));
    }
    row
}

/// The `checks.host` row for one sample. `shedding` is the latch state, not the raw
/// threshold comparison: the two differ while the host sits in the recovery band, and the
/// row has to report what the LB is actually told.
fn evaluate_host_pressure(
    sample: &HostPressureSample,
    thresholds: &HostPressureThresholds,
    shedding: bool,
) -> Value {
    if !thresholds.is_active() {
        return json!({"ok": true, "role": "off", "shed": false});
    }
    let load_ratio = host_load_ratio(sample);
    let reasons = shed_reasons(sample, thresholds);
    let mut row = Map::new();
    row.insert("ok".into(), Value::Bool(!shedding));
    row.insert("role".into(), json!("required"));
    row.insert("shed".into(), Value::Bool(shedding));
    if shedding {
        row.insert("error".into(), json!("host_pressure"));
    }
    if let Some(mb) = sample.avail_mem_mb {
        row.insert("availMemMb".into(), json!(mb));
    }
    if let Some(load) = sample.load_1m {
        row.insert("load1m".into(), json!((load * 100.0).round() / 100.0));
    }
    if let Some(cpus) = sample.host_cpus {
        row.insert("cpus".into(), json!(cpus));
    }
    if let Some(ratio) = load_ratio {
        row.insert("loadRatio".into(), json!(ratio));
    }
    if let Some(psi) = sample.mem_psi_avg10 {
        row.insert("memPsi10".into(), json!((psi * 100.0).round() / 100.0));
    }
    if !reasons.is_empty() {
        row.insert("reasons".into(), json!(reasons));
    }
    Value::Object(row)
}

async fn readiness_inner(state: AppState, check_host: bool) -> Response {
    let (postgres, redis, cdn) =
        tokio::join!(probe_postgres(&state), probe_redis(), probe_cdn(&state));
    let skip: Vec<String> = std::env::var("PIPELINE_HEALTH_SKIP")
        .unwrap_or_default()
        .split(',')
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect();
    let ok_of = |row: &Value| row.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let mut checks = Map::new();
    checks.insert(
        "postgres".into(),
        with(postgres.clone(), json!({"role": "required"})),
    );
    checks.insert("redis".into(), redis_check(redis.clone()));
    checks.insert("cdn".into(), with(cdn, json!({"role": "degraded"})));

    let mut ok = (skip.iter().any(|s| s == "postgres") || ok_of(&postgres))
        && (skip.iter().any(|s| s == "redis") || ok_of(&redis));

    if check_host {
        let thresholds = HostPressureThresholds::from_env();
        if thresholds.is_active() {
            let host = host_pressure_check(&state, &thresholds).await;
            if !skip.iter().any(|s| s == "host") && !ok_of(&host) {
                ok = false;
            }
            checks.insert("host".into(), host);
        }
    }

    let body = json!({
        "ok": ok,
        "ready": ok,
        "service": service_name(),
        "checks": Value::Object(checks),
        "retired": ["meili"],
        "routes": route_count(),
    });
    json(
        if ok {
            StatusCode::OK
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        },
        body,
    )
}

/// `readiness()` + `routes` count, 200 when Postgres, Redis, and (when configured)
/// host pressure are within thresholds. Used by Cloudflare LB (`/readyz`) and uptime probes.
pub(crate) async fn readiness(State(state): State<AppState>) -> Response {
    readiness_inner(state, true).await
}

/// Kubernetes pod-local readiness probe (`/k8s/readyz`): checks Postgres and Redis only
/// so overflow host-pressure shedding drains traffic at Cloudflare LB without flipping
/// k3s pods unready or firing false-positive outage alerts.
pub(crate) async fn pod_readiness(State(state): State<AppState>) -> Response {
    readiness_inner(state, false).await
}

/// `stagingMarketplaceHtml(host)`.
fn staging_html(host: &str) -> String {
    let safe: String = host
        .chars()
        .filter(|c| !matches!(c, '<' | '>' | '"' | '\'' | '&'))
        .collect();
    let safe = if safe.is_empty() {
        "api.pokoin.com".to_owned()
    } else {
        safe
    };
    let families = FAMILIES
        .iter()
        .map(|(id, title)| format!("<li><code>{id}</code> — {title}</li>"))
        .collect::<Vec<_>>()
        .join("\n      ");
    STAGING_HTML
        .replace("__FAMILIES__", &families)
        .replace("__HOST__", &safe)
}

async fn staging(headers: HeaderMap) -> Response {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("api.pokoin.com");
    let mut response = (StatusCode::OK, Body::from(staging_html(host))).into_response();
    let h = response.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `familyForPath(path)`.
pub(crate) fn family_for_path(path: &str) -> &'static str {
    static RULES: std::sync::OnceLock<Vec<(Regex, &'static str)>> = std::sync::OnceLock::new();
    let rules = RULES.get_or_init(|| {
        [
            (r"/api/marketplace-(home|search|card|expansion)-page(?:\.js)?$|/api/marketplace-portfolio(?:\.js)?$", "page-bff"),
            (r"suggest|autocomplete|searchbar|search-candidates|extension-card-search|/api/marketplace-cards(?:\.js)?$", "search"),
            (r"marketplace-card-(url|shortlink|seo|sales|last-median|cheapest|versions)|marketplace-version-set", "card"),
            (r"/api/scan-(session|pair|phone|batch|stream)(?:\.js)?$", "scan"),
            (r"cardtrader|/api/ingest", "cardtrader"),
            (r"cardmarket", "cardmarket"),
            (r"listings|marketplace-cart|marketplace-orders|marketplace-wallet-activity|watchlist|marketplace-recents|marketplace-event", "commerce"),
            (r"auth-login|account-me|change-display-name|user-current-page|cache-google|ensure-username|cardrails-(authorize|token|membership)", "auth"),
            (r"stripe|create-pkn|crypto-pkn|earn-pkn|top-up|wpkn|bitcoin", "payments"),
            (r"trainingai", "assistant"),
            (r"social", "social"),
            (r"debug|flutter-debug|image-log", "debug"),
            (r"expansion|artist|hot-blueprint|limitless|competitive", "catalog"),
        ]
        .into_iter()
        .map(|(re, id)| (Regex::new(re).expect("valid family regex"), id))
        .collect()
    });
    rules
        .iter()
        .find(|(re, _)| re.is_match(path))
        .map(|(_, id)| *id)
        .unwrap_or("other")
}

fn route_rows(family_filter: &str) -> Vec<Value> {
    manifest()
        .into_iter()
        .map(|row| {
            let path = row
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let mut out = Map::new();
            for key in ["path", "methods", "file", "purpose"] {
                out.insert(key.into(), row.get(key).cloned().unwrap_or(Value::Null));
            }
            out.insert("family".into(), json!(family_for_path(&path)));
            Value::Object(out)
        })
        .filter(|row| family_filter.is_empty() || row["family"] == family_filter)
        .collect()
}

fn families_value() -> Value {
    Value::Array(
        FAMILIES
            .iter()
            .map(|(id, title)| json!({"id": id, "title": title}))
            .collect(),
    )
}

/// `groupRoutes(routes)`.
fn group_routes(routes: &[Value]) -> Value {
    Value::Array(
        FAMILIES
            .iter()
            .filter_map(|(id, title)| {
                let members: Vec<Value> = routes
                    .iter()
                    .filter(|r| r["family"] == *id)
                    .cloned()
                    .collect();
                (!members.is_empty()).then(|| json!({"id": id, "title": title, "routes": members}))
            })
            .collect(),
    )
}

/// `/api/__routes` — only when `POKOIN_EXPOSE_ROUTE_MANIFEST=1`, else the plain 404.
async fn routes(uri: Uri) -> Response {
    if !pokoin_api_common::security::route_manifest_enabled() {
        return not_found().await;
    }
    let q = pokoin_api_common::http::Query::from_uri(&uri);
    let family = q.search_param("family").unwrap_or("").trim().to_owned();
    let rows = route_rows(&family);
    if q.search_param("group") == Some("1") || q.search_param("grouped") == Some("1") {
        return json(
            StatusCode::OK,
            json!({"count": rows.len(), "families": group_routes(&rows)}),
        );
    }
    json(
        StatusCode::OK,
        json!({"count": rows.len(), "families": families_value(), "routes": rows}),
    )
}

async fn contract() -> Response {
    json(
        StatusCode::OK,
        serde_json::from_str(CONTRACT).unwrap_or_else(|_| json!({})),
    )
}

pub(crate) fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(staging))
        .route("/marketplace", get(staging))
        .route("/livez", get(liveness))
        .route("/api/livez", get(liveness))
        .route("/readyz", get(readiness))
        .route("/api/readyz", get(readiness))
        .route("/k8s/readyz", get(pod_readiness))
        .route("/api/k8s/readyz", get(pod_readiness))
        .route("/healthz", get(readiness))
        .route("/api/healthz", get(readiness))
        .route("/api/__routes", get(routes))
        .route("/api/__contract", get(contract))
        .with_state(state)
}

/// Node: `sendJson(res, 404, { error: 'API route not found.' })`.
pub(crate) async fn fallback(uri: Uri) -> Response {
    if uri.path().starts_with("/api/") || uri.path() == "/api" {
        return not_found().await;
    }
    let mut response = Response::new(axum::body::Body::empty());
    *response.status_mut() = StatusCode::NOT_FOUND;
    response.headers_mut().insert(
        "cache-control",
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    response
}

pub(crate) async fn not_found() -> Response {
    json(
        StatusCode::NOT_FOUND,
        json!({"error": "API route not found."}),
    )
}

/// `normalizePathname` + the `.js` alias of `routeForPathname`.
fn normalize_path(path: &str) -> String {
    let mut out = if path.len() > 1 && path.ends_with('/') {
        path[..path.len() - 1].to_owned()
    } else {
        path.to_owned()
    };
    if out.starts_with("/api/")
        && out.ends_with(".js")
        && manifest_match(&out[..out.len() - 3]).is_some()
        && manifest_match(&out).is_none()
    {
        out.truncate(out.len() - 3);
    }
    out
}

/// The manifest route matching `path` and its `:param` values (decoded).
fn manifest_match(path: &str) -> Option<Vec<(String, String)>> {
    let actual: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    for row in manifest() {
        let Some(pattern) = row.get("path").and_then(Value::as_str) else {
            continue;
        };
        let expected: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
        if expected.len() != actual.len() {
            continue;
        }
        let mut params = Vec::new();
        let mut matched = true;
        for (want, got) in expected.iter().zip(&actual) {
            if let Some(name) = want.strip_prefix(':') {
                let value = percent_encoding::percent_decode_str(got)
                    .decode_utf8_lossy()
                    .into_owned();
                params.push((name.to_owned(), value));
            } else if want != got {
                matched = false;
                break;
            }
        }
        if matched {
            return Some(params);
        }
    }
    None
}

/// Applied around the whole router (before routing).
pub(crate) async fn normalize_request(mut request: Request, next: Next) -> Response {
    let original = request.uri().clone();
    let path = normalize_path(original.path());
    let mut query = original.query().unwrap_or("").to_owned();
    if let Some(params) = manifest_match(&path) {
        let existing = pokoin_api_common::http::Query::parse(&query);
        let mut extra: Vec<(String, String)> = params
            .into_iter()
            .filter(|(k, v)| !v.is_empty() && !existing.has(k))
            .collect();
        // addLegacyActionQuery: `action` is already one of the params when the route has it.
        extra.dedup_by(|a, b| a.0 == b.0);
        if !extra.is_empty() {
            let encoded = serde_urlencoded::to_string(&extra).unwrap_or_default();
            query = if query.is_empty() {
                encoded
            } else {
                format!("{query}&{encoded}")
            };
        }
    }
    if path != original.path() || query != original.query().unwrap_or("") {
        let target = if query.is_empty() {
            path
        } else {
            format!("{path}?{query}")
        };
        if let Ok(uri) = target.parse() {
            *request.uri_mut() = uri;
        }
    }
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_metrics() {
        let meminfo = "MemTotal:       16093312 kB
MemFree:         2000000 kB
MemAvailable:    2097152 kB
";
        assert_eq!(parse_mem_available_mb(meminfo), Some(2048));
        assert_eq!(
            parse_load_1m(
                "12.34 9.10 5.01 3/420 99999
"
            ),
            Some(12.34)
        );
        let cpuinfo = "processor	: 0
model name	: x

processor	: 1
processor : 2
";
        assert_eq!(parse_host_cpus(cpuinfo), Some(3));
        let psi = "some avg10=14.25 avg60=8.00 avg300=2.10 total=12345
full avg10=1.50 avg60=0.40 avg300=0.10 total=999
";
        assert_eq!(parse_mem_psi_avg10(psi), Some(14.25));
    }

    #[test]
    fn unconfigured_thresholds_never_shed() {
        let sample = HostPressureSample {
            avail_mem_mb: Some(128),
            load_1m: Some(99.0),
            host_cpus: Some(8),
            mem_psi_avg10: Some(80.0),
        };
        let row = evaluate_host_pressure(&sample, &HostPressureThresholds::default(), false);
        assert_eq!(row["ok"], Value::Bool(true));
        assert_eq!(row["shed"], Value::Bool(false));
        assert_eq!(row["role"], json!("off"));
    }

    #[test]
    fn healthy_overflow_host_passes() {
        let sample = HostPressureSample {
            avail_mem_mb: Some(7200),
            load_1m: Some(2.4),
            host_cpus: Some(8),
            mem_psi_avg10: Some(1.2),
        };
        let thresholds = HostPressureThresholds {
            min_avail_mem_mb: Some(1536),
            max_load_ratio: Some(1.5),
            max_mem_psi_avg10: Some(25.0),
        };
        let row = evaluate_host_pressure(&sample, &thresholds, false);
        assert_eq!(row["ok"], Value::Bool(true));
        assert_eq!(row["shed"], Value::Bool(false));
        assert_eq!(row["availMemMb"], json!(7200));
        assert_eq!(row["loadRatio"], json!(0.3));
        assert!(row.get("reasons").is_none());
    }

    #[test]
    fn stressed_overflow_host_sheds_with_reasons() {
        let sample = HostPressureSample {
            avail_mem_mb: Some(602),
            load_1m: Some(18.0),
            host_cpus: Some(8),
            mem_psi_avg10: Some(42.5),
        };
        let thresholds = HostPressureThresholds {
            min_avail_mem_mb: Some(1536),
            max_load_ratio: Some(1.5),
            max_mem_psi_avg10: Some(25.0),
        };
        let row = evaluate_host_pressure(&sample, &thresholds, true);
        assert_eq!(row["ok"], Value::Bool(false));
        assert_eq!(row["shed"], Value::Bool(true));
        assert_eq!(row["error"], json!("host_pressure"));
        assert_eq!(
            row["reasons"],
            json!(["low_mem", "high_load", "high_mem_psi"])
        );
    }

    #[test]
    fn probe_timeout_env_is_clamped() {
        // Unset, empty and unparsable all fall back to the Node default.
        assert_eq!(parse_probe_timeout(None), Duration::from_millis(800));
        assert_eq!(parse_probe_timeout(Some("")), Duration::from_millis(800));
        assert_eq!(parse_probe_timeout(Some("  ")), Duration::from_millis(800));
        assert_eq!(
            parse_probe_timeout(Some("garbage")),
            Duration::from_millis(800)
        );
        assert_eq!(parse_probe_timeout(Some("-5")), Duration::from_millis(800));
        // What the manifests actually set, and the clamp at both ends.
        assert_eq!(
            parse_probe_timeout(Some("2000")),
            Duration::from_millis(2000)
        );
        assert_eq!(
            parse_probe_timeout(Some(" 4000 ")),
            Duration::from_millis(4000)
        );
        assert_eq!(parse_probe_timeout(Some("0")), Duration::from_millis(200));
        assert_eq!(parse_probe_timeout(Some("1")), Duration::from_millis(200));
        assert_eq!(
            parse_probe_timeout(Some("999999")),
            Duration::from_millis(10_000)
        );
    }

    #[test]
    fn shed_latch_holds_inside_the_recovery_band() {
        let thresholds = HostPressureThresholds {
            min_avail_mem_mb: Some(1536),
            max_load_ratio: Some(1.5),
            max_mem_psi_avg10: Some(25.0),
        };
        let stressed = HostPressureSample {
            avail_mem_mb: Some(602),
            load_1m: Some(18.0),
            host_cpus: Some(8),
            mem_psi_avg10: Some(42.5),
        };
        assert_eq!(
            shed_reasons(&stressed, &thresholds),
            vec!["low_mem", "high_load", "high_mem_psi"]
        );
        assert!(!shed_recovered(&stressed, &thresholds));
        // Entering the shed needs a breach.
        assert!(shed_transition(false, true, false, false));
        // Boundary noise: every reason is gone, but nothing is comfortably recovered, so
        // the latch stays in and `/readyz` keeps answering 503 instead of flapping.
        let edge = HostPressureSample {
            avail_mem_mb: Some(1600),
            load_1m: Some(12.0),
            host_cpus: Some(8),
            mem_psi_avg10: Some(20.0),
        };
        assert!(shed_reasons(&edge, &thresholds).is_empty());
        assert!(!shed_recovered(&edge, &thresholds));
        assert!(shed_transition(true, false, false, true));
        // Comfortably recovered and past the hold window: the latch releases.
        let calm = HostPressureSample {
            avail_mem_mb: Some(1800),
            load_1m: Some(1.2),
            host_cpus: Some(8),
            mem_psi_avg10: Some(2.0),
        };
        assert!(shed_reasons(&calm, &thresholds).is_empty());
        assert!(shed_recovered(&calm, &thresholds));
        assert!(shed_transition(true, false, true, false));
        assert!(!shed_transition(true, false, true, true));
        assert!(!shed_transition(false, false, true, true));
    }

    #[test]
    fn shed_hold_window_is_measured_from_the_entry() {
        assert!(!shed_hold_passed(SHED_NEVER, 0));
        assert!(!shed_hold_passed(1_000, 30_999));
        assert!(shed_hold_passed(1_000, 31_000));
    }

    #[test]
    fn peer_unhealthy_suppresses_the_shed() {
        // Only a known-unhealthy peer suppresses; unknown (`None`) sheds as before.
        assert_eq!(shed_suppression(true, Some(false)), Some("peer_unhealthy"));
        assert_eq!(shed_suppression(true, Some(true)), None);
        assert_eq!(shed_suppression(true, None), None);
        assert_eq!(shed_suppression(false, Some(false)), None);
    }

    #[test]
    fn a_suppressed_shed_answers_ok_and_names_the_peer() {
        let sample = HostPressureSample {
            avail_mem_mb: Some(602),
            load_1m: Some(18.0),
            host_cpus: Some(8),
            mem_psi_avg10: Some(42.5),
        };
        let thresholds = HostPressureThresholds {
            min_avail_mem_mb: Some(1536),
            max_load_ratio: Some(1.5),
            max_mem_psi_avg10: Some(25.0),
        };
        let row = with(
            evaluate_host_pressure(&sample, &thresholds, false),
            json!({"suppressed": "peer_unhealthy"}),
        );
        assert_eq!(row["ok"], Value::Bool(true));
        assert_eq!(row["shed"], Value::Bool(false));
        assert!(row.get("error").is_none());
        assert_eq!(row["suppressed"], json!("peer_unhealthy"));
        assert_eq!(
            row["reasons"],
            json!(["low_mem", "high_load", "high_mem_psi"])
        );
    }
}
