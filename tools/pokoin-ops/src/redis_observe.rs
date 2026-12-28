//! `redis-observe`: one JSONL row per run sampling the Pi's Redis, its marketplace typeahead and
//! the API journal. Replaces `/usr/local/sbin/pokoin-redis-observe.py`.
//!
//! The Python observer ran `journalctl --since <ts in state.json>` with `capture_output=True`.
//! When its state file went stale (Dec 12) the window grew to 16 days, the captured output grew
//! to ~3.9 GB on a 3.7 GB host, and the kernel's global OOM killer fired every 15 minutes. Two
//! bounds make that unrepresentable here, and both come from the verified `ops_policy`:
//!
//! - the window is clamped to `--max-lookback-secs`, so a dead observer cannot widen it;
//! - the journal is *streamed* line by line against a byte budget (`--max-journal-bytes`), the
//!   child is killed the moment the budget is spent, and no log buffer outlives one line.
//!
//! Every other read is bounded too: one `/proc/meminfo` parse in-process (no `free -m`
//! subprocess), a byte cap per HTTP response, and a capped row count on the JSONL log itself.

use crate::{health, ops_policy, sys};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const DEFAULT_LOG: &str = "/var/log/pokoin-redis-observe.jsonl";
pub const DEFAULT_STATE: &str = "/var/lib/pokoin-redis-observe/state.json";
pub const DEFAULT_SUGGEST_URL: &str = "http://127.0.0.1:18082/api/marketplace-suggest?limit=20&q=";
pub const DEFAULT_REDIS_CONTAINER: &str = "pokoin-redis";
pub const DEFAULT_MAX_LOOKBACK_SECS: u64 = 3600;
pub const DEFAULT_MAX_JOURNAL_BYTES: u64 = 33_554_432;

/// The hard ceiling of `--max-lookback-secs`: one hour of journal, never a 16-day window.
pub const MAX_LOOKBACK_SECS: u64 = 3600;
/// Hard ceiling of `--max-journal-bytes`: 32 MiB, so an operator flag cannot defeat the scan cap.
pub const MAX_JOURNAL_BYTES: u64 = DEFAULT_MAX_JOURNAL_BYTES;
/// Per-probe HTTP timeout and total wall-clock budget for all suggest + burst probes combined,
/// leaving headroom to flush JSONL + `state.json` well inside systemd's `TimeoutStartSec=45s`.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
pub const PROBE_BUDGET: Duration = Duration::from_secs(25);
/// Bytes read from one suggest response before it is refused (the real payload is ~10 KB).
pub const MAX_SUGGEST_BODY_BYTES: u64 = 262_144;
/// Newest JSONL rows kept; older ones are dropped by the run that finds them.
pub const MAX_LOG_ROWS: usize = 5_000;

/// (query, needle): the needle must come back in `groups` for the query to count as a hit.
pub const QUERIES: [(&str, &str); 15] = [
    ("charizard", "charizard"),
    ("pikachu", "pikachu"),
    ("pika", "pikachu"),
    ("chari", "charizard"),
    ("charziard", "charizard"),
    ("pikahcu", "pikachu"),
    ("umbrean", "umbreon"),
    ("Umbreon", "umbreon"),
    ("professor's research", "professor"),
    ("base set charizard", "charizard"),
    ("evolutions mewtwo", "mewtwo"),
    ("celebrations charizard", "charizard"),
    ("4/102", "4/102"),
    ("charizard 4/102", "4/102"),
    ("061/198", "061"),
];

/// One keystroke at a time, the way the header typeahead actually asks.
pub const BURST: [&str; 6] = ["p", "pi", "pik", "pika", "pikac", "pikachu"];

pub const JOURNAL_UNITS: [&str; 2] = ["pokoin-rust-api.service", "pokoin-oracle-api.service"];
pub const JOURNAL_NEEDLES: [&str; 3] = ["timeout", "econnrefused", "redis search"];
pub const INFO_SECTIONS: [&str; 4] = ["memory", "stats", "cpu", "server"];
pub const DELTA_UNIT: &str = "pokoin-meili-marketplace-delta.service";
pub const DELTA_LINES: &str = "8";

/// `pokoin-ops redis-observe`, every option with its Pi default.
#[derive(Debug, Clone, clap::Args)]
pub struct Opts {
    #[arg(long, value_name = "PATH", default_value = DEFAULT_LOG)]
    pub log: PathBuf,
    #[arg(long, value_name = "PATH", default_value = DEFAULT_STATE)]
    pub state: PathBuf,
    #[arg(long, value_name = "URL", default_value = DEFAULT_SUGGEST_URL)]
    pub suggest_url: String,
    #[arg(long, value_name = "NAME", default_value = DEFAULT_REDIS_CONTAINER)]
    pub redis_container: String,
    /// Oldest journal entry to read; capped at one hour, so a stale state file cannot widen it.
    #[arg(long, value_name = "SECS", default_value_t = DEFAULT_MAX_LOOKBACK_SECS)]
    pub max_lookback_secs: u64,
    /// Bytes of journal this run may read before it stops and kills journalctl.
    #[arg(long, value_name = "BYTES", default_value_t = DEFAULT_MAX_JOURNAL_BYTES)]
    pub max_journal_bytes: u64,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            log: PathBuf::from(DEFAULT_LOG),
            state: PathBuf::from(DEFAULT_STATE),
            suggest_url: DEFAULT_SUGGEST_URL.to_string(),
            redis_container: DEFAULT_REDIS_CONTAINER.to_string(),
            max_lookback_secs: DEFAULT_MAX_LOOKBACK_SECS,
            max_journal_bytes: DEFAULT_MAX_JOURNAL_BYTES,
        }
    }
}

/// What the last run recorded; the fields `pokoin-redis-observe.py` wrote, plus nothing else.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub ts: u64,
    #[serde(default)]
    pub ts_iso: String,
    #[serde(default)]
    pub hits: u64,
    #[serde(default)]
    pub misses: u64,
    #[serde(default)]
    pub commands: u64,
    #[serde(default)]
    pub cpu: f64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize)]
pub struct JournalCounts {
    pub lines: u64,
    pub scanned_bytes: u64,
    pub timeout: u64,
    pub econnrefused: u64,
    pub redis_search: u64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize)]
pub struct HostMem {
    pub pi_available_mb: u64,
    pub pi_used_mb: u64,
    pub swap_used_mb: u64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Serialize)]
pub struct Percentiles {
    pub p50_ms: Option<u64>,
    pub p95_ms: Option<u64>,
    pub p99_ms: Option<u64>,
}

/// One suggest request: its latency, what came back, and whether the expected card did.
#[derive(Debug, Clone, Serialize)]
pub struct Probe {
    pub q: String,
    pub needle: String,
    pub ok: bool,
    pub recalled: bool,
    pub groups: usize,
    pub ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub err: Option<String>,
}

/// Everything one run measured, before it becomes a row.
#[derive(Debug, Default)]
pub struct Observation {
    pub now: u64,
    pub prev_ts: u64,
    pub since_ts: u64,
    pub lookback_secs: u64,
    pub max_journal_bytes: u64,
    pub probes: Vec<Probe>,
    pub burst: Vec<Probe>,
    pub redis: Map<String, Value>,
    pub redis_err: Vec<String>,
    pub mem: HostMem,
    pub journal: JournalCounts,
    pub journal_capped: bool,
    pub delta_ok: bool,
    pub delta: String,
}

// -----------------------------------------------------------------------------------------------
// Pure helpers
// -----------------------------------------------------------------------------------------------

/// RFC 3986 percent-encoding of a query value: only `ALPHA / DIGIT / "-" / "." / "_" / "~"` pass
/// through, so `'`, space and `/` become `%27`, `%20`, `%2F`. No new dependency, no panic path.
pub fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The suggest URL of one query. `base` already carries `?...&q=`, so only the value is encoded.
pub fn suggest_url(base: &str, query: &str) -> String {
    format!("{}{}", base, percent_encode(query))
}

/// The oldest journal entry this run may read, whatever `state.json` claims.
pub fn scan_since(prev: &State, now: u64, max_lookback_secs: u64) -> u64 {
    ops_policy::bounded_lookback_since(now, prev.ts, max_lookback_secs)
}

/// `MemTotal`/`MemAvailable`/`SwapTotal`/`SwapFree` of /proc/meminfo, in MiB. Missing keys read 0,
/// and every subtraction saturates, so a malformed file cannot go negative.
pub fn meminfo_mb(text: &str) -> HostMem {
    let kb = |key: &str| -> u64 {
        text.lines()
            .find_map(|l| l.split_once(':').filter(|(k, _)| *k == key))
            .and_then(|(_, v)| v.split_whitespace().next()?.parse().ok())
            .unwrap_or(0)
    };
    let mb = |bytes_kb: u64| bytes_kb / 1024;
    let used_kb = kb("MemTotal").saturating_sub(kb("MemAvailable"));
    let swap_used_kb = kb("SwapTotal").saturating_sub(kb("SwapFree"));
    HostMem {
        pi_available_mb: mb(kb("MemAvailable")),
        pi_used_mb: mb(used_kb),
        swap_used_mb: mb(swap_used_kb),
    }
}

pub fn read_host_mem() -> HostMem {
    std::fs::read_to_string("/proc/meminfo")
        .map(|t| meminfo_mb(&t))
        .unwrap_or_default()
}

/// `key:value` lines of `redis-cli INFO`, last one wins, `\r` and comments dropped.
pub fn parse_info(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim().trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            out.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    out
}

fn info_num(info: &BTreeMap<String, String>, key: &str) -> Option<f64> {
    info.get(key)?.trim().parse().ok()
}

/// The handful of INFO fields worth a row, with their units already resolved. A field no section
/// answered is left out entirely: an absent `evicted_keys` must not read as a healthy zero.
pub fn redis_fields(info: &BTreeMap<String, String>) -> Map<String, Value> {
    let mut out = Map::new();
    let mut put = |k: &str, v: Value| {
        if !v.is_null() {
            out.insert(k.to_string(), v);
        }
    };
    put(
        "redis_used_memory_mb",
        json!(info_num(info, "used_memory").map(|v| (v / 1_048_576.0 * 10.0).round() / 10.0)),
    );
    put(
        "redis_maxmemory_mb",
        json!(info_num(info, "maxmemory").map(|v| (v / 1_048_576.0 * 10.0).round() / 10.0)),
    );
    put(
        "redis_fragmentation_ratio",
        json!(info_num(info, "mem_fragmentation_ratio")),
    );
    put(
        "redis_connected_clients",
        json!(info_num(info, "connected_clients").map(|v| v as u64)),
    );
    put(
        "redis_blocked_clients",
        json!(info_num(info, "blocked_clients").map(|v| v as u64)),
    );
    put(
        "redis_rejected_connections",
        json!(info_num(info, "rejected_connections").map(|v| v as u64)),
    );
    put(
        "redis_instantaneous_ops_per_sec",
        json!(info_num(info, "instantaneous_ops_per_sec").map(|v| v as u64)),
    );
    put(
        "redis_evicted_keys",
        json!(info_num(info, "evicted_keys").map(|v| v as u64)),
    );
    put(
        "redis_expired_keys",
        json!(info_num(info, "expired_keys").map(|v| v as u64)),
    );
    put(
        "redis_keyspace_hits",
        json!(info_num(info, "keyspace_hits").map(|v| v as u64)),
    );
    put(
        "redis_keyspace_misses",
        json!(info_num(info, "keyspace_misses").map(|v| v as u64)),
    );
    put(
        "redis_total_commands_processed",
        json!(info_num(info, "total_commands_processed").map(|v| v as u64)),
    );
    put(
        "redis_total_connections_received",
        json!(info_num(info, "total_connections_received").map(|v| v as u64)),
    );
    put("redis_used_cpu_sys", json!(info_num(info, "used_cpu_sys")));
    put(
        "redis_used_cpu_user",
        json!(info_num(info, "used_cpu_user")),
    );
    put(
        "redis_uptime_seconds",
        json!(info_num(info, "uptime_in_seconds").map(|v| v as u64)),
    );
    // The two string fields are kept even when empty: their absence is itself the finding.
    out.insert(
        "redis_version".into(),
        json!(info.get("redis_version").cloned().unwrap_or_default()),
    );
    out.insert(
        "redis_maxmemory_policy".into(),
        json!(info.get("maxmemory_policy").cloned().unwrap_or_default()),
    );
    out
}

/// `total_commands_processed` of `INFO stats`.
pub fn info_commands(info: &BTreeMap<String, String>) -> u64 {
    info_num(info, "total_commands_processed").unwrap_or(0.0) as u64
}

/// CPU seconds Redis reports: system plus user.
pub fn info_cpu(info: &BTreeMap<String, String>) -> f64 {
    info_num(info, "used_cpu_sys").unwrap_or(0.0) + info_num(info, "used_cpu_user").unwrap_or(0.0)
}

/// A typeahead answer is a recall when the expected card name or collector number is in `groups`.
/// An empty needle (the burst) is a recall when the API returned any group at all.
pub fn is_recall(groups: &Value, needle: &str) -> bool {
    let count = groups.as_array().map_or(0, |a| a.len());
    if needle.is_empty() {
        return count > 0;
    }
    groups
        .to_string()
        .to_lowercase()
        .contains(&needle.to_lowercase())
}

/// (hits, misses) of a probe set: a miss is an answer without the expected card, or no answer.
pub fn tally(probes: &[Probe]) -> (u64, u64) {
    let hits = probes.iter().filter(|p| p.recalled).count() as u64;
    (hits, probes.len() as u64 - hits)
}

/// Nearest-rank percentiles of the run's latencies, `None` when nothing was measured.
pub fn percentiles_ms(mut ms: Vec<u64>) -> Percentiles {
    ms.sort_unstable();
    let pick = |p: u32| ops_policy::percentile_index(ms.len(), p).map(|i| ms[i]);
    Percentiles {
        p50_ms: pick(50),
        p95_ms: pick(95),
        p99_ms: pick(99),
    }
}

/// The last delta line and whether it says the indexer is working: a completion marker with no
/// failure marker anywhere in the tail.
pub fn delta_status(text: &str) -> (bool, String) {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let last = lines.last().copied().unwrap_or("no output").to_string();
    let hay = lines.join("\n").to_lowercase();
    let ok = !hay.contains("error")
        && !hay.contains("panic")
        && !hay.contains("failed")
        && !hay.contains("traceback")
        && (hay.contains("indexed") || hay.contains("delta") || hay.contains("done"));
    (ok, last)
}

/// Non-overlapping occurrences of `needle` in `hay`; both are already lowercased.
fn count_occurrences(hay: &str, needle: &str) -> u64 {
    let mut n = 0;
    let mut at = 0;
    while let Some(off) = hay[at..].find(needle) {
        n += 1;
        at += off + needle.len();
    }
    n
}

// -----------------------------------------------------------------------------------------------
// I/O
// -----------------------------------------------------------------------------------------------

/// Streams journal lines and counts the error needles, spending at most `max_bytes` of them.
/// Returns `(counts, capped)`: `capped` is true when the budget ended the scan, which is the
/// only way this function can stop before the reader does. Both buffers are reused per line, so
/// the memory this holds is one journal line whatever the journal contains.
/// Hard cap on a single journal line read into memory so a pathological newline-less entry can
/// never grow the reusable line buffer past 1 MiB.
const MAX_JOURNAL_LINE_BYTES: u64 = 1_048_576;

pub fn count_journal_errors_reader<R: BufRead>(
    mut reader: R,
    max_bytes: u64,
) -> Result<(JournalCounts, bool)> {
    let mut counts = JournalCounts::default();
    let mut buf: Vec<u8> = Vec::with_capacity(8 * 1024);
    let mut line = String::new();
    loop {
        buf.clear();
        line.clear();
        match reader
            .by_ref()
            .take(MAX_JOURNAL_LINE_BYTES)
            .read_until(b'\n', &mut buf)
            .context("read journal stream")?
        {
            0 => return Ok((counts, false)),
            n => {
                line.push_str(&String::from_utf8_lossy(&buf));
                // The needles are ASCII, so ASCII case-folding is enough and allocates nothing.
                line.make_ascii_lowercase();
                counts.timeout += count_occurrences(&line, JOURNAL_NEEDLES[0]);
                counts.econnrefused += count_occurrences(&line, JOURNAL_NEEDLES[1]);
                counts.redis_search += count_occurrences(&line, JOURNAL_NEEDLES[2]);
                counts.lines += 1;
                let (next, cont) =
                    ops_policy::bounded_scan_step(counts.scanned_bytes, n as u64, max_bytes);
                counts.scanned_bytes = next;
                if !cont {
                    return Ok((counts, true));
                }
            }
        }
    }
}

/// `journalctl` over the two API units since `since_ts`, streamed under a byte budget. The child
/// is killed and reaped as soon as the budget is spent: its output is never collected.
pub fn count_journal_errors_stream(since_ts: u64, max_bytes: u64) -> Result<(JournalCounts, bool)> {
    let mut child = Command::new("journalctl")
        .args(["-u", JOURNAL_UNITS[0], "-u", JOURNAL_UNITS[1]])
        .args([
            "--since",
            &format!("@{since_ts}"),
            "--no-pager",
            "-o",
            "cat",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("spawn journalctl")?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("journalctl has no stdout"))?;
    let out = count_journal_errors_reader(BufReader::new(stdout), max_bytes);
    // Stop the writer before reaping, or journalctl blocks on a full pipe and never exits.
    if !matches!(out, Ok((_, false))) {
        let _ = child.kill();
    }
    let _ = child.wait();
    out
}

/// Every `INFO <section>` of the container's redis-cli. A section that will not answer is
/// recorded in `errs` and costs the row nothing else.
pub fn redis_info(container: &str) -> (BTreeMap<String, String>, Vec<String>) {
    let mut info = BTreeMap::new();
    let mut errs = Vec::new();
    for section in INFO_SECTIONS {
        match sys::output_timeout(
            "docker",
            &["exec", container, "redis-cli", "INFO", section],
            Duration::from_secs(5),
        ) {
            Ok(text) => info.extend(parse_info(&text)),
            Err(err) => errs.push(format!("{section}: {err:#}")),
        }
    }
    (info, errs)
}

/// One suggest request and its recall verdict. Never fails the run: an error is a field.
pub fn probe_once(agent: &ureq::Agent, base: &str, query: &str, needle: &str) -> Probe {
    let started = Instant::now();
    let outcome = read_json(agent, &suggest_url(base, query));
    let ms = started.elapsed().as_millis() as u64;
    match outcome {
        Ok(body) => {
            let groups = &body["groups"];
            Probe {
                q: query.to_string(),
                needle: needle.to_string(),
                ok: true,
                recalled: is_recall(groups, needle),
                groups: groups.as_array().map_or(0, |a| a.len()),
                ms,
                err: None,
            }
        }
        Err(err) => Probe {
            q: query.to_string(),
            needle: needle.to_string(),
            ok: false,
            recalled: false,
            groups: 0,
            ms,
            err: Some(format!("{err:#}")),
        },
    }
}

/// The response body, capped: this reads a network answer on a 3.7 GB host, so it cannot be
/// allowed to grow without bound the way the Python observer's `capture_output` did.
fn read_json(agent: &ureq::Agent, url: &str) -> Result<Value> {
    let resp = agent
        .get(url)
        .call()
        .with_context(|| format!("GET {url}"))?;
    let mut body = Vec::new();
    resp.into_reader()
        .take(MAX_SUGGEST_BODY_BYTES)
        .read_to_end(&mut body)?;
    serde_json::from_slice(&body).context("suggest response is not JSON")
}

pub fn run_probes(agent: &ureq::Agent, base: &str, queries: &[(&str, &str)]) -> Vec<Probe> {
    run_probes_with_budget(agent, base, queries, PROBE_BUDGET)
}

/// Runs suggest probes sequentially while enforcing a wall-clock budget so a slow local API can
/// never push the observer past systemd's `TimeoutStartSec` before writing JSONL and `state.json`.
pub fn run_probes_with_budget(
    agent: &ureq::Agent,
    base: &str,
    queries: &[(&str, &str)],
    budget: Duration,
) -> Vec<Probe> {
    let deadline = Instant::now() + budget;
    queries
        .iter()
        .map(|(q, needle)| {
            if Instant::now() >= deadline {
                Probe {
                    q: (*q).to_string(),
                    needle: (*needle).to_string(),
                    ok: false,
                    recalled: false,
                    groups: 0,
                    ms: 0,
                    err: Some("probe wall-clock budget exhausted".to_string()),
                }
            } else {
                probe_once(agent, base, q, needle)
            }
        })
        .collect()
}

pub fn burst_probes() -> Vec<(&'static str, &'static str)> {
    BURST.iter().map(|q| (*q, "")).collect()
}

pub fn load_state(path: &Path) -> State {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Writes `<path>.tmp` beside the file and renames it over `path`, so a run killed halfway leaves
/// the previous file readable rather than truncated. The temp copy is written line by line, so
/// this never holds a whole log in memory.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic_with(path, |out| {
        out.write_all(bytes)?;
        Ok(())
    })
}

fn write_atomic_with(path: &Path, fill: impl FnOnce(&mut dyn Write) -> Result<()>) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create dir {}", dir.display()))?;
    }
    let tmp = tmp_path(path);
    let write_res = (|| -> Result<()> {
        let mut out = BufWriter::new(
            std::fs::File::create(&tmp).with_context(|| format!("create {}", tmp.display()))?,
        );
        fill(&mut out)?;
        out.flush()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    std::fs::rename(&tmp, path)
        .with_context(|| format!("rename {} -> {}", tmp.display(), path.display()))
}

fn tmp_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.tmp", path.display()))
}

pub fn save_state(path: &Path, state: &State) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(state).context("serialize state")?;
    write_atomic(path, &bytes)
}

/// Appends one compact JSONL row, after dropping rows older than `MAX_LOG_ROWS`. The drop count
/// comes from the verified `ops_policy::prune_drop_count`.
pub fn append_row(path: &Path, row: &Value) -> Result<usize> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create dir {}", dir.display()))?;
    }
    let dropped = trim_log(path)?;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .with_context(|| format!("open {}", path.display()))?;
    writeln!(file, "{}", serde_json::to_string(row)?)?;
    Ok(dropped)
}

/// Drops the oldest rows so the log of a 3.7 GB host cannot grow without bound: the Python
/// observer never trimmed, and its JSONL outlived every rotation. Counts and rewrites one line at
/// a time, so the cost is the file's size twice, never its size in RAM.
pub fn trim_log(path: &Path) -> Result<usize> {
    let total = count_rows(path)?;
    let dropped = ops_policy::prune_drop_count(total, MAX_LOG_ROWS);
    if dropped == 0 {
        return Ok(0);
    }
    let mut reader = BufReader::new(
        std::fs::File::open(path).with_context(|| format!("open {}", path.display()))?,
    );
    write_atomic_with(path, |out| {
        let mut buf = Vec::new();
        let mut seen = 0;
        loop {
            buf.clear();
            let n = reader.read_until(b'\n', &mut buf)?;
            if n == 0 {
                return Ok(());
            }
            if buf.iter().all(|b| b.is_ascii_whitespace()) {
                continue;
            }
            seen += 1;
            if seen > dropped {
                out.write_all(&buf)?;
            }
        }
    })?;
    Ok(dropped)
}

/// Newline-terminated rows of the file, read one line at a time; 0 when it is not there yet.
fn count_rows(path: &Path) -> Result<usize> {
    let Ok(file) = std::fs::File::open(path) else {
        return Ok(0);
    };
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut rows = 0;
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => return Ok(rows),
            Ok(_) if buf.iter().all(|b| b.is_ascii_whitespace()) => {}
            Ok(_) => rows += 1,
            Err(err) => return Err(err).with_context(|| format!("read {}", path.display())),
        }
    }
}

/// The row of one run: flat, one key per measured thing, plus the two probe arrays.
pub fn row_of(obs: &Observation) -> Value {
    let (hits, misses) = tally(&obs.probes);
    let all: Vec<&Probe> = obs.probes.iter().chain(obs.burst.iter()).collect();
    let ms: Vec<u64> = all.iter().filter(|p| p.ok).map(|p| p.ms).collect();
    let pctl = percentiles_ms(ms);
    let missed: Vec<&str> = obs
        .probes
        .iter()
        .filter(|p| !p.recalled)
        .map(|p| p.q.as_str())
        .collect();
    let (timeout, econnrefused, redis_search) = (
        obs.journal.timeout,
        obs.journal.econnrefused,
        obs.journal.redis_search,
    );
    let mut row = Map::new();
    macro_rules! put {
        ($k:expr, $v:expr) => {
            row.insert($k.to_string(), json!($v));
        };
    }
    put!("ts", obs.now);
    put!("ts_iso", health::rfc3339(obs.now as i64));
    put!("prev_ts", obs.prev_ts);
    put!("since_ts", obs.since_ts);
    put!("lookback_secs", obs.lookback_secs);
    put!("max_journal_bytes", obs.max_journal_bytes);
    put!("hits", hits);
    put!("misses", misses);
    put!("recall_misses", missed);
    put!("search_p50_ms", pctl.p50_ms);
    put!("search_p95_ms", pctl.p95_ms);
    put!("search_p99_ms", pctl.p99_ms);
    put!("journal_timeout", timeout);
    put!("journal_econnrefused", econnrefused);
    put!("journal_redis_search", redis_search);
    put!("journal_lines", obs.journal.lines);
    put!("journal_scanned_bytes", obs.journal.scanned_bytes);
    put!("journal_capped", obs.journal_capped);
    put!("delta_ok", obs.delta_ok);
    put!("delta", &obs.delta);
    put!("pi_available_mb", obs.mem.pi_available_mb);
    put!("pi_used_mb", obs.mem.pi_used_mb);
    put!("swap_used_mb", obs.mem.swap_used_mb);
    for (k, v) in &obs.redis {
        if v != &Value::Null {
            row.insert(k.clone(), v.clone());
        }
    }
    if !obs.redis_err.is_empty() {
        put!("redis_info_err", obs.redis_err.join("; "));
    }
    row.insert("queries".into(), json!(obs.probes));
    row.insert("burst".into(), json!(obs.burst));
    Value::Object(row)
}

pub fn run(opts: &Opts) -> Result<()> {
    let now_i64 = chrono::Utc::now().timestamp();
    let now = u64::try_from(now_i64).unwrap_or(0);
    let prev = load_state(&opts.state);
    let lookback = opts.max_lookback_secs.clamp(1, MAX_LOOKBACK_SECS);
    let max_journal_bytes = opts.max_journal_bytes.clamp(1, MAX_JOURNAL_BYTES);
    let since = scan_since(&prev, now, lookback);

    let agent = ureq::AgentBuilder::new().timeout(PROBE_TIMEOUT).build();
    let probe_start = Instant::now();
    let probes = run_probes(&agent, &opts.suggest_url, &QUERIES);
    let remaining = PROBE_BUDGET.saturating_sub(probe_start.elapsed());
    let burst = run_probes_with_budget(&agent, &opts.suggest_url, &burst_probes(), remaining);

    let (info, redis_err) = redis_info(&opts.redis_container);
    let journal =
        count_journal_errors_stream(since, max_journal_bytes).unwrap_or_else(|err| {
            eprintln!("redis-observe: journal scan unavailable: {err:#}");
            (JournalCounts::default(), false)
        });
    let delta = sys::output_timeout(
        "journalctl",
        &[
            "-u",
            DELTA_UNIT,
            "--since",
            &format!("@{since}"),
            "-n",
            DELTA_LINES,
            "--no-pager",
            "-o",
            "cat",
        ],
        Duration::from_secs(5),
    )
    .map(|t| delta_status(&t))
    .unwrap_or_else(|err| (false, format!("journalctl {DELTA_UNIT} failed: {err:#}")));

    let obs = Observation {
        now,
        prev_ts: prev.ts,
        since_ts: since,
        lookback_secs: lookback,
        max_journal_bytes,
        probes,
        burst,
        redis: redis_fields(&info),
        redis_err,
        mem: read_host_mem(),
        journal: journal.0,
        journal_capped: journal.1,
        delta_ok: delta.0,
        delta: delta.1,
    };
    let row = row_of(&obs);
    let dropped = append_row(&opts.log, &row)?;
    if dropped > 0 {
        eprintln!(
            "redis-observe: dropped {dropped} row(s) older than {MAX_LOG_ROWS} from {}",
            opts.log.display()
        );
    }

    let (hits, misses) = tally(&obs.probes);
    save_state(
        &opts.state,
        &State {
            ts: ops_policy::advance_cursor(prev.ts, now),
            ts_iso: health::rfc3339(obs.now as i64),
            hits,
            misses,
            commands: info_commands(&info),
            cpu: info_cpu(&info),
        },
    )?;

    println!("{}", serde_json::to_string(&row)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    const HOUR: u64 = MAX_LOOKBACK_SECS;

    #[test]
    fn percent_encode_follows_rfc_3986() {
        assert_eq!(
            percent_encode("professor's research"),
            "professor%27s%20research"
        );
        assert_eq!(percent_encode("4/102"), "4%2F102");
        assert_eq!(percent_encode("charizard 4/102"), "charizard%204%2F102");
        assert_eq!(percent_encode("base-set_2~x"), "base-set_2~x");
        assert_eq!(percent_encode("é"), "%C3%A9");
        assert_eq!(percent_encode(""), "");
        assert_eq!(
            suggest_url(DEFAULT_SUGGEST_URL, "061/198"),
            "http://127.0.0.1:18082/api/marketplace-suggest?limit=20&q=061%2F198"
        );
    }

    #[test]
    fn meminfo_reads_mib_and_saturates() {
        let text = "MemTotal:       3767464 kB\nMemFree:         212616 kB\n\
                    MemAvailable:   1048576 kB\nBuffers:          12345 kB\n\
                    SwapTotal:       1048572 kB\nSwapFree:         524286 kB\n";
        assert_eq!(
            meminfo_mb(text),
            HostMem {
                pi_available_mb: 1024,
                pi_used_mb: 2655,
                swap_used_mb: 511
            }
        );
        // No swap, and a MemAvailable larger than MemTotal (a rounding oddity) cannot go negative.
        assert_eq!(
            meminfo_mb("MemTotal: 100 kB\nMemAvailable: 400 kB\n"),
            HostMem {
                pi_available_mb: 0,
                pi_used_mb: 0,
                swap_used_mb: 0
            }
        );
        assert_eq!(meminfo_mb(""), HostMem::default());
        assert!(read_host_mem().pi_available_mb > 0 || !Path::new("/proc/meminfo").exists());
    }

    #[test]
    fn info_sections_parse_and_map() {
        let text =
            "# Servers\nredis_version:7.2.5\r\n\r\nused_cpu_sys:12.34\r\nused_cpu_user:1.66\r\n";
        let info = parse_info(text);
        assert_eq!(info.get("redis_version").map(String::as_str), Some("7.2.5"));
        assert_eq!(info_cpu(&info), 14.0);
        assert_eq!(info_commands(&BTreeMap::new()), 0);

        let stats = parse_info("total_commands_processed:424242\ninstantaneous_ops_per_sec:9\nevicted_keys:3\nused_memory:157286400\nmaxmemory:0\nmem_fragmentation_ratio:1.25\n");
        let fields = redis_fields(&stats);
        assert_eq!(fields["redis_total_commands_processed"], json!(424242u64));
        assert_eq!(fields["redis_used_memory_mb"], json!(150.0));
        assert_eq!(fields["redis_fragmentation_ratio"], json!(1.25));
        assert_eq!(fields["redis_evicted_keys"], json!(3u64));
        // A field no section answered stays absent rather than becoming a fake zero.
        assert_eq!(fields.get("redis_keyspace_hits"), None);
        assert_eq!(fields["redis_maxmemory_policy"], json!(""));
    }

    #[test]
    fn delta_needs_a_completion_and_no_failure() {
        assert!(delta_status("indexed 12 cards in 480ms\n").0);
        assert!(delta_status("delta done\n").0);
        assert!(!delta_status("indexed 12 cards\nERROR meili unreachable\n").0);
        assert!(!delta_status("Traceback (most recent call last)\n").0);
        assert!(!delta_status("").0);
        assert_eq!(delta_status("a\nb\n").1, "b");
    }

    /// A `Read` that hands out exactly one line per read and counts how many it ever produced,
    /// so a test can see whether the scan stopped where its budget said it must.
    struct Counted {
        line: Vec<u8>,
        produced: Arc<AtomicUsize>,
        limit: usize,
        given: usize,
        pending: Vec<u8>,
    }

    impl Counted {
        fn new(line: &[u8], produced: Arc<AtomicUsize>) -> Self {
            Self {
                line: line.to_vec(),
                produced,
                limit: 100_000,
                given: 0,
                pending: Vec::new(),
            }
        }
    }

    impl Read for Counted {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            if self.pending.is_empty() {
                if self.given >= self.limit {
                    return Ok(0);
                }
                self.given += 1;
                self.produced.fetch_add(1, Ordering::SeqCst);
                self.pending = self.line.clone();
            }
            let n = self.pending.len().min(out.len());
            out[..n].copy_from_slice(&self.pending[..n]);
            self.pending.drain(..n);
            Ok(n)
        }
    }

    #[test]
    fn journal_scan_stops_at_its_byte_budget() {
        // 35 bytes a line, so four of them are 140 bytes and the 128-byte budget ends the scan.
        let produced = Arc::new(AtomicUsize::new(0));
        let line = b"timeout: redis search econnrefused\n".to_vec();
        assert_eq!(line.len(), 35);
        let reader = BufReader::with_capacity(4096, Counted::new(&line, Arc::clone(&produced)));
        let (counts, capped) = count_journal_errors_reader(reader, 128).unwrap();
        assert!(capped, "the scan must report that it was cut off");
        assert_eq!(
            counts.scanned_bytes, 128,
            "the counter stops exactly at the budget"
        );
        assert_eq!(
            (
                counts.lines,
                counts.timeout,
                counts.redis_search,
                counts.econnrefused
            ),
            (4, 4, 4, 4)
        );
        // The proof that nothing was slurped: this source could have produced 100 000 lines.
        assert_eq!(
            produced.load(Ordering::SeqCst),
            4,
            "the scan read past its budget"
        );
    }

    #[test]
    fn journal_scan_reads_to_the_end_when_it_fits() {
        // Case-insensitive, and several hits on one line are all counted.
        let text = "TIMEOUT timeout\nRedis Search slow\nno news here\n";
        let (counts, capped) =
            count_journal_errors_reader(BufReader::new(text.as_bytes()), 4096).unwrap();
        assert!(
            !capped,
            "a scan that reaches the end of the stream is not capped"
        );
        assert_eq!((counts.timeout, counts.redis_search), (2, 1));
        assert_eq!((counts.econnrefused, counts.lines), (0, 3));
        assert_eq!(counts.scanned_bytes, text.len() as u64);

        // A line longer than the whole budget still counts once, then stops.
        let long = format!("{}timeout\n", "y".repeat(200));
        let (counts, capped) =
            count_journal_errors_reader(BufReader::new(long.as_bytes()), 64).unwrap();
        assert!(capped);
        assert_eq!(
            (counts.lines, counts.timeout, counts.scanned_bytes),
            (1, 1, 64)
        );

        // A zero budget cuts off on the first line instead of running away.
        let (counts, capped) =
            count_journal_errors_reader(BufReader::new(text.as_bytes()), 0).unwrap();
        assert!(capped);
        assert_eq!((counts.lines, counts.scanned_bytes), (1, 0));
        assert_eq!(
            count_journal_errors_reader(BufReader::new(&[][..]), 4096).unwrap(),
            (JournalCounts::default(), false)
        );
    }

    #[test]
    fn stale_state_is_clamped_to_one_lookback() {
        let now = 1_765_000_000u64; // 2025-12-06, and the arithmetic is what matters
        let stale_16_days = State {
            ts: now - 16 * 86_400,
            ..State::default()
        };
        let since = scan_since(&stale_16_days, now, HOUR);
        assert_eq!(
            now - since,
            HOUR,
            "a 16-day-old cursor must not open a 16-day window"
        );

        // Dec 12 with no clock at all (ts 0) starts at the edge, not at the epoch.
        assert_eq!(scan_since(&State::default(), now, HOUR), now - HOUR);
        // A cursor in the future (clock skew) is clamped to now.
        assert_eq!(
            scan_since(
                &State {
                    ts: now + 900,
                    ..State::default()
                },
                now,
                HOUR
            ),
            now
        );
        // The setting may lower the ceiling but never raise it past an hour.
        assert_eq!(HOUR, MAX_LOOKBACK_SECS);
        assert_eq!(now - scan_since(&stale_16_days, now, 600), 600);
    }

    #[test]
    fn state_round_trips_atomically_and_backwards_compatibility() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/dir/state.json");
        let state = State {
            ts: 1_765_000_000,
            ts_iso: health::rfc3339(1_765_000_000),
            hits: 13,
            misses: 2,
            commands: 99,
            cpu: 12.5,
        };
        save_state(&path, &state).unwrap();
        assert_eq!(load_state(&path), state);
        assert_eq!(tmp_path(&path), path.with_file_name("state.json.tmp"));
        assert!(!tmp_path(&path).exists(), "the temp file was renamed away");
        assert!(path.exists());

        // The Python observer's file is readable as-is; unknown keys are ignored.
        let legacy = dir.path().join("legacy.json");
        std::fs::write(&legacy, br#"{"ts":1764000000,"ts_iso":"2025-11-24T00:00:00","hits":9,"misses":6,"commands":1,"cpu":0.5,"python_only":true}"#).unwrap();
        let got = load_state(&legacy);
        assert_eq!(
            (got.ts, got.hits, got.misses, got.commands, got.cpu),
            (1_764_000_000, 9, 6, 1, 0.5)
        );

        // A truncated or absent file is a fresh start, not a failed run.
        assert_eq!(
            load_state(&dir.path().join("missing.json")),
            State::default()
        );
        let broken = dir.path().join("broken.json");
        std::fs::write(&broken, b"{\"ts\": 17").unwrap();
        assert_eq!(load_state(&broken), State::default());
    }

    #[test]
    fn the_log_is_capped_at_its_newest_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep/dir/observe.jsonl");
        // Rows 1..=cap+3, oldest first, so the three oldest must go.
        let total = MAX_LOG_ROWS + 3;
        let mut text = String::new();
        for i in 1..=total {
            text.push_str(&format!("{{\"n\":{i}}}\n"));
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();

        assert_eq!(trim_log(&path).unwrap(), 3, "the three oldest rows drop");
        let left: Vec<Value> = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(left.len(), MAX_LOG_ROWS);
        assert_eq!(
            left[0]["n"],
            json!(4u64),
            "the oldest kept row is the fourth one"
        );
        assert_eq!(
            left.last().unwrap()["n"],
            json!(total as u64),
            "the newest row survives"
        );
        assert!(!tmp_path(&path).exists(), "the temp copy was renamed away");
        assert!(tmp_path(&path).parent() == path.parent());

        // A second run has nothing to drop, and an absent file is not an error.
        assert_eq!(trim_log(&path).unwrap(), 0);
        assert_eq!(trim_log(&dir.path().join("missing.jsonl")).unwrap(), 0);

        // append_row creates the parent directory and writes exactly one parseable line.
        let fresh = dir.path().join("a/b/observe.jsonl");
        let obs = Observation {
            now: 1_765_000_000,
            ..Observation::default()
        };
        assert_eq!(append_row(&fresh, &row_of(&obs)).unwrap(), 0);
        let one = std::fs::read_to_string(&fresh).unwrap();
        assert_eq!(one.lines().count(), 1);
        assert_eq!(
            serde_json::from_str::<Value>(one.trim_end()).unwrap()["ts"],
            json!(1_765_000_000u64)
        );
        assert_eq!(trim_log(&fresh).unwrap(), 0, "one row is under the cap");
    }

    #[test]
    fn row_holds_the_measured_keys() {
        let mut redis = Map::new();
        redis.insert("redis_version".into(), json!("7.2.5"));
        redis.insert("redis_used_memory_mb".into(), json!(150.0));
        redis.insert("redis_absent".into(), Value::Null);
        let obs = Observation {
            now: 1_765_000_000,
            prev_ts: 1_765_000_000 - 300,
            since_ts: 1_765_000_000 - 300,
            lookback_secs: HOUR,
            max_journal_bytes: DEFAULT_MAX_JOURNAL_BYTES,
            probes: vec![
                Probe {
                    q: "pikachu".into(),
                    needle: "pikachu".into(),
                    ok: true,
                    recalled: true,
                    groups: 3,
                    ms: 40,
                    err: None,
                },
                Probe {
                    q: "charziard".into(),
                    needle: "charizard".into(),
                    ok: true,
                    recalled: false,
                    groups: 0,
                    ms: 60,
                    err: None,
                },
            ],
            burst: vec![Probe {
                q: "p".into(),
                needle: String::new(),
                ok: true,
                recalled: true,
                groups: 1,
                ms: 20,
                err: None,
            }],
            redis,
            redis_err: vec!["cpu: docker not found".into()],
            mem: HostMem {
                pi_available_mb: 900,
                pi_used_mb: 2700,
                swap_used_mb: 0,
            },
            journal: JournalCounts {
                lines: 10,
                scanned_bytes: 900,
                timeout: 2,
                econnrefused: 1,
                redis_search: 3,
            },
            journal_capped: true,
            delta_ok: false,
            delta: "ERROR meili down".into(),
        };
        let row = row_of(&obs);
        assert_eq!(row["hits"], json!(1u64));
        assert_eq!(row["misses"], json!(1u64));
        assert_eq!(row["recall_misses"], json!(["charziard"]));
        assert_eq!(row["journal_capped"], json!(true));
        assert_eq!(row["pi_available_mb"], json!(900u64));
        assert_eq!(row["redis_version"], json!("7.2.5"));
        assert_eq!(row["redis_info_err"], json!("cpu: docker not found"));
        assert_eq!(row["queries"].as_array().unwrap().len(), 2);
        assert_eq!(row["burst"].as_array().unwrap()[0]["q"], json!("p"));
        assert_eq!(row["ts_iso"], json!(health::rfc3339(1_765_000_000)));
        // p50/p95/p99 of [40, 60, 20]: sorted 20, 40, 60 -> ranks 1, 2, 2.
        assert_eq!(row["search_p50_ms"], json!(40u64));
        assert_eq!(row["search_p95_ms"], json!(60u64));
        assert_eq!(row["search_p99_ms"], json!(60u64));
        // A field no INFO section answered is left out, not written as null.
        assert_eq!(row.get("redis_absent"), None);
        // The row is one compact line, so the log stays parseable.
        let line = serde_json::to_string(&row).unwrap();
        assert!(!line.contains('\n'));
        assert!(line.len() < 4096, "a row stays small: {} bytes", line.len());
    }

    #[test]
    fn percentiles_are_nearest_rank() {
        let ms: Vec<u64> = (1..=10).map(|i| i * 10).collect();
        assert_eq!(
            percentiles_ms(ms),
            Percentiles {
                p50_ms: Some(60),
                p95_ms: Some(100),
                p99_ms: Some(100)
            }
        );
        assert_eq!(
            percentiles_ms(vec![42]),
            Percentiles {
                p50_ms: Some(42),
                p95_ms: Some(42),
                p99_ms: Some(42)
            }
        );
        assert_eq!(percentiles_ms(vec![]), Percentiles::default());
    }

    #[test]
    fn recall_reads_groups_and_names_the_misses() {
        let groups = json!([
            {"title": "Pikachu", "kind": "card", "items": [{"name": "Pikachu", "card_number": "061/198", "set": "Base Set"}]},
            {"title": "Umbreon", "kind": "card", "items": [{"name": "Umbreon", "card_number": "115/131", "set": "Team Up"}]}
        ]);
        assert!(is_recall(&groups, "pikachu"));
        assert!(is_recall(&groups, "Pikachu"));
        assert!(is_recall(&groups, "061"));
        assert!(is_recall(&groups, "umbreon"));
        assert!(!is_recall(&groups, "charizard"));
        assert!(!is_recall(&json!([]), "pikachu"));
        // The burst asks no card, so any answer at all is a recall.
        assert!(is_recall(&groups, ""));
        assert!(!is_recall(&json!([]), ""));
        assert!(!is_recall(&Value::Null, ""));

        let probes = vec![
            Probe {
                q: "a".into(),
                needle: "x".into(),
                ok: true,
                recalled: true,
                groups: 1,
                ms: 1,
                err: None,
            },
            Probe {
                q: "b".into(),
                needle: "y".into(),
                ok: false,
                recalled: false,
                groups: 0,
                ms: 1,
                err: Some("refused".into()),
            },
            Probe {
                q: "c".into(),
                needle: "z".into(),
                ok: true,
                recalled: false,
                groups: 0,
                ms: 1,
                err: None,
            },
        ];
        assert_eq!(tally(&probes), (1, 2));
        assert_eq!(tally(&[]), (0, 0));
    }

    #[test]
    fn suggest_probes_parse_a_live_loopback_answer() {
        let body = r#"{"query":"pika","game":"pokemon","count":2,"shown":2,"groups":[
            {"title":"Pikachu","items":[{"name":"Pikachu","card_number":"061/198"}]},
            {"title":"Pikachu with hat","items":[{"name":"Pikachu","card_number":"4/102"}]}]}"#;
        let asked = Arc::new(AtomicUsize::new(0));
        let base = mock_suggest(body, &asked);
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(5))
            .build();

        let probes = run_probes(
            &agent,
            &base,
            &[
                ("pikachu", "pikachu"),
                ("pikahcu", "pikachu"),
                ("charizard", "charizard"),
                ("061/198", "061"),
                ("4/102", "4/102"),
            ],
        );
        assert_eq!(probes.len(), 5);
        assert!(
            probes.iter().all(|p| p.ok),
            "{:?}",
            probes.iter().map(|p| p.err.clone()).collect::<Vec<_>>()
        );
        let recalled: Vec<bool> = probes.iter().map(|p| p.recalled).collect();
        assert_eq!(
            recalled,
            vec![true, true, false, true, true],
            "charizard is not in the answer"
        );
        assert_eq!(tally(&probes), (4, 1));
        assert_eq!(probes[0].groups, 2);

        let burst = run_probes(&agent, &base, &burst_probes());
        assert_eq!(burst.len(), BURST.len());
        assert!(
            burst.iter().all(|p| p.ok && p.recalled),
            "every keystroke got groups back"
        );
        assert_eq!(asked.load(Ordering::SeqCst), 5 + BURST.len());

        let ms: Vec<u64> = burst.iter().map(|p| p.ms).collect();
        let pctl = percentiles_ms(ms);
        assert_eq!(
            (
                pctl.p50_ms.is_some(),
                pctl.p95_ms.is_some(),
                pctl.p99_ms.is_some()
            ),
            (true, true, true)
        );
        assert!(pctl.p50_ms <= pctl.p95_ms && pctl.p95_ms <= pctl.p99_ms);

        // A dead endpoint is a recorded error, never a panic and never a failed run.
        let dead = run_probes(
            &agent,
            "http://127.0.0.1:1/api/marketplace-suggest?limit=20&q=",
            &[("pika", "pikachu")],
        );
        assert_eq!(tally(&dead), (0, 1));
        assert!(!dead[0].ok && dead[0].err.is_some());
    }

    /// Answers every request with `body`; the port is chosen by the kernel.
    fn mock_suggest(body: &'static str, asked: &Arc<AtomicUsize>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let counter = Arc::clone(asked);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                counter.fetch_add(1, Ordering::SeqCst);
                let mut drain = [0u8; 512];
                let _ = stream.read(&mut drain);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        format!("http://{addr}/api/marketplace-suggest?limit=20&q=")
    }
}
