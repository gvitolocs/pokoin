//! `pokoin-ops idle-guard`: suspend the host once it has genuinely been idle, and never on a doubt.
//!
//! The host this runs on (see `deploy/ops/nezopt-power/`) is the one that builds, embeds and
//! serves: sleeping it is cheap only while nothing needs it. Two rules come from the verified
//! `ops_policy::idle_suspend_decision` and are not tradeable, and the probes around them are
//! deliberately fail-closed — a probe that fails is recorded as a blocker, so an uncertainty keeps
//! the machine awake rather than cutting a run short:
//!
//! - any active blocker means no suspend, and resets the idle clock;
//! - the post-wake grace (`--min-uptime-secs` since the last boot, resume or wake) is never suspended
//!   inside, so a job that woke the host with WoL or a resume is not cut off mid-run.
//!
//! `idle_since` and `wake_ts` live in one small JSON state file. The gap between two ticks of the
//! timer is what tells a resume from a long idle stretch: the timer cannot be ten minutes late on a
//! machine that stayed up, so a gap over `WAKE_JUMP_S` re-opens the grace window. A sleep shorter than
//! that leaves no gap, so the tick after the guard's own recorded suspend re-opens it as well.

use crate::{env, ops_policy, sys};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_MIN_IDLE_S: u64 = 1800;
pub const DEFAULT_MIN_UPTIME_S: u64 = 900;
pub const DEFAULT_LOAD_MAX: f64 = 1.5;
/// The host-wide "do not sleep on me" flag; anything creating it stops a suspend.
pub const DEFAULT_INHIBIT_FILE: &str = "/run/nezopt-no-sleep";
/// The same flag of the login user, read whatever `--inhibit-file` says.
pub const USER_INHIBIT_FILE: &str = ".local/state/nezopt-no-sleep";
pub const STATE_FILE: &str = "idle-guard.json";
/// The `$XDG_STATE_HOME` subdirectory the spec puts the clock in.
pub const SUBDIR: &str = "pokoin-ops";
/// A tick gap longer than this is a resume, not a late timer: the grace window starts over.
pub const WAKE_JUMP_S: u64 = 600;
/// Every probe is bounded: the guard runs as a oneshot with `TimeoutStartSec=60s`.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
pub const SUSPEND_TIMEOUT: Duration = Duration::from_secs(15);
/// The gpu-lease ledger directory, under the state home of whoever runs the guard.
pub const GPU_LEASE_DIR: &str = ".local/state/gpu-lease";
pub const GPU_LEASE_LEDGER: &str = "ledger.json";
pub const GPU_LEASE_HOLD: &str = "qwen-hold.json";
/// The lease tool itself, whose presence says a missing ledger directory is a gap and not an absence.
pub const GPU_LEASE_BIN: &str = "bin/gpu-lease";
/// Where the login user's scopes live in the kernel's own cgroup tree: readable as root and as that
/// user alike, so lane detection does not need a bus.
pub const USER_SLICE: &str = "/sys/fs/cgroup/user.slice";
/// How far below `user.slice` a lane scope can sit (`user-<uid>.slice/user@<uid>.service/<slice>/…`),
/// and how deep the walk goes: the cgroup tree is shallow and never followed through a symlink.
pub const LANE_CGROUP_DEPTH: usize = 6;

/// Processes whose command line means somebody is working on this host. Substring matches, because
/// the same tool runs under wrappers (`bwrap`, a versioned path, a `-` suffix per VM or job).
pub const BUSY_PROCS: [&str; 15] = [
    "qemu-system-",
    "qodercli",
    "rclone",
    "rsync",
    "pg_dump",
    "embed-new-",
    "llama-server",
    "cargo",
    "rustc",
    "blaze",
    "gpu-lease",
    "run-all-cardtrader-daily",
    "pg_restore",
    "wal-g",
    "fill-missing-artists",
];
/// `pokoin-ops` runs this guard too, so only these subcommands of it are work worth staying awake for.
pub const OPS_BUSY_ARGS: [&str; 2] = ["backup", "restore-test"];
/// What a lane runs: the CLI of the lane tool and its two long-lived subcommands. The scope name is
/// gone by the time a wrapper has exec'd the job, so the command line is what identifies a lane.
pub const LANE_PROCS: [&str; 3] = ["qoder-lane", "lane __runner", "lane clean-exec"];
/// A lease entry that names one of these has let go of the card.
pub const LEASE_RELEASED: [&str; 7] = ["released", "finished", "completed", "done", "expired", "ended", "inactive"];
/// The fields of a lease entry that carry its state word.
const LEASE_STATE_KEYS: [&str; 4] = ["state", "status", "phase", "result"];

/// `pokoin-ops idle-guard`, every option with its default.
#[derive(Debug, Clone, clap::Args)]
pub struct Opts {
    /// Suspend only after the host has been idle this long, with no blocker seen.
    #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_MIN_IDLE_S)]
    pub min_idle_secs: u64,
    /// Never suspend this soon after a boot, a wake or a resume.
    #[arg(long, value_name = "SECONDS", default_value_t = DEFAULT_MIN_UPTIME_S)]
    pub min_uptime_secs: u64,
    /// Suspend only while the 5-minute load average stays at or below this.
    #[arg(long, value_name = "LOAD", default_value_t = DEFAULT_LOAD_MAX)]
    pub load_max: f64,
    /// Where the idle/wake clock is kept; defaults to `$XDG_STATE_HOME/pokoin-ops/idle-guard.json`.
    #[arg(long, value_name = "PATH")]
    pub state_file: Option<PathBuf>,
    /// Where the gpu-lease ledger is; defaults to `$HOME/.local/state/gpu-lease`, which a root service
    /// has to be told because its own `$HOME` is not the login user's.
    #[arg(long, value_name = "PATH")]
    pub lease_dir: Option<PathBuf>,
    #[arg(long, value_name = "PATH", default_value = DEFAULT_INHIBIT_FILE)]
    pub inhibit_file: PathBuf,
    /// Evaluate and print the decision; never write state and never call `systemctl suspend`.
    #[arg(long)]
    pub dry_run: bool,
}

/// The thresholds of `Opts` are the CLI's own defaults; `dry_run` is not, because a hand-built `Opts`
/// is a fixture and a fixture must never suspend a host. The unit line of
/// `deploy/ops/nezopt-power/nezopt-idle-guard.service` is what asks for the real thing.
impl Default for Opts {
    fn default() -> Self {
        Opts {
            min_idle_secs: DEFAULT_MIN_IDLE_S,
            min_uptime_secs: DEFAULT_MIN_UPTIME_S,
            load_max: DEFAULT_LOAD_MAX,
            state_file: None,
            lease_dir: None,
            inhibit_file: PathBuf::from(DEFAULT_INHIBIT_FILE),
            dry_run: true,
        }
    }
}

/// What the previous ticks learned, kept across a suspend so the grace window survives the sleep.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GuardState {
    /// Start of the current idle stretch; `0` means no stretch is running.
    #[serde(default)]
    pub idle_since: u64,
    /// Last tick of this guard; a long gap means the host slept through it.
    #[serde(default)]
    pub last_tick_ts: u64,
    /// When the host last woke, booted or resumed: the edge of the grace window.
    #[serde(default)]
    pub wake_ts: u64,
    /// When this guard last asked the host to suspend.
    #[serde(default)]
    pub last_suspend_ts: u64,
}

/// The 5-minute load average: the second field of `/proc/loadavg` (`0.51 0.56 0.60 1/389 12345`).
pub fn parse_loadavg(text: &str) -> Option<f64> {
    text.split_whitespace().nth(1).and_then(|v| v.parse().ok())
}

/// Whole seconds since boot: the first field of `/proc/uptime` (`12345.67 23456.78`).
pub fn parse_uptime_secs(text: &str) -> Option<u64> {
    text.split_whitespace().next()?.split('.').next()?.parse().ok()
}

/// Which busy pattern this `/proc/<pid>/cmdline` matches, with its NUL separators already turned
/// into spaces: a needle matches the command and its arguments alike.
pub fn busy_proc_match(cmdline: &str) -> Option<&'static str> {
    if cmdline.contains("pokoin-ops") && OPS_BUSY_ARGS.iter().any(|arg| cmdline.contains(arg)) {
        return Some("pokoin-ops");
    }
    BUSY_PROCS.iter().copied().find(|pattern| cmdline.contains(pattern))
}

/// `true` when the gap since the previous tick is too long for the timer: the host slept, so the
/// grace window reopens. A first ever run (`last_tick_ts == 0`) is not a resume.
pub fn is_wake_gap(last_tick_ts: u64, now: u64) -> bool {
    last_tick_ts > 0 && now.saturating_sub(last_tick_ts) > WAKE_JUMP_S
}

/// `true` when this tick is the first one after a suspend the guard itself asked for, however short
/// the sleep was: a suspend under `WAKE_JUMP_S` leaves no tick gap to read, so its own recorded
/// timestamp — with no wake recorded after it — is the only evidence there was one. Without this a
/// five-minute sleep would let the next tick find the idle clock untouched and suspend again at once.
pub fn is_short_suspend_wake(last_suspend_ts: u64, wake_ts: u64, now: u64) -> bool {
    last_suspend_ts > 0 && wake_ts <= last_suspend_ts && now >= last_suspend_ts
}

/// The `lane-*` scope units in `systemctl list-units` output (the unit is its first column).
pub fn parse_lane_scopes(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|unit| unit.starts_with("lane-") && unit.ends_with(".scope"))
        .map(str::to_string)
        .collect()
}

/// The live lanes under `user.slice`, as `lane-cgroup:<name>`: a `lane-*.scope` directory with a
/// process in its `cgroup.procs`. An empty one is a cgroup the kernel has not garbage-collected yet,
/// which is no lane. A directory that cannot be read simply yields nothing: the `/proc` scan and the
/// unit query are the other two ways in, and a host without a cgroup v2 tree must not be un-sleepable.
pub fn lane_cgroup_blockers(root: &Path) -> Vec<String> {
    let mut found = BTreeSet::new();
    walk_lanes(root, 0, &mut found);
    found.into_iter().collect()
}

fn walk_lanes(dir: &Path, depth: usize, found: &mut BTreeSet<String>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(true) = entry.file_type().map(|t| t.is_dir()) else { continue };
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if name.starts_with("lane-") && name.ends_with(".scope")
            && std::fs::read_to_string(path.join("cgroup.procs")).is_ok_and(|procs| !procs.trim().is_empty())
        {
            found.insert(format!("lane-cgroup:{name}"));
        }
        if depth + 1 < LANE_CGROUP_DEPTH {
            walk_lanes(&path, depth + 1, found);
        }
    }
}

/// An established TCP connection to sshd is a session on this host whether or not anyone ever logged
/// in to write a utmp record, so one line of `ss` output is a blocker.
pub fn ssh_tcp_blocker(text: &str) -> Option<&'static str> {
    text.lines().any(|line| !line.trim().is_empty()).then_some("ssh:tcp-22")
}

/// One row of `loginctl list-sessions` (`SESSION UID USER SEAT TTY`, with `-` for what a session has
/// not got): only the seat0 desktop belongs to the machine's own screen. A session with no seat is
/// sshd's, and a `pts/*` one is a shell somebody is typing into.
pub fn is_remote_session_row(line: &str) -> bool {
    let fields: Vec<&str> = line.split_whitespace().collect();
    // Fewer than three columns is a blank line or a fragment, not a session row.
    if fields.len() < 3 {
        return false;
    }
    let seat = fields.get(3).copied().unwrap_or("-");
    let tty = fields.get(4).copied().unwrap_or("-");
    seat != "seat0" || tty.starts_with("pts/")
}

pub fn remote_session_blocker(text: &str) -> Option<&'static str> {
    text.lines().any(is_remote_session_row).then_some("session:remote")
}

/// One row of `systemd-inhibit --list` (`WHO UID PID USER TTY WHAT WITH WHY MODE`): a `sleep` lock
/// taken to `block` is an explicit request not to suspend, and `wait` or `follow` alone is not.
pub fn is_sleep_block_row(line: &str) -> bool {
    let lower = line.to_lowercase();
    lower.contains("sleep") && lower.contains("block")
}

/// A `sleep`/`block` inhibitor anywhere in the list holds the whole host up.
pub fn inhibit_lock_blocker(text: &str) -> Option<&'static str> {
    text.lines().any(is_sleep_block_row).then_some("systemd-inhibit")
}

/// The PIDs of every `gpu-lease` holder in a ledger that is still alive. The file is the lease
/// tool's, not ours, so the whole JSON tree is walked: any `pid`/`pids` of an entry that does not
/// say it released counts. Anything that is not JSON is an error, which the caller turns into a
/// blocker rather than a pass.
pub fn lease_live_pids(text: &str, alive: &dyn Fn(u64) -> bool) -> Result<Vec<u64>> {
    let root: Value = serde_json::from_str(text).context("not valid JSON")?;
    let mut out = Vec::new();
    walk_lease(&root, alive, &mut out);
    Ok(out)
}

fn walk_lease(node: &Value, alive: &dyn Fn(u64) -> bool, out: &mut Vec<u64>) {
    match node {
        Value::Object(map) => {
            if !lease_released(map) {
                for key in ["pid", "pids"] {
                    if let Some(value) = map.get(key) {
                        collect_pids(value, alive, out);
                    }
                }
            }
            for child in map.values() {
                if child.is_object() || child.is_array() {
                    walk_lease(child, alive, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                walk_lease(item, alive, out);
            }
        }
        _ => {}
    }
}

fn lease_released(map: &Map<String, Value>) -> bool {
    if map.get("active").and_then(Value::as_bool) == Some(false) {
        return true;
    }
    if ["released_at", "ended_at"].iter().any(|k| map.get(*k).is_some_and(Value::is_number)) {
        return true;
    }
    LEASE_STATE_KEYS.iter().any(|key| {
        map.get(*key)
            .and_then(Value::as_str)
            .is_some_and(|state| LEASE_RELEASED.iter().any(|word| state.eq_ignore_ascii_case(word)))
    })
}

/// A pid written as a number, a string, or a list of either.
fn collect_pids(value: &Value, alive: &dyn Fn(u64) -> bool, out: &mut Vec<u64>) {
    let mut push = |pid: u64| {
        if alive(pid) && !out.contains(&pid) {
            out.push(pid);
        }
    };
    match value {
        Value::Number(n) => {
            if let Some(pid) = n.as_u64() {
                push(pid);
            }
        }
        Value::String(s) => {
            if let Ok(pid) = s.trim().parse::<u64>() {
                push(pid);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_pids(item, alive, out);
            }
        }
        _ => {}
    }
}

/// A pid is live when `/proc/<pid>` still exists. No signal is sent: the guard must not disturb the
/// very processes it is deciding around.
fn pid_alive(pid: u64) -> bool {
    std::fs::metadata(format!("/proc/{pid}")).is_ok()
}

/// Every busy process, one label per matched pattern, plus `lane:process` for a lane runner the
/// systemd query may not be able to see from this side of the bus. `own` and `parent` are this process
/// and the service that started it, so the guard never inhibits on itself.
pub fn scan_proc(proc_dir: &Path, own: u32, parent: u32) -> Result<Vec<String>> {
    let mut found = BTreeSet::new();
    for entry in std::fs::read_dir(proc_dir).with_context(|| format!("read {}", proc_dir.display()))? {
        // A process that exited between the listing and the read is not a blocker either way.
        let Ok(entry) = entry else { continue };
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else { continue };
        if pid == own || pid == parent {
            continue;
        }
        let Ok(raw) = std::fs::read(entry.path().join("cmdline")) else { continue };
        let cmdline = String::from_utf8_lossy(&raw).replace('\0', " ");
        if let Some(pattern) = busy_proc_match(&cmdline) {
            found.insert(format!("proc:{pattern}"));
        }
        if LANE_PROCS.iter().any(|needle| cmdline.contains(needle)) {
            found.insert("lane:process".to_string());
        }
    }
    Ok(found.into_iter().collect())
}

/// The flags that say "do not sleep on me": `--inhibit-file` and the login user's own copy.
fn inhibit_blockers(flag: &Path) -> Vec<String> {
    [flag.to_path_buf(), env::home().join(USER_INHIBIT_FILE)]
        .into_iter()
        .filter(|path| path.exists())
        .map(|path| format!("inhibit-file:{}", path.display()))
        .collect()
}

/// Running lanes: the kernel's cgroup tree first, then — only when the guard runs as the login user —
/// that user's own manager. A root system service has no path to the login bus, and the system manager
/// lists no user scope, so the unit query is dropped rather than reported as a failure it cannot fix:
/// the cgroup walk sees the same scopes from either side. A query that fails is a blocker: what cannot
/// be seen cannot be ruled out.
fn lane_blockers() -> Vec<String> {
    let mut out = lane_cgroup_blockers(Path::new(USER_SLICE));
    if !sys::is_root() {
        let args = ["--user", "list-units", "--type=scope", "--state=running", "--no-legend", "--no-pager"];
        match sys::output_timeout("systemctl", &args, PROBE_TIMEOUT) {
            Ok(text) => out.extend(
                parse_lane_scopes(&text)
                    .into_iter()
                    .map(|unit| format!("lane-scope:{unit}")),
            ),
            Err(err) => {
                eprintln!("idle-guard: systemctl --user scope query failed: {err:#}");
                out.push("lane-scope-probe:user".to_string());
            }
        }
    }
    out
}

/// The gpu-lease ledger directory: `--lease-dir`, else the login user's.
fn lease_dir(opts: &Opts) -> PathBuf {
    opts.lease_dir.clone().unwrap_or_else(|| env::home().join(GPU_LEASE_DIR))
}

/// The two ways the lease probe can be wrong rather than empty, both fail-closed. The guard runs as a
/// root system service with `HOME` set to the login account by its unit; with that `HOME` never set
/// every `$HOME`-derived path resolves to `/root`, where no lease of the real user can be found. And a
/// host with the lease tool installed but no ledger directory is a host whose ledger cannot be read —
/// which is a lease that might be live, not a machine with no lease tool at all.
fn lease_path_blockers(given: bool, root: bool, home: &Path, dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if !given && root && home == Path::new("/root") {
        out.push("root-home-unset".to_string());
    }
    if !dir.exists() && home.join(GPU_LEASE_BIN).exists() {
        out.push("gpu-lease-dir-missing".to_string());
    }
    out
}

fn lease_dir_blockers(opts: &Opts) -> Vec<String> {
    let home = env::home();
    lease_path_blockers(opts.lease_dir.is_some(), sys::is_root(), &home, &lease_dir(opts))
}

/// Live `gpu-lease` holders, from the ledger and from the standalone Qwen hold.
fn lease_blockers(dir: &Path, alive: &dyn Fn(u64) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    for (file, label) in [(GPU_LEASE_LEDGER, "gpu-lease"), (GPU_LEASE_HOLD, "gpu-lease-hold")] {
        let path = dir.join(file);
        if !path.exists() {
            continue;
        }
        let pids = match std::fs::read_to_string(&path)
            .map_err(anyhow::Error::from)
            .and_then(|text| lease_live_pids(&text, alive))
        {
            Ok(pids) => pids,
            Err(err) => {
                eprintln!("idle-guard: {}: {err:#}", path.display());
                out.push(format!("{label}-probe"));
                continue;
            }
        };
        if !pids.is_empty() {
            out.push(format!("{label}:{}", pids.iter().map(ToString::to_string).collect::<Vec<_>>().join("+")));
        }
    }
    out
}

/// Who is on this host from elsewhere. `who` is not the answer: `/run/utmp` is gone on a modern Ubuntu,
/// and `ssh host cmd` without a PTY never writes one, so the guard asks the two things that cannot
/// lie — the kernel's socket table for an established connection on :22, and logind for a session that
/// is not this machine's own seat0 desktop. A probe that cannot run is a blocker either way.
fn ssh_blockers() -> Vec<String> {
    let mut out = Vec::new();
    match sys::output_timeout("ss", &["-Htn", "state", "established", "( sport = :22 )"], PROBE_TIMEOUT) {
        Ok(text) => out.extend(ssh_tcp_blocker(&text).map(str::to_string)),
        Err(err) => {
            eprintln!("idle-guard: ss failed: {err:#}");
            out.push("ssh-probe".to_string());
        }
    }
    match sys::output_timeout("loginctl", &["list-sessions", "--no-legend", "--no-pager"], PROBE_TIMEOUT) {
        Ok(text) => out.extend(remote_session_blocker(&text).map(str::to_string)),
        Err(err) => {
            eprintln!("idle-guard: loginctl list-sessions failed: {err:#}");
            out.push("session-probe".to_string());
        }
    }
    out
}

/// A `sleep` inhibitor taken to block, from any user or package manager on this host. A tool that
/// cannot be asked is a blocker: an inhibit lock that went uncounted is a job slept through.
fn inhibit_lock_blockers() -> Vec<String> {
    match sys::output_timeout("systemd-inhibit", &["--list", "--no-legend", "--no-pager"], PROBE_TIMEOUT) {
        Ok(text) => inhibit_lock_blocker(&text).map_or_else(Vec::new, |label| vec![label.to_string()]),
        Err(err) => {
            eprintln!("idle-guard: systemd-inhibit --list failed: {err:#}");
            vec!["systemd-inhibit-probe".to_string()]
        }
    }
}

/// The blocker label of the load probe: over the cap, or unreadable.
fn loadavg_blocker(path: &Path, load_max: f64) -> Option<String> {
    match std::fs::read_to_string(path).ok().and_then(|text| parse_loadavg(&text)) {
        Some(load) if load > load_max => Some(format!("loadavg-{load:.2}")),
        Some(_) => None,
        None => Some("loadavg-probe".to_string()),
    }
}

/// Everything that says "stay up", in probe order. Failures of the probes themselves are here too.
fn blockers(opts: &Opts) -> Vec<String> {
    let mut out = inhibit_blockers(&opts.inhibit_file);
    out.extend(inhibit_lock_blockers());
    out.extend(match scan_proc(Path::new("/proc"), std::process::id(), sys::parent_pid()) {
        Ok(found) => found,
        Err(err) => {
            eprintln!("idle-guard: {err:#}");
            vec!["proc-probe".to_string()]
        }
    });
    out.extend(lane_blockers());
    out.extend(lease_dir_blockers(opts));
    out.extend(lease_blockers(&lease_dir(opts), &pid_alive));
    out.extend(ssh_blockers());
    out.extend(loadavg_blocker(Path::new("/proc/loadavg"), opts.load_max));
    out
}

/// What the run decided, in one word. Any blocker wins over the policy's answer, so the status is
/// read from the same list the summary line prints.
pub fn status_of(blockers: &[String], should_suspend: bool, dry_run: bool) -> &'static str {
    match (blockers.is_empty(), should_suspend, dry_run) {
        (false, _, _) => "inhibited",
        (true, true, true) => "would_suspend",
        (true, true, false) => "suspending",
        (true, false, _) => "waiting",
    }
}

/// The one line the guard prints, and the journal keeps with the decision's numbers next to it.
pub fn summary_line(
    status: &str,
    blockers: &[String],
    idle_s: u64,
    uptime_s: Option<u64>,
    min_idle_s: u64,
    min_uptime_s: u64,
) -> String {
    let shown = if blockers.is_empty() { "none".to_string() } else { blockers.join(",") };
    let uptime = uptime_s.map_or_else(|| "-".to_string(), |v| v.to_string());
    format!(
        "idle-guard: status={status} blockers={shown} idle_s={idle_s} uptime_s={uptime} \
         min_idle_s={min_idle_s} min_uptime_s={min_uptime_s}"
    )
}

/// `$XDG_STATE_HOME/pokoin-ops/idle-guard.json`, or what every other pokoin-ops state file uses:
/// `env::state_dir()` is `/var/lib/pokoin-ops` as root (the system service) and
/// `~/.local/state/pokoin-ops` as the login user.
pub fn default_state_file() -> PathBuf {
    env::get("XDG_STATE_HOME")
        .map_or_else(|| env::state_dir().join(STATE_FILE), |dir| PathBuf::from(dir).join(SUBDIR).join(STATE_FILE))
}

fn load_state(path: &Path) -> GuardState {
    std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// `.tmp` then rename: a suspend that takes the host down mid-write must not leave a half clock.
fn save_state(path: &Path, state: &GuardState) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(state)?).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename {} -> {}", tmp.display(), path.display()))
}

pub fn run(opts: &Opts) -> Result<()> {
    // POKOIN_OPS_DRY_RUN is every side effect's switch here too: suspending a host is the biggest one.
    let dry_run = opts.dry_run || env::get("POKOIN_OPS_DRY_RUN").is_some();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    let path = opts.state_file.clone().unwrap_or_else(default_state_file);
    let mut state = load_state(&path);
    let uptime_s = std::fs::read_to_string("/proc/uptime").ok().and_then(|text| parse_uptime_secs(&text));
    // A state file written before this field existed (or a first run) knows no wake: boot time is
    // the honest answer, from the kernel's own uptime.
    if state.wake_ts == 0 {
        state.wake_ts = now.saturating_sub(uptime_s.unwrap_or(0));
    }
    if is_wake_gap(state.last_tick_ts, now) || is_short_suspend_wake(state.last_suspend_ts, state.wake_ts, now) {
        state.wake_ts = now;
        state.idle_since = 0;
    }
    let found = blockers(opts);
    let count = u32::try_from(found.len()).unwrap_or(u32::MAX);
    let (should_suspend, next_idle) = ops_policy::idle_suspend_decision(
        now,
        state.idle_since,
        state.wake_ts,
        opts.min_idle_secs,
        opts.min_uptime_secs,
        count,
    );
    let idle_s = if next_idle == 0 { 0 } else { now.saturating_sub(next_idle) };
    println!("{}", summary_line(status_of(&found, should_suspend, dry_run), &found, idle_s, uptime_s, opts.min_idle_secs, opts.min_uptime_secs));
    if dry_run {
        return Ok(());
    }
    if should_suspend {
        // Written before the call: this process does not outlive the suspend, and the first tick
        // after the wake must see a fresh grace window instead of an idle clock that fires again.
        state.idle_since = 0;
        state.last_suspend_ts = now;
        state.last_tick_ts = now;
        save_state(&path, &state)?;
        sys::output_timeout("systemctl", &["suspend"], SUSPEND_TIMEOUT).context("systemctl suspend failed; the host stays up")?;
        return Ok(());
    }
    state.idle_since = next_idle;
    state.last_tick_ts = now;
    save_state(&path, &state)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(dir: &Path, pid: u32, cmdline: &str) {
        let path = dir.join(pid.to_string());
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("cmdline"), cmdline.replace(' ', "\0") + "\0").unwrap();
    }

    #[test]
    fn the_load_average_is_the_five_minute_field() {
        assert_eq!(parse_loadavg("0.51 0.56 0.60 1/389 12345\n"), Some(0.56));
        assert_eq!(parse_loadavg("  1.00\t2.50 3.00 1/1 1"), Some(2.5));
        // A short or unparsable line is no answer at all, which the guard reads as a blocker.
        assert_eq!(parse_loadavg("0.51"), None);
        assert_eq!(parse_loadavg(""), None);
        assert_eq!(parse_loadavg("n/a n/a n/a"), None);
    }

    #[test]
    fn uptime_seconds_ignore_the_fraction_and_the_idle_field() {
        assert_eq!(parse_uptime_secs("12345.67 23456.78\n"), Some(12345));
        assert_eq!(parse_uptime_secs("0.12 0.00"), Some(0));
        assert_eq!(parse_uptime_secs("42"), Some(42));
        assert_eq!(parse_uptime_secs(""), None);
        assert_eq!(parse_uptime_secs("up 12345"), None);
    }

    #[test]
    fn busy_command_lines_are_matched_on_their_needles() {
        assert_eq!(busy_proc_match("/usr/bin/qemu-system-x86_64 -enable-kvm -m 8G"), Some("qemu-system-"));
        assert_eq!(busy_proc_match("/usr/bin/rclone copy remote:/ ./"), Some("rclone"));
        assert_eq!(busy_proc_match("bwrap --ro-bind / / rsync -a a b"), Some("rsync"));
        assert_eq!(busy_proc_match("/home/nez/.cargo/bin/cargo build --release"), Some("cargo"));
        assert_eq!(busy_proc_match("/usr/bin/embed-new-cards --batch 32"), Some("embed-new-"));
        assert_eq!(busy_proc_match("/usr/local/bin/blaze serve"), Some("blaze"));
        // pokoin-ops is this guard's own name: only a backup or a restore test holds the host up.
        assert_eq!(busy_proc_match("/usr/local/bin/pokoin-ops backup verify"), Some("pokoin-ops"));
        assert_eq!(busy_proc_match("/usr/local/bin/pokoin-ops restore-test"), Some("pokoin-ops"));
        assert_eq!(busy_proc_match("/usr/local/bin/pokoin-ops idle-guard --dry-run"), None);
        assert_eq!(busy_proc_match("/usr/local/bin/pokoin-ops sentinel --role oracle"), None);
        // The work a lease, a daily run, a restore or an artist fill is: any of them is the host busy.
        assert_eq!(busy_proc_match("/home/nez/bin/gpu-lease run --mb 4000 -- name -- python3 x.py"), Some("gpu-lease"));
        assert_eq!(busy_proc_match("/bin/bash /home/nez/Projects/pokoin-web/scripts/run-all-cardtrader-daily.sh"), Some("run-all-cardtrader-daily"));
        assert_eq!(busy_proc_match("pg_restore -d pokoin_marketplace /tmp/set.dump"), Some("pg_restore"));
        assert_eq!(busy_proc_match("wal-g wal-push /home/nes/pg/wal/00000001000000A2"), Some("wal-g"));
        assert_eq!(busy_proc_match("node scripts/fill-missing-artists-from-ocr-io.js"), Some("fill-missing-artists"));
        assert_eq!(busy_proc_match("systemd --system"), None);
        assert_eq!(busy_proc_match(""), None);
    }

    #[test]
    fn a_tick_gap_only_the_timer_being_late_cannot_explain_is_a_resume() {
        assert!(!is_wake_gap(0, 10_000), "a first run is not a resume");
        assert!(!is_wake_gap(1000, 1000));
        assert!(!is_wake_gap(1000, 1600), "the exact 600 s edge is still a late timer");
        assert!(is_wake_gap(1000, 1601));
        assert!(!is_wake_gap(10_000, 1000), "a clock that stepped back is not a resume");
        assert!(!is_wake_gap(0, 0));
    }

    #[test]
    fn the_first_tick_after_the_guard_own_suspend_reopens_the_grace_window() {
        let suspend = 1_798_447_200;
        // A five-minute sleep: no tick gap over WAKE_JUMP_S, so the recorded suspend is the only proof.
        assert!(is_short_suspend_wake(suspend, suspend - 10_000, suspend + 300));
        // The same tick one second later, and the tick that asked for the suspend itself.
        assert!(is_short_suspend_wake(suspend, suspend - 1, suspend + 1));
        assert!(is_short_suspend_wake(suspend, suspend - 1, suspend), "the suspend edge counts");
        // No suspend on record, or a clock that stepped back before it, is not a wake.
        assert!(!is_short_suspend_wake(0, 0, suspend));
        assert!(!is_short_suspend_wake(suspend, suspend - 1, suspend - 60));
        // A wake after the suspend means something else already reopened the window: not this tick.
        assert!(!is_short_suspend_wake(suspend, suspend + 60, suspend + 120));
        // And it must be the guard's own field, not any non-zero timestamp: a first run has none.
        let state = GuardState::default();
        assert!(!is_short_suspend_wake(state.last_suspend_ts, state.wake_ts, 1));
    }

    #[test]
    fn lane_scopes_come_from_the_unit_column() {
        let text = "lane-a11y.scope      running scope  Lane a11y   \n\
                    other.scope         running scope  -\n\
                    lane-99.scope       running scope  Lane 99\n\
                    lane-not-running.scope\n\n";
        assert_eq!(parse_lane_scopes(text), vec!["lane-a11y.scope", "lane-99.scope", "lane-not-running.scope"]);
        assert!(parse_lane_scopes("").is_empty());
        assert!(parse_lane_scopes("pokoin-ops.service running service x").is_empty());
    }

    /// `<dir>/user-1000.slice/user@1000.service/app.slice/<name>` with `cgroup.procs` holding `procs`.
    fn cgroup(dir: &Path, name: &str, procs: &str) {
        let path = dir.join("user-1000.slice/user@1000.service/app.slice").join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("cgroup.procs"), procs).unwrap();
    }

    #[test]
    fn a_live_lane_scope_comes_from_the_cgroup_tree_and_an_empty_one_does_not() {
        let root = tempfile::tempdir().unwrap();
        let slice = root.path();
        cgroup(slice, "lane-a11y.scope", "4242\n4243\n");
        cgroup(slice, "lane-done.scope", "");
        cgroup(slice, "lane-blank.scope", "  \n");
        // Not a lane: another unit's scope, a lane-shaped file, and a scope with no cgroup.procs at all.
        cgroup(slice, "session-2.scope", "1\n");
        cgroup(slice, "lane-not-a-scope", "1\n");
        std::fs::create_dir_all(slice.join("user-1000.slice/user@1000.service/lane-empty.scope")).unwrap();
        assert_eq!(lane_cgroup_blockers(slice), vec!["lane-cgroup:lane-a11y.scope".to_string()]);
        // A lane scope that sits directly under the slice is found too, and so is one deeper down.
        let flat = slice.join("lane-flat.scope");
        std::fs::create_dir_all(&flat).unwrap();
        std::fs::write(flat.join("cgroup.procs"), "7\n").unwrap();
        let deep = slice.join("a.slice/b.slice/c.slice/d.slice/lane-deep.scope");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("cgroup.procs"), "7\n").unwrap();
        assert_eq!(
            lane_cgroup_blockers(slice),
            vec!["lane-cgroup:lane-a11y.scope".to_string(), "lane-cgroup:lane-deep.scope".to_string(), "lane-cgroup:lane-flat.scope".to_string()]
        );
        // No tree (a cgroup v1 host, a container) and no directory at all yield nothing, not an error.
        assert!(lane_cgroup_blockers(&root.path().join("absent")).is_empty());
        assert!(lane_cgroup_blockers(Path::new("/proc/self/cmdline")).is_empty(), "a file is not a tree");
    }

    #[test]
    fn an_established_connection_on_sshd_is_a_session() {
        // `ss -Htn state established "( sport = :22 )"`: headerless, so every line is a socket.
        assert_eq!(ssh_tcp_blocker("tcp   ESTAB  0      0      192.168.178.47:22   192.168.178.9:52334\n"), Some("ssh:tcp-22"));
        assert_eq!(ssh_tcp_blocker("\n  \n\t\n"), None, "blank output is no connection");
        assert_eq!(ssh_tcp_blocker(""), None);
    }

    #[test]
    fn a_session_that_is_not_the_seat0_desktop_is_somebody_else() {
        let ssh = "5 user 1000 - pts/2\n";
        let desktop = "2 user 1000 seat0 tty2\n";
        assert_eq!(remote_session_blocker(ssh), Some("session:remote"));
        assert_eq!(remote_session_blocker("6 user 1000 - -\n"), Some("session:remote"), "a non-PTY ssh session");
        assert_eq!(remote_session_blocker("c1 user 1000 seat0 pts/1\n"), Some("session:remote"), "a shell on the desktop seat");
        assert_eq!(remote_session_blocker(desktop), None, "the machine's own screen is no blocker");
        assert_eq!(remote_session_blocker(&format!("{desktop}2 user 1000 seat0 -\n")), None);
        assert_eq!(remote_session_blocker(""), None);
        // A legend column is not `seat0`, so a stray header holds the host up: fail closed, and the
        // real query passes --no-legend anyway.
        assert_eq!(remote_session_blocker("SESSION UID USER SEAT TTY\n"), Some("session:remote"));
        // A row with no seat column at all cannot be shown to be the desktop, so it holds the host up.
        assert!(is_remote_session_row("c1 user 1000"));
        assert!(!is_remote_session_row(""));
    }

    #[test]
    fn a_sleep_inhibitor_taken_to_block_holds_the_host_up() {
        let row = "root 0 2166684 nezopt pts/1 sleep block:lock Sleep until the backup finishes block";
        assert!(is_sleep_block_row(row));
        assert_eq!(inhibit_lock_blocker(&format!("Somebody 1000 1 nez tty2 sleep delay:lock x wait\n{row}\n")), Some("systemd-inhibit"));
        // The word alone in the wrong column is not a lock: `wait` and `follow` let a suspend through.
        assert!(!is_sleep_block_row("root 0 1 nez pts/1 sleep delay:lock Package manager is running wait"));
        assert_eq!(inhibit_lock_blocker("root 0 1 nez pts/1 shutdown block Nobody is logged in block"), None);
        assert_eq!(inhibit_lock_blocker(""), None);
        // Case is not part of the answer.
        assert!(is_sleep_block_row("SYSTEMD-INHIBIT SLEEP BLOCK"));
    }

    #[test]
    fn a_ledger_counts_only_live_holders_and_a_released_entry_is_none() {
        let text = r#"{"leases":[{"pid":4242,"state":"held"},{"pid":515,"status":"RELEASED"},
            {"pid":"616","active":false},{"pids":[717,718],"released_at":1798447200},
            {"lease":{"pid":" 819 ","phase":"idle"}}]}"#;
        assert_eq!(lease_live_pids(text, &|_| true).unwrap(), vec![4242, 819]);
        assert_eq!(lease_live_pids(text, &|_| false).unwrap(), Vec::<u64>::new(), "an exited holder is not a lease");
        assert_eq!(lease_live_pids(text, &|p| p == 819).unwrap(), vec![819]);
        // A bare list, a held flag that is not `false`, and a live pid with no state word all count.
        assert_eq!(lease_live_pids(r#"[{"pid":1},{"pid":2,"active":true}]"#, &|p| p == 2).unwrap(), vec![2]);
        assert_eq!(lease_live_pids(r#"{"pid":3}"#, &|_| true).unwrap(), vec![3]);
        // An entry that says nothing about its state still holds: an unknown holder is a holder.
        assert_eq!(lease_live_pids(r#"{"leases":[{"pid":900}]}"#, &|_| true).unwrap(), vec![900]);
        assert_eq!(lease_live_pids(r#"{"leases":{},"pid":"not-a-number"}"#, &|_| true).unwrap(), Vec::<u64>::new());
    }

    #[test]
    fn a_ledger_that_is_not_json_is_an_error_not_a_pass() {
        assert!(lease_live_pids("{\"leases\": [", &|_| true).is_err());
        assert!(lease_live_pids("", &|_| true).is_err());
        assert_eq!(lease_live_pids("null", &|_| true).unwrap(), Vec::<u64>::new());
    }

    #[test]
    fn scan_reads_every_pid_but_this_one_and_its_parent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture(root, 100, "/usr/bin/qemu-system-x86_64 -m 8G");
        fixture(root, 101, "/usr/local/bin/pokoin-ops backup dump");
        fixture(root, 102, "bwrap --ro-bind / / cargo run -- lane __runner --lane a11y");
        fixture(root, 103, "/usr/bin/true");
        fixture(root, 104, "");
        std::fs::create_dir_all(root.join("not-a-pid")).unwrap();
        let got = scan_proc(root, 101, 102).unwrap();
        // pid 101 is this process (its backup command does not count) and 102 its parent (so neither
        // the cargo nor the lane label appears): the guard never inhibits the host on itself.
        assert_eq!(got, vec!["proc:qemu-system-"]);
        let alone = scan_proc(root, 1, 2).unwrap();
        assert_eq!(alone, vec!["lane:process", "proc:cargo", "proc:pokoin-ops", "proc:qemu-system-"]);
        assert!(scan_proc(&root.join("missing"), 1, 2).is_err());
    }

    #[test]
    fn a_lane_is_told_by_the_runner_line_and_not_by_an_old_scope_word() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fixture(root, 10, "/home/nez/.local/bin/qoder-lane run --lane a11y");
        fixture(root, 11, "lane clean-exec --lane a11y -- true");
        fixture(root, 12, "lane __runner --lane a11y");
        // The word the old probe matched: a leftover name in an argument, with no runner behind it.
        fixture(root, 13, "/usr/bin/true --lane-scope");
        assert_eq!(scan_proc(root, 1, 2).unwrap(), vec!["lane:process"], "three forms, one blocker");
    }

    #[test]
    fn gpu_lease_dir_flags_a_live_pid_and_an_unreadable_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        std::fs::write(path.join(GPU_LEASE_LEDGER), r#"{"leases":[{"pid":123,"state":"held"}]}"#).unwrap();
        assert_eq!(lease_blockers(path, &|_| false), Vec::<String>::new(), "a dead pid is no holder");
        assert_eq!(lease_blockers(path, &|_| true), vec!["gpu-lease:123".to_string()]);
        std::fs::write(path.join(GPU_LEASE_HOLD), "{ not json").unwrap();
        assert_eq!(
            lease_blockers(path, &|p| p == 123),
            vec!["gpu-lease:123".to_string(), "gpu-lease-hold-probe".to_string()],
            "the broken hold file fails closed beside the good ledger"
        );
        let empty = tempfile::tempdir().unwrap();
        assert!(lease_blockers(empty.path(), &|_| true).is_empty(), "no lease tool installed is not a blocker");
    }

    #[test]
    fn the_load_probe_blocks_over_the_cap_and_when_it_cannot_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("loadavg");
        std::fs::write(&path, "0.10 1.40 2.00 1/1 1\n").unwrap();
        assert_eq!(loadavg_blocker(&path, 1.5), None);
        assert_eq!(loadavg_blocker(&path, 1.0), Some("loadavg-1.40".to_string()));
        std::fs::write(&path, "junk\n").unwrap();
        assert_eq!(loadavg_blocker(&path, 1.5), Some("loadavg-probe".to_string()));
        assert_eq!(loadavg_blocker(&dir.path().join("absent"), 1.5), Some("loadavg-probe".to_string()));
    }

    #[test]
    fn the_inhibit_flag_and_the_user_copy_both_hold_the_host_up() {
        let dir = tempfile::tempdir().unwrap();
        let guard = crate::env::ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("HOME", &home);
        let flag = dir.path().join("no-sleep");
        assert!(inhibit_blockers(&flag).is_empty());
        std::fs::write(&flag, "").unwrap();
        assert_eq!(inhibit_blockers(&flag), vec![format!("inhibit-file:{}", flag.display())]);
        let user_flag = home.join(USER_INHIBIT_FILE);
        std::fs::create_dir_all(user_flag.parent().unwrap()).unwrap();
        std::fs::write(&user_flag, "").unwrap();
        let both = inhibit_blockers(&flag);
        assert_eq!(both.len(), 2, "both files are listed: {both:?}");
        assert!(both.iter().any(|b| b.ends_with(USER_INHIBIT_FILE)));
        std::env::remove_var("HOME");
        drop(guard);
    }

    #[test]
    fn a_lease_ledger_that_was_never_read_fails_closed_and_an_absent_tool_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        std::fs::create_dir_all(home.join("bin")).unwrap();
        let ledger = home.join(GPU_LEASE_DIR);
        // No lease tool on this host: a missing ledger directory means nothing holds the card.
        assert!(lease_path_blockers(false, false, &home, &ledger).is_empty());
        // With the tool installed the same directory is a lease that might be live, read or not.
        std::fs::write(home.join(GPU_LEASE_BIN), "").unwrap();
        assert_eq!(lease_path_blockers(false, false, &home, &ledger), vec!["gpu-lease-dir-missing".to_string()]);
        std::fs::create_dir_all(&ledger).unwrap();
        assert!(lease_path_blockers(false, false, &home, &ledger).is_empty(), "the ledger was there to read");
        // A root service whose HOME was never set resolves every derived path to /root, where the login
        // user's lease is not. `--lease-dir` ends the guess, and a non-root home is no guess at all.
        let root_home = Path::new("/root");
        assert_eq!(lease_path_blockers(false, true, root_home, &ledger), vec!["root-home-unset".to_string()]);
        assert!(lease_path_blockers(true, true, root_home, &ledger).is_empty());
        assert!(lease_path_blockers(false, false, root_home, &ledger).is_empty());
    }

    #[test]
    fn the_lease_dir_is_the_login_user_s_unless_it_is_given() {
        let dir = tempfile::tempdir().unwrap();
        let guard = crate::env::ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::env::set_var("HOME", &home);
        assert_eq!(lease_dir(&Opts::default()), home.join(GPU_LEASE_DIR));
        let given = dir.path().join("leases");
        assert_eq!(lease_dir(&Opts { lease_dir: Some(given.clone()), ..Opts::default() }), given);
        std::env::remove_var("HOME");
        drop(guard);
    }

    #[test]
    fn the_status_says_why_the_host_stayed_up() {
        let none: Vec<String> = Vec::new();
        let one = vec!["proc:cargo".to_string()];
        // A blocker wins over the policy's answer, in every mode.
        assert_eq!(status_of(&one, true, false), "inhibited");
        assert_eq!(status_of(&one, false, true), "inhibited");
        assert_eq!(status_of(&none, true, true), "would_suspend");
        assert_eq!(status_of(&none, true, false), "suspending");
        assert_eq!(status_of(&none, false, true), "waiting");
        assert_eq!(status_of(&none, false, false), "waiting");
    }

    #[test]
    fn one_summary_line_carries_the_decision_and_its_numbers() {
        let line = summary_line("waiting", &[], 120, Some(9000), 1800, 900);
        assert_eq!(
            line,
            "idle-guard: status=waiting blockers=none idle_s=120 uptime_s=9000 min_idle_s=1800 min_uptime_s=900"
        );
        let line = summary_line("inhibited", &["proc:cargo".to_string(), "ssh:tcp-22".to_string()], 0, None, 1800, 900);
        assert_eq!(
            line,
            "idle-guard: status=inhibited blockers=proc:cargo,ssh:tcp-22 idle_s=0 uptime_s=- min_idle_s=1800 min_uptime_s=900"
        );
    }

    #[test]
    fn the_state_file_follows_the_state_home_and_survives_a_roundtrip() {
        let guard = crate::env::ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        std::env::remove_var("XDG_STATE_HOME");
        std::env::remove_var("POKOIN_OPS_STATE_DIR");
        let home = tempfile::tempdir().unwrap();
        std::env::set_var("HOME", home.path());
        let fallback = default_state_file();
        assert_eq!(fallback.file_name().unwrap().to_string_lossy(), STATE_FILE);
        std::env::set_var("XDG_STATE_HOME", "/var/lib/whatever");
        assert_eq!(default_state_file(), PathBuf::from("/var/lib/whatever/pokoin-ops/idle-guard.json"));
        std::env::remove_var("XDG_STATE_HOME");
        std::env::remove_var("HOME");

        let path = home.path().join("state/idle-guard.json");
        let state = GuardState { idle_since: 111, last_tick_ts: 222, wake_ts: 333, last_suspend_ts: 444 };
        save_state(&path, &state).unwrap();
        assert_eq!(load_state(&path), state);
        assert!(!path.with_extension("json.tmp").exists(), "the temp file was renamed away");
        // An absent or corrupt file is a fresh start, never an error: the clocks fail closed anyway.
        assert_eq!(load_state(&home.path().join("nowhere.json")), GuardState::default());
        std::fs::write(&path, "{ half a file").unwrap();
        assert_eq!(load_state(&path), GuardState::default());
        std::fs::write(&path, r#"{"idle_since": 9}"#).unwrap();
        assert_eq!(load_state(&path).idle_since, 9);
        drop(guard);
    }

    #[test]
    fn the_decision_the_probes_feed_is_the_verified_one() {
        // The guard hands the policy a count, and a non-zero count is what keeps the host up even
        // with no idle clock and no grace left: exactly `ops_policy::idle_suspend_decision`.
        let now = 1_798_447_200;
        let (suspend, next) = ops_policy::idle_suspend_decision(now, now - 7200, now - 86_400, 1800, 900, 1);
        assert_eq!((suspend, next), (false, 0));
        let (suspend, next) = ops_policy::idle_suspend_decision(now, now - 7200, now - 86_400, 1800, 900, 0);
        assert_eq!((suspend, next), (true, now - 7200));
        let (suspend, next) = ops_policy::idle_suspend_decision(now, now - 7200, now - 600, 1800, 900, 0);
        assert_eq!((suspend, next), (false, now - 7200), "inside the grace the idle span does not matter");
    }
}
