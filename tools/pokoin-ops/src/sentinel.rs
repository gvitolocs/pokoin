//! `sentinel --role nezopt|pi|oracle`: a 5-minute oneshot on each host. The two Postgres hosts
//! watch each other through Postgres itself: nezopt sees the Pi drop out of pg_stat_replication,
//! the Pi sees its WAL receiver lose the writer. If a whole host dies, its sentinel's
//! healthchecks ping stops and healthchecks mails.
//!
//! A problem mails once it has been seen `confirm` runs in a row, again every
//! POKOIN_SENTINEL_REMIND_S while it lasts, on escalation (warn → crit), and once when it
//! clears. All of one run's changes go out in one mail.
//!
//! On nezopt it also watches what OnFailure= cannot see (`nezopt.rs`), posts the full
//! snapshot to the Secretary app every run, and pushes each change into crit (and the
//! recovery) there (`health.rs`).
//!
//! The `oracle` role (p2, the mail and bot host) runs no Postgres, so it checks only what it
//! carries there: its expected system units, the root filesystem, and failed system units.
//!
//! A nezopt run ends with the phone-alarm phase (`faults.rs`, `alarm.rs`): the disk checks of
//! both machines, the pi-health stamp, and the queue written with what that run saw. The phase
//! starts the sender (`alarm-send`, `pokoin-alarm-send.service`) and does not wait for it, so a
//! slow answer of the route holds up no check. The `pi` role does nothing there; the main server
//! owns those faults.

use crate::health::{self, Meta};
use crate::{digest, env, feeds, hc, mail, nezopt, secretary, sys};
use anyhow::{anyhow, Context, Result};
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Sev {
    Ok,
    Warn,
    Crit,
}

impl Sev {
    fn label(self) -> &'static str {
        match self {
            Sev::Ok => "OK",
            Sev::Warn => "WARN",
            Sev::Crit => "CRIT",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Finding {
    pub key: String,
    pub sev: Sev,
    pub detail: String,
    pub confirm: u32,
    /// Where it lands in the Secretary snapshot; derived from `key` when unset.
    pub meta: Option<Meta>,
}

impl Finding {
    pub fn new(key: impl Into<String>, sev: Sev, detail: impl Into<String>, confirm: u32) -> Self {
        Finding { key: key.into(), sev, detail: detail.into(), confirm: confirm.max(1), meta: None }
    }

    pub fn with(mut self, meta: Meta) -> Self {
        self.meta = Some(meta);
        self
    }

    fn meta(&self) -> Meta {
        self.meta.clone().unwrap_or_else(|| Meta::legacy(&self.key))
    }
}

/// One check's result. `complete == false` means the check could not run: keys under
/// its prefix keep their previous state instead of being treated as resolved.
pub struct CheckOut {
    pub prefix: &'static str,
    pub findings: Vec<Finding>,
    pub complete: bool,
}

pub fn check(prefix: &'static str, confirm: u32, f: impl FnOnce() -> Result<Vec<Finding>>) -> CheckOut {
    match f() {
        Ok(findings) => CheckOut { prefix, findings, complete: true },
        Err(err) => CheckOut {
            prefix,
            findings: vec![Finding::new(format!("{prefix}.check"), Sev::Crit, format!("check failed: {err:#}"), confirm)],
            complete: false,
        },
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AlertState {
    pub sev: Sev,
    pub streak: u32,
    pub alerted: bool,
    pub since: i64,
    pub last_mail: i64,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct MetricsSample {
    pub requests: u64,
    pub errors: u64,
}

#[derive(Default, Serialize, Deserialize)]
pub struct State {
    #[serde(default)]
    pub alerts: BTreeMap<String, AlertState>,
    #[serde(default)]
    pub metrics: Option<MetricsSample>,
    /// Secretary snapshot: per check id, the current state and when it began.
    #[serde(default)]
    pub health: BTreeMap<String, health::Track>,
    /// NRestarts / RestartCount per `unit:` / `container:` id.
    #[serde(default)]
    pub restarts: BTreeMap<String, health::RestartTrack>,
    #[serde(default)]
    pub k3s_last_run: i64,
    /// Failed k3s Jobs first seen after the previous run, with when they were seen.
    #[serde(default)]
    pub k3s_new_failed: Vec<(String, i64)>,
    /// pods.rs: restartCount per `pod:<pod>/<container>` of the k3s namespace. Its own map
    /// so the pod churn of a deploy cannot disturb the unit/container storm trackers.
    #[serde(default)]
    pub k3s_pod_restarts: BTreeMap<String, health::RestartTrack>,
    /// pods.rs: pods of the namespace in phase Failed at the previous run, for the digest line.
    #[serde(default)]
    pub k3s_failed_pods_prev: Option<usize>,
    /// CPU Tctl samples (unix seconds, °C) of the last 20 minutes, for the sustained-heat rule.
    #[serde(default)]
    pub temp_samples: Vec<(i64, f64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EventKind {
    Firing,
    Escalated,
    Reminder,
    Resolved,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub kind: EventKind,
    pub key: String,
    pub sev: Sev,
    pub detail: String,
    pub since: i64,
}

fn owned_by(key: &str, prefix: &str) -> bool {
    key.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('.'))
}

pub fn plan(
    prev: &BTreeMap<String, AlertState>,
    outs: &[CheckOut],
    now: i64,
    remind_s: i64,
) -> (BTreeMap<String, AlertState>, Vec<Event>) {
    let mut next = BTreeMap::new();
    let mut events = Vec::new();
    let mut seen = BTreeSet::new();
    for out in outs {
        for f in &out.findings {
            seen.insert(f.key.clone());
            let old = prev.get(&f.key);
            if f.sev == Sev::Ok {
                if let Some(old) = old.filter(|o| o.alerted) {
                    events.push(Event { kind: EventKind::Resolved, key: f.key.clone(), sev: Sev::Ok, detail: f.detail.clone(), since: old.since });
                }
                continue;
            }
            let mut st = old.cloned().unwrap_or(AlertState {
                sev: f.sev,
                streak: 0,
                alerted: false,
                since: now,
                last_mail: 0,
                detail: String::new(),
            });
            st.streak += 1;
            st.detail = f.detail.clone();
            let mut kind = None;
            if !st.alerted {
                if st.streak >= f.confirm {
                    kind = Some(EventKind::Firing);
                    st.alerted = true;
                }
            } else if f.sev > st.sev {
                kind = Some(EventKind::Escalated);
            } else if now - st.last_mail >= remind_s {
                kind = Some(EventKind::Reminder);
            }
            st.sev = f.sev;
            if let Some(kind) = kind {
                st.last_mail = now;
                events.push(Event { kind, key: f.key.clone(), sev: f.sev, detail: f.detail.clone(), since: st.since });
            }
            next.insert(f.key.clone(), st);
        }
    }
    for (key, old) in prev {
        if seen.contains(key) {
            continue;
        }
        let unknown = outs.iter().any(|o| !o.complete && owned_by(key, o.prefix));
        if unknown {
            next.insert(key.clone(), old.clone());
        } else if old.alerted {
            events.push(Event { kind: EventKind::Resolved, key: key.clone(), sev: Sev::Ok, detail: "cleared".into(), since: old.since });
        }
    }
    events.sort_by(|a, b| a.kind.cmp(&b.kind).then(b.sev.cmp(&a.sev)).then(a.key.cmp(&b.key)));
    (next, events)
}

/// The mail did not go out: undo what the events changed, so the next run retries them.
pub fn rollback(
    prev: &BTreeMap<String, AlertState>,
    mut next: BTreeMap<String, AlertState>,
    events: &[Event],
) -> BTreeMap<String, AlertState> {
    for ev in events {
        match (ev.kind, prev.get(&ev.key)) {
            (EventKind::Resolved, Some(old)) => {
                next.insert(ev.key.clone(), old.clone());
            }
            (_, old) => {
                if let Some(st) = next.get_mut(&ev.key) {
                    st.alerted = old.is_some_and(|o| o.alerted);
                    st.last_mail = old.map_or(0, |o| o.last_mail);
                    if let Some(o) = old {
                        st.sev = o.sev;
                    }
                }
            }
        }
    }
    next
}

/// Split evaluated events without re-arming any previously alerted state.
pub fn split_events(events: &[Event], prev: &BTreeMap<String, AlertState>, regex: Option<&Regex>) -> (Vec<Event>, Vec<Event>) {
    let mut mailed = Vec::new();
    let mut deferred = Vec::new();
    for e in events {
        let selected = regex.is_none_or(|re| re.is_match(&e.key) && match e.kind {
            EventKind::Resolved => prev.get(&e.key).is_some_and(|s| s.sev == Sev::Crit && s.alerted),
            _ => e.sev == Sev::Crit,
        });
        if selected {
            mailed.push(e.clone());
        } else if matches!(e.kind, EventKind::Firing | EventKind::Escalated) {
            deferred.push(e.clone());
        }
    }
    (mailed, deferred)
}

pub fn render(events: &[Event], active: &BTreeMap<String, AlertState>, now: i64) -> (String, String) {
    let firing = events.iter().filter(|e| e.kind != EventKind::Resolved).count();
    let resolved = events.len() - firing;
    let subject = match (firing, resolved, events.first()) {
        (1, 0, Some(e)) => format!("{} {}: {}", e.sev.label(), e.key, mail::truncate(&e.detail, 90)),
        (f, 0, _) => format!("{f} alerts"),
        (0, r, _) => format!("{r} resolved"),
        (f, r, _) => format!("{f} alerts, {r} resolved"),
    };
    let mut body = String::new();
    for e in events {
        let tag = match e.kind {
            EventKind::Firing => "NEW",
            EventKind::Escalated => "WORSE",
            EventKind::Reminder => "STILL",
            EventKind::Resolved => "RESOLVED",
        };
        let mins = (now - e.since).max(0) / 60;
        body.push_str(&format!("{tag:8} {} {} ({} min)\n         {}\n", e.sev.label(), e.key, mins, e.detail));
    }
    let others: Vec<_> = active
        .iter()
        .filter(|(k, s)| s.alerted && !events.iter().any(|e| &e.key == *k))
        .collect();
    if !others.is_empty() {
        body.push_str("\nAlso still active:\n");
        for (k, s) in others {
            body.push_str(&format!("  {} {} — {}\n", s.sev.label(), k, s.detail));
        }
    }
    body.push_str(&format!("\nhost {} · sentinel {}\n", env::hostname(), env!("CARGO_PKG_VERSION")));
    (subject, body)
}

// ---------------------------------------------------------------- checks

#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub enum Role {
    #[value(alias = "nespc", alias = "primary")]
    Nezopt,
    Pi,
    /// p2: stalwart, caddy, the bots, docker, tailscale. No Postgres, so no writer checks.
    #[value(alias = "p2")]
    Oracle,
}

impl Role {
    /// The state file name, `sentinel-<slug>.json`. Each host has its own: two roles sharing one
    /// file would mute each other's findings.
    pub fn slug(self) -> &'static str {
        match self {
            Role::Nezopt => "nezopt",
            Role::Pi => "pi",
            Role::Oracle => "oracle",
        }
    }
}

pub struct Cfg {
    pub role: Role,
    pub writer: String,
    pub replica: String,
    pub pg_user: String,
    pub pg_db: String,
    pub conn_warn: u64,
    pub conn_crit: u64,
    pub lag_max_s: f64,
    /// Free space under which a filesystem is Warn, and under which it is Crit. nezopt and the Pi
    /// keep one threshold (warn == crit, as `POKOIN_SENTINEL_DISK_MIN_GB` has always meant); the
    /// Oracle is smaller and gets a real warning band before its mail quota runs out.
    pub disk_warn_gb: u64,
    pub disk_crit_gb: u64,
    pub disk_paths: Vec<PathBuf>,
    /// System units this host must have running (`systemctl is-active`); only the Oracle checks them.
    pub expected_services: Vec<String>,
    pub slot_warn_gb: u64,
    pub metrics_url: String,
    pub health_url: String,
    pub metrics_errors_max: u64,
    pub wal_spool: PathBuf,
    pub replica_pgdata: PathBuf,
    pub wal_spool_max_age_s: u64,
    pub backup_dir: Option<PathBuf>,
    pub backup_mount: Option<PathBuf>,
    pub backup_max_age_h: u64,
    pub peer_tcp: Option<String>,
    pub ignore_units: Regex,
    pub remind_s: i64,
}

/// Desktop-session units of the nezopt login. Transient units (`systemd-run`, e.g. the
/// dated ML jobs and the Pi's ad-hoc reprice runs) are skipped separately.
pub const DEFAULT_IGNORE_UNITS: &str =
    r"^(run-|app-|session-|user@)|^(at-spi-dbus-bus|dconf|gpg-agent|pipewire|pipewire-pulse|wireplumber|xdg-.*)\.(service|socket)$";

/// What p2 is for: mail, the web front, the two bots, the container runtime, the tailnet.
pub const DEFAULT_ORACLE_SERVICES: &str =
    "stalwart.service,caddy.service,poko-bot.service,hermes-poko.service,docker.service,tailscaled.service";

/// `systemctl is-active` per unit, bounded: the sentinel runs under `TimeoutStartSec=4min` and a
/// hung bus must not eat the whole run.
pub const SERVICE_TIMEOUT: Duration = Duration::from_secs(5);

impl Cfg {
    pub fn from_env(role: Role) -> Result<Cfg> {
        let pi = role == Role::Pi;
        let oracle = role == Role::Oracle;
        let paths = env::get_or("POKOIN_SENTINEL_DISK_PATHS", if pi { "/,/srv/pokoin" } else { "/" });
        let disk_crit_gb = env::get_num("POKOIN_SENTINEL_DISK_MIN_GB", if oracle { 8 } else if pi { 10 } else { 40 });
        Ok(Cfg {
            role,
            writer: env::get_or("POKOIN_WRITER_CONTAINER", "pokoin-marketplace-postgres-15t"),
            replica: env::get_or("POKOIN_REPLICA_CONTAINER", "pokoin-marketplace-postgres-replica"),
            pg_user: env::get_or("POKOIN_PG_USER", "pokoin_marketplace"),
            pg_db: env::get_or("POKOIN_PG_DB", "pokoin_marketplace"),
            conn_warn: env::get_num("POKOIN_SENTINEL_CONN_WARN", 100),
            conn_crit: env::get_num("POKOIN_SENTINEL_CONN_CRIT", 120),
            lag_max_s: env::get_num("POKOIN_SENTINEL_LAG_MAX_S", 60.0),
            disk_warn_gb: env::get_num("POKOIN_SENTINEL_DISK_WARN_GB", if oracle { 15 } else { disk_crit_gb }),
            disk_crit_gb,
            disk_paths: paths.split(',').filter(|p| !p.is_empty()).map(PathBuf::from).collect(),
            expected_services: env::get_or("POKOIN_SENTINEL_EXPECTED_SERVICES", if oracle { DEFAULT_ORACLE_SERVICES } else { "" })
                .split(',')
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .map(str::to_string)
                .collect(),
            slot_warn_gb: env::get_num("POKOIN_SENTINEL_SLOT_WARN_GB", 40),
            metrics_url: env::get_or("POKOIN_SENTINEL_METRICS_URL", "http://127.0.0.1:18082/metrics"),
            health_url: env::get_or("POKOIN_SENTINEL_HEALTH_URL", "http://127.0.0.1:18082/health"),
            metrics_errors_max: env::get_num("POKOIN_SENTINEL_METRICS_ERRORS_MAX", 25),
            wal_spool: PathBuf::from(env::get_or("POKOIN_WAL_SPOOL", "/srv/pokoin/postgres/wal-spool")),
            wal_spool_max_age_s: env::get_num("POKOIN_WAL_SPOOL_MAX_AGE_S", 900),
            replica_pgdata: PathBuf::from(env::get_or("POKOIN_REPLICA_PGDATA", "/srv/pokoin/postgres/pgdata")),
            backup_dir: env::get("POKOIN_BACKUP_DIR").map(PathBuf::from),
            backup_mount: env::get("POKOIN_BACKUP_REQUIRE_MOUNT").map(PathBuf::from),
            backup_max_age_h: env::get_num("POKOIN_SENTINEL_BACKUP_MAX_AGE_H", 30),
            peer_tcp: env::get("POKOIN_SENTINEL_PEER_TCP").or_else(|| pi.then(|| "192.168.178.47:25433".to_string())),
            ignore_units: Regex::new(&env::get_or("POKOIN_SENTINEL_IGNORE_UNITS", DEFAULT_IGNORE_UNITS))
                .context("POKOIN_SENTINEL_IGNORE_UNITS")?,
            remind_s: env::get_num("POKOIN_SENTINEL_REMIND_S", 6 * 3600),
        })
    }
}

fn num<T: std::str::FromStr>(s: &str) -> Result<T> {
    s.trim().parse().map_err(|_| anyhow!("not a number: {s:?}"))
}

pub fn eval_connections(n: u64, warn: u64, crit: u64) -> Finding {
    let sev = if n >= crit { Sev::Crit } else if n >= warn { Sev::Warn } else { Sev::Ok };
    Finding::new("writer.connections", sev, format!("{n} client connections on the writer (warn {warn}, crit {crit}, max_connections 200)"), 2)
}

/// Rows: application_name, client_addr, state, replay_lag seconds.
pub fn eval_replication(rows: &[Vec<String>], lag_max: f64) -> Result<Vec<Finding>> {
    let mut streaming = Vec::new();
    for r in rows {
        if r.len() < 4 {
            return Err(anyhow!("short pg_stat_replication row {r:?}"));
        }
        if r[2] == "streaming" {
            streaming.push((r[0].clone(), r[1].clone(), num::<f64>(&r[3])?));
        }
    }
    let present = if streaming.is_empty() {
        Finding::new("replication.standby", Sev::Crit, "no streaming standby in pg_stat_replication: the Pi replica is down or disconnected", 2)
    } else {
        Finding::new("replication.standby", Sev::Ok, "standby streaming", 2)
    };
    let worst = streaming.iter().map(|s| s.2).fold(0.0, f64::max);
    let lag = if worst > lag_max {
        let who: Vec<_> = streaming.iter().map(|s| format!("{}@{} {:.0}s", s.0, s.1, s.2)).collect();
        Finding::new("replication.lag", Sev::Crit, format!("replay lag above {lag_max:.0}s: {}", who.join(", ")), 2)
    } else {
        Finding::new("replication.lag", Sev::Ok, format!("replay lag {worst:.1}s"), 2)
    };
    Ok(vec![present, lag])
}

/// Rows: slot_name, active, wal_status, retained bytes.
pub fn eval_slots(rows: &[Vec<String>], warn_gb: u64) -> Result<Vec<Finding>> {
    let mut out = Vec::new();
    for r in rows {
        if r.len() < 4 {
            return Err(anyhow!("short pg_replication_slots row {r:?}"));
        }
        let retained: f64 = num(&r[3])?;
        let gb = retained / sys::GB as f64;
        let key = format!("slot.{}", r[0]);
        let f = match r[2].as_str() {
            "lost" => Finding::new(key, Sev::Crit, format!("slot {} is lost: the replica must be rebuilt from a fresh base backup", r[0]), 1),
            "unreserved" => Finding::new(key, Sev::Crit, format!("slot {} holds {gb:.1} GB and is past max_slot_wal_keep_size: it will be invalidated", r[0]), 1),
            _ if gb >= warn_gb as f64 => Finding::new(key, Sev::Warn, format!("slot {} retains {gb:.1} GB of WAL (active={})", r[0], r[1]), 2),
            _ => Finding::new(key, Sev::Ok, format!("slot {} retains {gb:.2} GB", r[0]), 2),
        };
        out.push(f);
    }
    Ok(out)
}

/// A Postgres boolean as psql prints it: `t`/`f` for a bare bool, `true`/`false`
/// once the query casts it with `::text` (as the replica and archiver queries do).
fn pg_true(cell: &str) -> bool {
    matches!(cell, "t" | "true")
}

/// Row: in_recovery, wal receiver status, replay delay seconds.
pub fn eval_replica(row: &[String], lag_max: f64) -> Result<Vec<Finding>> {
    if row.len() < 3 {
        return Err(anyhow!("short replica row {row:?}"));
    }
    let mut out = Vec::new();
    out.push(if pg_true(&row[0]) {
        Finding::new("replica.recovery", Sev::Ok, "in recovery", 1)
    } else {
        Finding::new("replica.recovery", Sev::Crit, "the Pi replica is no longer in recovery (promoted?)", 1)
    });
    out.push(if row[1] == "streaming" {
        Finding::new("replica.receiver", Sev::Ok, "streaming", 2)
    } else {
        Finding::new("replica.receiver", Sev::Crit, format!("WAL receiver is {:?}: the nezopt writer is unreachable or refused the replica", row[1]), 2)
    });
    let lag: f64 = num(&row[2])?;
    out.push(if lag > lag_max {
        Finding::new("replica.lag", Sev::Crit, format!("replay is {lag:.0}s behind what it received (max {lag_max:.0}s)"), 2)
    } else {
        Finding::new("replica.lag", Sev::Ok, format!("{lag:.1}s"), 2)
    });
    Ok(out)
}

/// Row: archive_mode, archived_count, failed_count, last_failed_wal, failing.
/// `ready`: (count, oldest age s) of pg_wal/archive_status/*.ready. It catches what
/// pg_stat_archiver does not: an archive_command that exits >125 (e.g. 126, not
/// executable) kills the archiver without counting a failure.
pub fn eval_archiver(row: &[String], ready: Option<(usize, u64)>, max_age_s: u64) -> Result<Vec<Finding>> {
    if row.len() < 5 {
        return Err(anyhow!("short pg_stat_archiver row {row:?}"));
    }
    if row[0] == "off" {
        return Ok(vec![]);
    }
    let mut out = vec![if pg_true(&row[4]) {
        Finding::new("archiver.failing", Sev::Crit, format!("archive_command is failing (last failed {}, {} failures total)", row[3], row[2]), 2)
    } else {
        Finding::new("archiver.failing", Sev::Ok, format!("{} archived", row[1]), 2)
    }];
    if let Some((n, oldest)) = ready {
        out.push(if oldest > max_age_s {
            Finding::new("archiver.backlog", Sev::Crit, format!("{n} WAL segments waiting for archive_command, oldest {} min (docker logs pokoin-marketplace-postgres-replica)", oldest / 60), 1)
        } else {
            Finding::new("archiver.backlog", Sev::Ok, format!("{n} waiting"), 1)
        });
    }
    Ok(out)
}

pub fn eval_metrics(prev: Option<MetricsSample>, cur: MetricsSample, max_errors: u64) -> Finding {
    let delta = match prev {
        Some(p) if cur.errors >= p.errors && cur.requests >= p.requests => cur.errors - p.errors,
        _ => cur.errors, // first run or the API restarted (counters reset)
    };
    if prev.is_some() && delta > max_errors {
        Finding::new("api.errors", Sev::Warn, format!("{delta} API errors since the last run (max {max_errors}); see journalctl -u pokoin-rust-api"), 1)
    } else {
        Finding::new("api.errors", Sev::Ok, format!("{delta} errors"), 1)
    }
}

pub fn eval_spool(files: &[(String, u64)], max_age_s: u64) -> Finding {
    let oldest = files.iter().map(|f| f.1).max().unwrap_or(0);
    if oldest > max_age_s {
        Finding::new("walspool.backlog", Sev::Crit, format!("{} WAL files waiting, oldest {} min: uploads to off-site storage are stalled (journalctl -u pokoin-wal-push)", files.len(), oldest / 60), 1)
    } else {
        Finding::new("walspool.backlog", Sev::Ok, format!("{} waiting", files.len()), 1)
    }
}

fn spool_files(dir: &Path) -> Result<Vec<(String, u64)>> {
    let now = SystemTime::now();
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = entry.metadata()?;
        if name.starts_with('.') || !meta.is_file() {
            continue;
        }
        let age = now.duration_since(meta.modified()?).unwrap_or_default().as_secs();
        out.push((name, age));
    }
    Ok(out)
}

fn newest_dump_age_s(dir: &Path) -> Result<Option<u64>> {
    let dumps = dir.join("dumps");
    if !dumps.is_dir() {
        return Ok(None);
    }
    let now = SystemTime::now();
    let mut best: Option<u64> = None;
    for entry in std::fs::read_dir(&dumps)? {
        let manifest = entry?.path().join("MANIFEST.json");
        if let Ok(meta) = std::fs::metadata(&manifest) {
            let age = now.duration_since(meta.modified()?).unwrap_or_default().as_secs();
            best = Some(best.map_or(age, |b: u64| b.min(age)));
        }
    }
    Ok(best)
}

/// Every finding as a snapshot row, one per check id.
fn snapshot_items(outs: &[CheckOut]) -> Vec<health::Item> {
    let items = outs
        .iter()
        .flat_map(|o| {
            o.findings.iter().map(move |f| health::Item {
                meta: f.meta(),
                sev: f.sev,
                detail: f.detail.clone(),
                prefix: o.prefix.to_string(),
            })
        })
        .collect();
    health::merge(items)
}

pub fn eval_units(units: &[String], ignore: &Regex, scope: &str) -> Vec<Finding> {
    units
        .iter()
        .filter(|u| !ignore.is_match(u))
        .map(|u| {
            let hint = if scope == "user" { "systemctl --user status" } else { "systemctl status" };
            Finding::new(format!("unit.{scope}.{u}"), Sev::Crit, format!("{u} is failed ({hint} {u})"), 1)
        })
        .collect()
}

/// One filesystem against its two thresholds. `warn == crit` (nezopt, the Pi) leaves no warning
/// band: what is left either is enough or it is the mail's business.
pub fn eval_disk(path: &Path, free: u64, warn_gb: u64, crit_gb: u64) -> Finding {
    let name = path.display();
    let gb = free / sys::GB;
    if free < crit_gb * sys::GB {
        Finding::new(format!("disk.{name}"), Sev::Crit, format!("{name} has {gb} GB free (min {crit_gb} GB)"), 1)
    } else if free < warn_gb * sys::GB {
        Finding::new(
            format!("disk.{name}"),
            Sev::Warn,
            format!("{name} has {gb} GB free (warn under {warn_gb} GB, crit under {crit_gb} GB)"),
            1,
        )
    } else {
        Finding::new(format!("disk.{name}"), Sev::Ok, format!("{gb} GB free"), 1)
    }
}

/// The expected units of this host, each answered by `probe` (a bounded `systemctl is-active`). A
/// unit that is not active is Crit, and so is one the probe could not answer for: a systemd that
/// cannot be asked must never read as "everything is running".
pub fn eval_services(probe: &dyn Fn(&str) -> Result<bool>, units: &[String]) -> Vec<Finding> {
    units
        .iter()
        .map(|unit| {
            let key = format!("expected.system.{unit}");
            match probe(unit) {
                Ok(true) => Finding::new(key, Sev::Ok, "active", 1),
                Ok(false) => Finding::new(key, Sev::Crit, format!("{unit} is not active (systemctl status {unit})"), 1),
                Err(err) => Finding::new(key, Sev::Crit, format!("cannot ask whether {unit} is active: {err:#}"), 1),
            }
        })
        .collect()
}

fn run_checks(cfg: &Cfg, state: &mut State, now: i64) -> Vec<CheckOut> {
    let mut outs = Vec::new();
    let psql_rows = |container: &str, sql: &str| -> Result<Vec<Vec<String>>> {
        Ok(sys::rows(&sys::psql(container, &cfg.pg_user, &cfg.pg_db, sql)?))
    };
    match cfg.role {
        Role::Nezopt => {
            outs.push(check("writer", 2, || {
                let rows = psql_rows(&cfg.writer, "select count(*) from pg_stat_activity where backend_type = 'client backend'")?;
                let n = rows.first().and_then(|r| r.first()).ok_or_else(|| anyhow!("no count"))?;
                Ok(vec![eval_connections(num(n)?, cfg.conn_warn, cfg.conn_crit)])
            }));
            outs.push(check("replication", 2, || {
                let rows = psql_rows(&cfg.writer, "select application_name, coalesce(client_addr::text, ''), state, \
                    coalesce(extract(epoch from replay_lag), 0)::float8 from pg_stat_replication")?;
                eval_replication(&rows, cfg.lag_max_s)
            }));
            outs.push(check("slot", 2, || {
                let rows = psql_rows(&cfg.writer, "select slot_name, active::text, coalesce(wal_status, ''), \
                    coalesce(pg_wal_lsn_diff(pg_current_wal_lsn(), restart_lsn), 0)::bigint \
                    from pg_replication_slots where slot_type = 'physical'")?;
                eval_slots(&rows, cfg.slot_warn_gb)
            }));
            if let Some(dir) = cfg.backup_dir.clone() {
                outs.push(check("backup", 1, || {
                    let mut out = Vec::new();
                    if let Some(m) = &cfg.backup_mount {
                        out.push(if sys::is_mountpoint(m) {
                            Finding::new("backup.mount", Sev::Ok, "mounted", 1)
                        } else {
                            Finding::new("backup.mount", Sev::Crit, format!("{} is not mounted: local backups and the restore test cannot run", m.display()), 1)
                        });
                    }
                    let max = cfg.backup_max_age_h * 3600;
                    out.push(match newest_dump_age_s(&dir)? {
                        Some(age) if age <= max => Finding::new("backup.dump-age", Sev::Ok, format!("newest dump {} h old", age / 3600), 1),
                        Some(age) => Finding::new("backup.dump-age", Sev::Crit, format!("newest complete pg_dump is {} h old (max {} h): journalctl --user -u pokoin-pgdump", age / 3600, cfg.backup_max_age_h), 1),
                        None => Finding::new("backup.dump-age", Sev::Crit, format!("no complete pg_dump under {}", dir.display()), 1),
                    });
                    Ok(out)
                }));
            }
        }
        Role::Pi => {
            outs.push(check("replica", 2, || {
                let rows = psql_rows(&cfg.replica, "select pg_is_in_recovery()::text, \
                    coalesce((select status from pg_stat_wal_receiver), 'none'), \
                    (case when pg_last_wal_receive_lsn() is not distinct from pg_last_wal_replay_lsn() then 0 \
                     else coalesce(extract(epoch from now() - pg_last_xact_replay_timestamp()), 0) end)::float8")?;
                eval_replica(rows.first().ok_or_else(|| anyhow!("no row"))?, cfg.lag_max_s)
            }));
            outs.push(check("archiver", 2, || {
                let rows = psql_rows(&cfg.replica, "select current_setting('archive_mode'), archived_count, failed_count, \
                    coalesce(last_failed_wal, ''), (last_failed_time is not null and \
                    (last_archived_time is null or last_failed_time > last_archived_time))::text from pg_stat_archiver")?;
                let status = cfg.replica_pgdata.join("pg_wal/archive_status");
                let ready = if status.is_dir() {
                    let files: Vec<_> = spool_files(&status)?.into_iter().filter(|f| f.0.ends_with(".ready")).collect();
                    Some((files.len(), files.iter().map(|f| f.1).max().unwrap_or(0)))
                } else {
                    None
                };
                eval_archiver(rows.first().ok_or_else(|| anyhow!("no row"))?, ready, cfg.wal_spool_max_age_s)
            }));
            if cfg.wal_spool.is_dir() {
                outs.push(check("walspool", 1, || Ok(vec![eval_spool(&spool_files(&cfg.wal_spool)?, cfg.wal_spool_max_age_s)])));
            }
            let prev = state.metrics;
            let mut sample = None;
            outs.push(check("api", 2, || {
                let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(8)).build();
                let v: serde_json::Value = agent.get(&cfg.metrics_url).call()?.into_json()?;
                let cur = MetricsSample {
                    requests: v["requests"].as_u64().ok_or_else(|| anyhow!("no requests counter"))?,
                    errors: v["errors"].as_u64().ok_or_else(|| anyhow!("no errors counter"))?,
                };
                sample = Some(cur);
                let mut findings = vec![eval_metrics(prev, cur, cfg.metrics_errors_max)];
                if !cfg.health_url.trim().is_empty() {
                    let h: serde_json::Value = match agent.get(&cfg.health_url).call() {
                        Ok(resp) => resp.into_json()?,
                        Err(ureq::Error::Status(_, resp)) => resp.into_json()?,
                        Err(err) => return Err(err.into()),
                    };
                    let ok = h["ok"].as_bool().unwrap_or(false);
                    let ready = h["ready"].as_bool().unwrap_or(false);
                    let db = h["db"].as_bool().unwrap_or(false);
                    let redis = h["redis"].as_bool().unwrap_or(false);
                    findings.push(if ok && ready && db && redis {
                        let rel = h["release"].as_str().unwrap_or("?");
                        let short = &rel[..rel.len().min(12)];
                        Finding::new("api.ready", Sev::Ok, format!("ready (db=true, redis=true, release={short})"), 2)
                    } else {
                        Finding::new(
                            "api.ready",
                            Sev::Crit,
                            format!("pokoin-rust-api not ready (ok={ok}, ready={ready}, db={db}, redis={redis}). next: journalctl -u pokoin-rust-api -n 40"),
                            2,
                        )
                    });
                }
                Ok(findings)
            }));
            if sample.is_some() {
                state.metrics = sample;
            }
        }
        Role::Oracle => {
            // The units p2 exists to run. `is-active` exits non-zero for a unit that is merely
            // inactive, so the answer and the failure of the probe are told apart (`output_answer`).
            let units = cfg.expected_services.clone();
            outs.push(check("expected", 1, move || {
                Ok(eval_services(&|unit| Ok(sys::output_answer("systemctl", &["is-active", unit], SERVICE_TIMEOUT)?.0), &units))
            }));
        }
    }
    outs.push(check("disk", 1, || {
        cfg.disk_paths
            .iter()
            .map(|p| Ok(eval_disk(p, sys::free_bytes(p)?, cfg.disk_warn_gb, cfg.disk_crit_gb)))
            .collect()
    }));
    outs.push(check("unit", 1, || {
        let include_transient = env::get("POKOIN_SENTINEL_INCLUDE_TRANSIENT").as_deref() == Some("1");
        let failed = |user: bool| -> Result<Vec<String>> {
            let units = sys::failed_units(user)?;
            if include_transient {
                return Ok(units);
            }
            let transient = sys::transient_units(user, &units)?;
            Ok(units.into_iter().filter(|u| !transient.contains(u)).collect())
        };
        let mut out = eval_units(&failed(false)?, &cfg.ignore_units, "system");
        if !sys::is_root() {
            out.extend(eval_units(&failed(true)?, &cfg.ignore_units, "user"));
        }
        Ok(out)
    }));
    if cfg.role == Role::Nezopt {
        outs.extend(nezopt::checks(cfg, &nezopt::NezCfg::from_env(), state, now));
        outs.extend(feeds::checks(cfg, &feeds::PriceDb::from_env(), now));
    }
    if let Some(peer) = &cfg.peer_tcp {
        outs.push(check("peer", 2, || {
            let addr = peer.to_socket_addrs()?.next().ok_or_else(|| anyhow!("cannot resolve {peer}"))?;
            Ok(vec![match TcpStream::connect_timeout(&addr, Duration::from_secs(5)) {
                Ok(_) => Finding::new(format!("peer.{peer}"), Sev::Ok, "reachable", 2),
                Err(e) => Finding::new(format!("peer.{peer}"), Sev::Crit, format!("cannot reach the writer at {peer}: {e}"), 2),
            }])
        }));
    }
    outs
}


fn marketplace_probe_ok(outs: &[CheckOut]) -> Option<bool> {
    outs.iter()
        .find(|o| o.prefix == "marketplace" && o.complete)
        .and_then(|o| o.findings.iter().find(|f| f.key == "marketplace.web"))
        .map(|f| f.sev == Sev::Ok)
}

pub fn run(role: Role, dry_run: bool) -> Result<()> {
    let cfg = Cfg::from_env(role)?;
    let path = env::state_dir().join(format!("sentinel-{}.json", role.slug()));
    let mut state: State = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let prev = state.alerts.clone();
    let now = chrono::Utc::now().timestamp();
    let mut outs = run_checks(&cfg, &mut state, now);
    // The Pi being offline alerts once, from pi-health; its dependants stay quiet meanwhile.
    if role == Role::Nezopt {
        if let Some(since) = crate::pi::down_since() {
            println!("pi-health: Pi offline since {since}; muted {} Pi-dependent finding(s)", crate::pi::mute(&mut outs, since, now));
        }
    }
    let (next, events) = plan(&prev, &outs, now, cfg.remind_s);
    let immediate = env::immediate_regex_with_extras("POKOIN_SENTINEL_IMMEDIATE");
    let (mail_events, digest_events) = split_events(&events, &prev, immediate.as_ref());
    let mail_active = next.iter()
        .filter(|(key, _)| immediate.as_ref().is_none_or(|re| re.is_match(key)))
        .map(|(key, state)| (key.clone(), state.clone())).collect();

    let active: Vec<String> = next.iter().filter(|(_, s)| s.sev != Sev::Ok).map(|(k, s)| format!("{} {k}: {}", s.sev.label(), s.detail)).collect();
    for o in &outs {
        for f in &o.findings {
            println!("{:4} {} — {}", f.sev.label(), f.key, f.detail);
        }
    }
    // The Secretary snapshot and its pushes (nezopt only).
    let host = env::hostname();
    let snap = (role == Role::Nezopt).then(|| {
        let items = snapshot_items(&outs);
        let incomplete: BTreeSet<String> = outs.iter().filter(|o| !o.complete).map(|o| o.prefix.to_string()).collect();
        let (tracks, pushes) = health::track(&state.health, &items, &incomplete, now);
        let snap = health::snapshot(&host, now, nezopt::metrics(), &items, &tracks);
        println!("snapshot: {} checks, {} (overall {})", items.len(), health::summary(&items), snap.overall);
        for i in items.iter().filter(|i| i.sev != Sev::Ok) {
            println!("  {:4} {} [{}] {}", health::state_str(i.sev), i.meta.id, i.meta.group, i.detail);
        }
        let pushes = if immediate.is_some() {
            mail_events.iter().map(|e| {
                let meta = outs.iter().flat_map(|o| &o.findings).find(|f| f.key == e.key)
                    .map(|f| f.meta()).unwrap_or_else(|| Meta::legacy(&e.key));
                health::Push {
                    kind: if e.kind == EventKind::Resolved { health::PushKind::Recovered } else { health::PushKind::Crit },
                    id: meta.id, name: meta.name, detail: e.detail.clone(),
                }
            }).collect()
        } else {
            pushes
        };
        (snap, tracks, pushes)
    });

    if dry_run {
        for e in &mail_events {
            println!("event {:?} {}", e.kind, e.key);
        }
        for e in &digest_events {
            println!("digest {:?} {}", e.kind, e.key);
        }
        if let Some((snap, _, pushes)) = &snap {
            for p in pushes {
                println!("push {:?} {} — {}", p.kind, p.dedup_key(&host), p.title(&host));
            }
            if env::get("POKOIN_SENTINEL_PRINT_SNAPSHOT").is_some() {
                println!("{}", serde_json::to_string_pretty(snap)?);
            }
        }
        if role == Role::Nezopt {
            crate::faults::sentinel_phase(true, marketplace_probe_ok(&outs));
        }
        return Ok(());
    }

    if let Some((snap, mut tracks, pushes)) = snap {
        let client = secretary::Client::from_env();
        match client.post("/v1/system/health", &serde_json::to_value(&snap)?) {
            Ok(_) => {}
            Err(err) => secretary::log_err("POST /v1/system/health", &err),
        }
        let mut failed = Vec::new();
        for p in &pushes {
            if let Err(err) = client.notify(&p.title(&host), &p.detail, &p.dedup_key(&host)) {
                secretary::log_err(&format!("notify {}", p.id), &err);
                failed.push(p.clone());
            }
        }
        health::undelivered(&mut tracks, &state.health, &failed, now);
        state.health = tracks;
    }

    let mut delivered = true;
    if !mail_events.is_empty() {
        let (subject, body) = render(&mail_events, &mail_active, now);
        let mut counts = crate::mail_html::SummaryCounts::default();
        for o in &outs {
            for f in &o.findings {
                match f.sev {
                    Sev::Ok => counts.ok += 1,
                    Sev::Warn => counts.warn += 1,
                    Sev::Crit => counts.crit += 1,
                }
            }
        }
        let icon = crate::mail_html::sentinel_subject_icon(&mail_events, &mail_active);
        let html = crate::mail_html::render_sentinel_html(&mail_events, &mail_active, Some(counts), &host, now);
        if let Err(err) = mail::send_html(&mail::subject_icon(icon, &subject), &body, &html) {
            eprintln!("{err:#}");
            delivered = false;
        }
    }
    state.alerts = if delivered { next } else { rollback(&prev, next, &mail_events) };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&state)?)?;
    std::fs::rename(&tmp, &path)?;
    // Only durable consumed events go into the digest, including when mail failed.
    for e in &digest_events {
        digest::record("check", &e.key, e.sev.label(), &e.detail);
    }

    let slug = hc::slug_for_unit(&hc::host_prefix(), "pokoin-sentinel.service");
    let summary = if active.is_empty() { "all clear".to_string() } else { active.join("\n") };
    let kind = if delivered { hc::Kind::Success } else { hc::Kind::Fail };
    if let Err(err) = hc::ping(&slug, kind, &summary) {
        eprintln!("{err:#}");
    }
    if role == Role::Nezopt {
        crate::faults::sentinel_phase(false, marketplace_probe_ok(&outs));
    }
    if delivered { Ok(()) } else { Err(anyhow!("alert mail not delivered; will retry next run")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(prefix: &'static str, findings: Vec<Finding>) -> CheckOut {
        CheckOut { prefix, findings, complete: true }
    }

    fn f(key: &str, sev: Sev, confirm: u32) -> Finding {
        Finding::new(key, sev, "d", confirm)
    }

    #[test]
    fn immediate_split_and_rollback_only_mailed_events() {
        let re = Regex::new("^urgent").unwrap();
        let findings = vec![f("urgent.crit", Sev::Crit, 1), f("urgent.warn", Sev::Warn, 1), f("other.crit", Sev::Crit, 1)];
        let (next, events) = plan(&BTreeMap::new(), &[out("urgent", findings)], 100, 1000);
        let (mailed, deferred) = split_events(&events, &BTreeMap::new(), Some(&re));
        assert_eq!(mailed.iter().map(|e| e.key.as_str()).collect::<Vec<_>>(), vec!["urgent.crit"]);
        assert_eq!(deferred.len(), 2);
        let rolled = rollback(&BTreeMap::new(), next, &mailed);
        assert!(!rolled["urgent.crit"].alerted);
        assert!(rolled["urgent.warn"].alerted);
        assert!(rolled["other.crit"].alerted);
        let (_, retry) = plan(&rolled, &[out("urgent", vec![f("urgent.crit", Sev::Crit, 1), f("urgent.warn", Sev::Warn, 1), f("other.crit", Sev::Crit, 1)])], 200, 1000);
        assert_eq!(retry.len(), 1);
        assert_eq!(retry[0].key, "urgent.crit");
        let (legacy, deferred) = split_events(&events, &BTreeMap::new(), None);
        assert_eq!(legacy, events);
        assert!(deferred.is_empty());
    }

    #[test]
    fn split_drops_unmatched_reminders_and_only_resolves_mailed_crit() {
        let re = Regex::new("^urgent").unwrap();
        let (mut prev, _) = plan(&BTreeMap::new(), &[out("urgent", vec![
            f("urgent.crit", Sev::Crit, 1), f("urgent.warn", Sev::Warn, 1),
            f("urgent.unalerted", Sev::Crit, 1), f("other.crit", Sev::Crit, 1),
        ])], 100, 1000);
        prev.get_mut("urgent.unalerted").unwrap().alerted = false;
        let events: Vec<_> = prev.keys().map(|key| Event {
            kind: EventKind::Resolved, key: key.clone(), sev: Sev::Ok, detail: "cleared".into(), since: 0,
        }).collect();
        let (mailed, deferred) = split_events(&events, &prev, Some(&re));
        assert_eq!(mailed.len(), 1);
        assert_eq!(mailed[0].key, "urgent.crit");
        assert!(deferred.is_empty());
        let reminder = Event { kind: EventKind::Reminder, key: "other.crit".into(), sev: Sev::Crit, detail: "d".into(), since: 0 };
        let (mailed, deferred) = split_events(&[reminder], &prev, Some(&re));
        assert!(mailed.is_empty() && deferred.is_empty());
        let escalated = Event { kind: EventKind::Escalated, key: "other.crit".into(), sev: Sev::Crit, detail: "d".into(), since: 0 };
        assert_eq!(split_events(&[escalated], &prev, Some(&re)).1.len(), 1);
    }

    #[test]
    fn existing_alerts_are_not_replayed_when_filter_is_enabled() {
        let findings = || vec![f("urgent.crit", Sev::Crit, 1), f("other.warn", Sev::Warn, 1)];
        let (prev, _) = plan(&BTreeMap::new(), &[out("urgent", findings())], 100, 1000);
        let (_, events) = plan(&prev, &[out("urgent", findings())], 200, 1000);
        let (mailed, deferred) = split_events(&events, &prev, Some(&Regex::new("^urgent").unwrap()));
        assert!(mailed.is_empty() && deferred.is_empty());
    }

    #[test]
    fn old_state_without_temp_samples_loads() {
        let s: State = serde_json::from_str("{}").unwrap();
        assert!(s.temp_samples.is_empty());
        let s: State = serde_json::from_str(r#"{"k3s_last_run": 5, "temp_samples": [[10, 91.5]]}"#).unwrap();
        assert_eq!((s.k3s_last_run, s.temp_samples), (5, vec![(10, 91.5)]));
    }

    #[test]
    fn fires_after_confirm_then_reminds_then_resolves() {
        let remind = 3600;
        let (s1, e1) = plan(&BTreeMap::new(), &[out("writer", vec![f("writer.connections", Sev::Crit, 2)])], 0, remind);
        assert!(e1.is_empty(), "first sighting only arms the alert");
        let (s2, e2) = plan(&s1, &[out("writer", vec![f("writer.connections", Sev::Crit, 2)])], 300, remind);
        assert_eq!(e2.len(), 1);
        assert_eq!(e2[0].kind, EventKind::Firing);
        let (s3, e3) = plan(&s2, &[out("writer", vec![f("writer.connections", Sev::Crit, 2)])], 600, remind);
        assert!(e3.is_empty());
        let (s4, e4) = plan(&s3, &[out("writer", vec![f("writer.connections", Sev::Crit, 2)])], 300 + remind, remind);
        assert_eq!(e4[0].kind, EventKind::Reminder);
        let (s5, e5) = plan(&s4, &[out("writer", vec![f("writer.connections", Sev::Ok, 2)])], 4000, remind);
        assert_eq!(e5[0].kind, EventKind::Resolved);
        assert!(s5.is_empty());
    }

    #[test]
    fn warn_to_crit_escalates_and_unalerted_blips_stay_quiet() {
        let (s1, _) = plan(&BTreeMap::new(), &[out("writer", vec![f("writer.connections", Sev::Warn, 1)])], 0, 9999);
        let (_, e2) = plan(&s1, &[out("writer", vec![f("writer.connections", Sev::Crit, 1)])], 60, 9999);
        assert_eq!(e2[0].kind, EventKind::Escalated);
        let (s3, _) = plan(&BTreeMap::new(), &[out("replica", vec![f("replica.lag", Sev::Crit, 2)])], 0, 9999);
        let (s4, e4) = plan(&s3, &[out("replica", vec![f("replica.lag", Sev::Ok, 2)])], 60, 9999);
        assert!(e4.is_empty() && s4.is_empty(), "one bad run below confirm never mails");
    }

    #[test]
    fn vanished_unit_resolves_but_failed_check_keeps_state() {
        let (s1, e1) = plan(&BTreeMap::new(), &[out("unit", vec![f("unit.user.x.service", Sev::Crit, 1)])], 0, 9999);
        assert_eq!(e1[0].kind, EventKind::Firing);
        let broken = CheckOut { prefix: "unit", findings: vec![f("unit.check", Sev::Crit, 1)], complete: false };
        let (s2, e2) = plan(&s1, &[broken], 60, 9999);
        assert!(s2.contains_key("unit.user.x.service"), "unknown is not resolved");
        assert!(e2.iter().all(|e| e.key == "unit.check"));
        let (s3, e3) = plan(&s2, &[out("unit", vec![])], 120, 9999);
        assert!(e3.iter().any(|e| e.kind == EventKind::Resolved && e.key == "unit.user.x.service"));
        assert!(!s3.contains_key("unit.user.x.service"));
    }

    #[test]
    fn rollback_retries_undelivered_events() {
        let (s1, _) = plan(&BTreeMap::new(), &[out("disk", vec![f("disk./", Sev::Crit, 1)])], 0, 9999);
        let (s2, e2) = plan(&BTreeMap::new(), &[out("disk", vec![f("disk./", Sev::Crit, 1)])], 0, 9999);
        let rolled = rollback(&BTreeMap::new(), s2, &e2);
        assert!(!rolled["disk./"].alerted);
        let (_, e3) = plan(&rolled, &[out("disk", vec![f("disk./", Sev::Crit, 1)])], 60, 9999);
        assert_eq!(e3[0].kind, EventKind::Firing);
        // An undelivered resolve keeps the alert so the next run resolves it again.
        let (s4, e4) = plan(&s1, &[out("disk", vec![f("disk./", Sev::Ok, 1)])], 60, 9999);
        let rolled = rollback(&s1, s4, &e4);
        assert!(rolled["disk./"].alerted);
    }

    #[test]
    fn thresholds() {
        assert_eq!(eval_connections(99, 100, 120).sev, Sev::Ok);
        assert_eq!(eval_connections(100, 100, 120).sev, Sev::Warn);
        assert_eq!(eval_connections(121, 100, 120).sev, Sev::Crit);

        let r = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let rep = eval_replication(&[r(&["walreceiver", "192.168.178.46", "streaming", "0.4"])], 60.0).unwrap();
        assert!(rep.iter().all(|f| f.sev == Sev::Ok));
        let rep = eval_replication(&[], 60.0).unwrap();
        assert_eq!(rep[0].sev, Sev::Crit);
        let rep = eval_replication(&[r(&["walreceiver", "x", "streaming", "75"])], 60.0).unwrap();
        assert_eq!(rep[1].sev, Sev::Crit);

        let slots = eval_slots(&[r(&["pokoin_pi_replica", "t", "reserved", "0"]), r(&["old", "f", "extended", "45000000000"]), r(&["gone", "f", "lost", "0"])], 40).unwrap();
        assert_eq!(slots.iter().map(|f| f.sev).collect::<Vec<_>>(), vec![Sev::Ok, Sev::Warn, Sev::Crit]);

        let rep = eval_replica(&r(&["t", "streaming", "0"]), 60.0).unwrap();
        assert!(rep.iter().all(|f| f.sev == Sev::Ok));
        let rep = eval_replica(&r(&["t", "none", "0"]), 60.0).unwrap();
        assert_eq!(rep[1].sev, Sev::Crit);
        let rep = eval_replica(&r(&["f", "none", "0"]), 60.0).unwrap();
        assert_eq!(rep[0].sev, Sev::Crit);
        // The live queries cast with ::text, so Postgres answers true/false, not t/f.
        let rep = eval_replica(&r(&["true", "streaming", "0"]), 60.0).unwrap();
        assert!(rep.iter().all(|f| f.sev == Sev::Ok));
        let rep = eval_replica(&r(&["false", "streaming", "0"]), 60.0).unwrap();
        assert_eq!(rep[0].sev, Sev::Crit);
        assert_eq!(eval_archiver(&r(&["always", "10", "1", "0000000100000095000000AA", "true"]), None, 900).unwrap()[0].sev, Sev::Crit);
        assert_eq!(eval_archiver(&r(&["always", "10", "1", "x", "false"]), None, 900).unwrap()[0].sev, Sev::Ok);

        assert!(eval_archiver(&r(&["off", "0", "0", "", "f"]), Some((50, 9999)), 900).unwrap().is_empty());
        assert_eq!(eval_archiver(&r(&["always", "10", "1", "0000000100000095000000AA", "t"]), None, 900).unwrap()[0].sev, Sev::Crit);
        assert_eq!(eval_archiver(&r(&["always", "10", "1", "x", "f"]), None, 900).unwrap()[0].sev, Sev::Ok);
        // exit 126 leaves failed_count at 0: only the .ready backlog shows it.
        let a = eval_archiver(&r(&["always", "0", "0", "", "f"]), Some((3, 1200)), 900).unwrap();
        assert_eq!((a[0].sev, a[1].sev), (Sev::Ok, Sev::Crit));
        assert_eq!(eval_archiver(&r(&["always", "9", "0", "", "f"]), Some((1, 20)), 900).unwrap()[1].sev, Sev::Ok);
    }

    #[test]
    fn metrics_delta_handles_restart() {
        let p = Some(MetricsSample { requests: 1000, errors: 10 });
        assert_eq!(eval_metrics(None, MetricsSample { requests: 5, errors: 500 }, 25).sev, Sev::Ok);
        assert_eq!(eval_metrics(p, MetricsSample { requests: 1100, errors: 20 }, 25).sev, Sev::Ok);
        assert_eq!(eval_metrics(p, MetricsSample { requests: 1100, errors: 40 }, 25).sev, Sev::Warn);
        assert_eq!(eval_metrics(p, MetricsSample { requests: 50, errors: 30 }, 25).sev, Sev::Warn);
        assert_eq!(eval_metrics(p, MetricsSample { requests: 50, errors: 3 }, 25).sev, Sev::Ok);
    }

    #[test]
    fn default_ignore_list_skips_desktop_and_transient_units() {
        let re = Regex::new(DEFAULT_IGNORE_UNITS).unwrap();
        let units: Vec<String> = ["run-p1-i2.service", "app-grok-bot-1.scope", "pipewire.service", "pipewire.socket", "dconf.service",
            "pokoin-all-cardtrader-daily.service", "tailscale-nextcloud-setup.service"].iter().map(|s| s.to_string()).collect();
        let keys: Vec<_> = eval_units(&units, &re, "user").into_iter().map(|f| f.key).collect();
        assert_eq!(keys, vec!["unit.user.pokoin-all-cardtrader-daily.service", "unit.user.tailscale-nextcloud-setup.service"]);
    }

    #[test]
    fn spool_age() {
        assert_eq!(eval_spool(&[], 900).sev, Sev::Ok);
        assert_eq!(eval_spool(&[("a".into(), 30), ("b".into(), 901)], 900).sev, Sev::Crit);
    }

    #[test]
    fn every_role_owns_one_state_file() {
        // Two roles in one file would mute each other's findings: nezopt and Oracle differ only here.
        assert_eq!((Role::Nezopt.slug(), Role::Pi.slug(), Role::Oracle.slug()), ("nezopt", "pi", "oracle"));
    }

    #[test]
    fn disk_thresholds_warn_early_only_where_a_band_was_asked_for() {
        let root = Path::new("/");
        let gb = sys::GB;
        assert_eq!(eval_disk(root, 20 * gb, 15, 8).sev, Sev::Ok);
        assert_eq!(eval_disk(root, 15 * gb, 15, 8).sev, Sev::Ok, "the warn threshold is exclusive");
        assert_eq!(eval_disk(root, 14 * gb, 15, 8).sev, Sev::Warn);
        assert_eq!(eval_disk(root, 8 * gb, 15, 8).sev, Sev::Warn, "the crit threshold is exclusive, as ever");
        assert_eq!(eval_disk(root, 7 * gb, 15, 8).sev, Sev::Crit);

        // nezopt and the Pi pass warn == crit: no band, and the wording they have always used.
        let crit = eval_disk(root, 9 * gb, 10, 10);
        assert_eq!((crit.sev, crit.detail.as_str()), (Sev::Crit, "/ has 9 GB free (min 10 GB)"));
        let ok = eval_disk(Path::new("/srv/pokoin"), 10 * gb, 10, 10);
        assert_eq!((ok.sev, ok.detail.as_str()), (Sev::Ok, "10 GB free"));
        assert_eq!(ok.key, "disk./srv/pokoin");
    }

    #[test]
    fn an_expected_unit_that_cannot_be_asked_is_not_a_pass() {
        let units: Vec<String> = ["stalwart.service", "caddy.service"].iter().map(|u| (*u).to_string()).collect();
        let on = |_: &str| -> Result<bool> { Ok(true) };
        let off = |_: &str| -> Result<bool> { Ok(false) };
        let broken = |_: &str| -> Result<bool> { Err(anyhow!("systemctl timed out after 5s")) };

        let got = eval_services(&on, &units);
        assert!(got.iter().all(|f| f.sev == Sev::Ok));
        assert_eq!((got[0].key.as_str(), got[0].detail.as_str()), ("expected.system.stalwart.service", "active"));
        assert_eq!(got[0].confirm, 1, "a unit that exists to run alerts on its first bad run");

        let got = eval_services(&off, &units);
        assert!(got.iter().all(|f| f.sev == Sev::Crit), "{got:?}");
        assert!(got[1].detail.contains("caddy.service is not active"), "{}", got[1].detail);

        let got = eval_services(&broken, &units);
        assert_eq!(got[0].sev, Sev::Crit);
        assert!(got[0].detail.contains("cannot ask"), "{}", got[0].detail);
        assert!(got[0].detail.contains("timed out"), "the probe's own reason travels to the mail");
        assert!(eval_services(&on, &[]).is_empty(), "no expected units is no findings, not a Crit");
    }

    #[test]
    fn the_oracle_role_defaults_to_the_mail_and_bot_host() {
        let guard = crate::env::ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let keys = [
            "POKOIN_SENTINEL_DISK_PATHS",
            "POKOIN_SENTINEL_DISK_MIN_GB",
            "POKOIN_SENTINEL_DISK_WARN_GB",
            "POKOIN_SENTINEL_EXPECTED_SERVICES",
            "POKOIN_SENTINEL_PEER_TCP",
        ];
        for key in keys {
            std::env::remove_var(key);
        }

        let oracle = Cfg::from_env(Role::Oracle).unwrap();
        assert_eq!(oracle.disk_paths, vec![PathBuf::from("/")]);
        assert_eq!((oracle.disk_warn_gb, oracle.disk_crit_gb), (15, 8));
        assert_eq!(
            oracle.expected_services,
            DEFAULT_ORACLE_SERVICES.split(',').map(str::to_string).collect::<Vec<_>>()
        );
        assert_eq!(oracle.peer_tcp, None, "p2 has no writer to reach over the tailnet");

        // The Postgres hosts are untouched by the new thresholds: one band, the old numbers.
        let nezopt = Cfg::from_env(Role::Nezopt).unwrap();
        let pi = Cfg::from_env(Role::Pi).unwrap();
        assert_eq!((nezopt.disk_warn_gb, nezopt.disk_crit_gb), (40, 40));
        assert_eq!((pi.disk_warn_gb, pi.disk_crit_gb), (10, 10));
        assert_eq!(pi.disk_paths, vec![PathBuf::from("/"), PathBuf::from("/srv/pokoin")]);
        assert!(nezopt.expected_services.is_empty() && pi.expected_services.is_empty());

        // Every knob still wins, and the unit list is trimmed with no holes in it.
        std::env::set_var("POKOIN_SENTINEL_DISK_WARN_GB", "20");
        std::env::set_var("POKOIN_SENTINEL_EXPECTED_SERVICES", " stalwart.service , caddy.service ,, ");
        std::env::set_var("POKOIN_SENTINEL_PEER_TCP", "192.168.178.47:25433");
        let tuned = Cfg::from_env(Role::Oracle).unwrap();
        assert_eq!((tuned.disk_warn_gb, tuned.disk_crit_gb), (20, 8));
        assert_eq!(tuned.expected_services, vec!["stalwart.service".to_string(), "caddy.service".to_string()]);
        assert_eq!(tuned.peer_tcp.as_deref(), Some("192.168.178.47:25433"));
        for key in keys {
            std::env::remove_var(key);
        }
        drop(guard);
    }
}
