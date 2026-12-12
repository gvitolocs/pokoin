//! Phone alarms: the owner's alarm route, the queue that keeps what could not be sent, and
//! the one state file `sentinel --role nezopt` and `pi-health` share. A message that cannot be
//! delivered stays in that file and is tried again by whichever of the two runs next, so every
//! alarm is sent at least once; the route drops a repeat by its key. Without an alarm address
//! the alarm part of a run does nothing at all. The bearer token is read at the moment of
//! sending and appears in no log, error, argument or queued file. What is said, and when,
//! lives in `crate::faults`; nothing here takes a word from a log, a command or a setting.

use crate::env;
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const URL_KEY: &str = "POKOIN_OPS_ALARM_URL";
pub const TOKEN_FILE_KEY: &str = "POKOIN_OPS_ALARM_TOKEN_FILE";
pub const DEFAULT_TOKEN_FILE: &str = ".config/pokoin-ops/alarm.token";
/// The only path ever posted: a base that already ends in it is used as it is.
pub const ROUTE: &str = "/v1/monitor/alarm";
pub const SOURCE: &str = "pokoin-ops";
/// The fault the phone is asked about first, before any other key of the queue.
pub const FIRST: &str = "shop.down";

/// A remote address is only taken over TLS; a plain one is allowed on this machine alone.
const HTTPS_SCHEME: &str = "https://";
const PLAIN_HOSTS: [&str; 2] = ["http://127.0.0.1", "http://localhost"];

/// One POST may not outlive this, nor all the alarm work of one program run.
const CALL_LIMIT_S: u64 = 8;
const RUN_LIMIT_S: u64 = 20;
const RUN_LIMIT: Duration = Duration::from_secs(RUN_LIMIT_S);
/// The route takes at most this many calls a minute; the count is in the shared state.
const RATE_MAX: usize = 10;
const RATE_WINDOW_S: i64 = 60;
/// One reminder per fault this long after the last message that was delivered.
pub const REMIND_S: i64 = 4 * 3600;
/// After a 401 the token is wrong: nothing is tried again before this.
const AUTH_HOLD_S: i64 = 3600;
/// A failed attempt is retried after 1, 2, 4, 8 s, then every so often for good.
const BACKOFF_S: [i64; 4] = [1, 2, 4, 8];
const BACKOFF_MAX_S: i64 = 900;
/// A claim older than this came from a run that died: its message goes back to the queue.
const CLAIM_S: i64 = 120;
/// The state file is only held for a disk write, so waiting this long for it is enough; a lock
/// still held then means the other program is in trouble, and this run gives up on its alarms.
const LOCK_WAIT: Duration = Duration::from_secs(2);
const LOCK_RETRY: Duration = Duration::from_millis(50);
const KEY_MAX: usize = 120;
const TITLE_MAX: usize = 120;
const TEXT_MAX: usize = 1000;
const STATE_FILE: &str = "alarms.json";
const LOCK_FILE: &str = "alarms.lock";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Fault,
    Over,
    Reminder,
    Test,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Fault => "fault",
            Kind::Over => "over",
            Kind::Reminder => "reminder",
            Kind::Test => "test",
        }
    }
}

/// One alarm: the `kind`, `title` and `text` of the contract.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub kind: Kind,
    pub title: String,
    pub text: String,
}

/// Everything the route does not have yet about one fault.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    /// The fault is happening now.
    #[serde(default)]
    pub active: bool,
    /// What the route still has coming to it, oldest first.
    #[serde(default)]
    pub pending: Vec<Message>,
    /// The message of a send in progress, with the time it left `pending`.
    #[serde(default)]
    pub inflight: Option<Message>,
    #[serde(default)]
    pub claimed_at: i64,
    /// The opening message: a reminder repeats it, and a key the server lost is reopened with it.
    #[serde(default)]
    pub opened: Option<Message>,
    /// Send nothing before this time (unix s); 0 = now.
    #[serde(default)]
    pub next_try: i64,
    #[serde(default)]
    pub attempts: u32,
    /// The last message that reached the route; 0 = none ever did.
    #[serde(default)]
    pub last_delivered: i64,
}

impl Fault {
    /// True when a message of this kind is already on its way, so it must not be queued twice.
    fn owed(&self, kind: Kind) -> bool {
        self.pending.iter().any(|m| m.kind == kind)
            || self.inflight.as_ref().is_some_and(|m| m.kind == kind)
    }

    /// The kind of the newest message the route does not have yet, reminders aside: a reminder
    /// only repeats a fault the route already has, so it says nothing about where the state is.
    fn owed_newest(&self) -> Option<Kind> {
        let owed = self.pending.iter().rev().find(|m| m.kind != Kind::Reminder);
        owed.map(|m| m.kind)
            .or_else(|| self.inflight.as_ref().map(|m| m.kind))
    }
}

/// A detector's running count for one key: how many runs in a row saw the condition, and since
/// when it has been seen without a break.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counter {
    pub streak: u32,
    pub since: i64,
    /// What the detector last saw, for the words of the fault's end. A number chosen by
    /// `crate::faults`, which is the only reader of it; 0 = nothing recorded.
    #[serde(default)]
    pub cause: u8,
}

/// `alarms.json`: which faults are open and what each of them still owes the route, the reminder
/// clock of each, the detector counters and the call times; one file for both programs that use
/// it. Deleting it while a fault is open loses the reminders of that fault.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub faults: BTreeMap<String, Fault>,
    #[serde(default)]
    pub counters: BTreeMap<String, Counter>,
    #[serde(default)]
    pub calls: Vec<i64>,
}

impl Store {
    /// The fault has begun. A fault that is active already has said it once. An "over" that is
    /// owed but never went out is undone by this start rather than answered with a second
    /// "fault": the route has the fault, or is about to get it, and needs nothing else.
    pub fn open(&mut self, key: &str, m: Message) {
        let f = self.faults.entry(key.to_string()).or_default();
        if f.active {
            return;
        }
        f.active = true;
        if f.opened.is_none() {
            f.opened = Some(m.clone());
        }
        if f.pending.last().is_some_and(|last| last.kind == Kind::Over) {
            f.pending.pop();
            return;
        }
        if f.owed_newest() != Some(Kind::Fault) {
            f.pending.push(m);
        }
    }

    /// The fault is over. A reminder of a fault that is ending is owed no longer, and one "over"
    /// is enough: a fault that began and ended before anything went out still says "fault" then
    /// "over", and a fault that flaps says each end it has.
    pub fn close(&mut self, key: &str, m: Message) {
        let Some(f) = self.faults.get_mut(key) else {
            return;
        };
        if !f.active {
            return;
        }
        f.active = false;
        f.pending.retain(|owed| owed.kind != Kind::Reminder);
        if f.owed_newest() != Some(Kind::Over) {
            f.pending.push(m);
        }
    }

    /// Queue one reminder for every active fault that has delivered nothing for `REMIND_S`.
    pub fn reminders(&mut self, now: i64) {
        for f in self.faults.values_mut() {
            if !f.active || !f.pending.is_empty() || f.inflight.is_some() {
                continue;
            }
            if f.last_delivered == 0 || now - f.last_delivered < REMIND_S {
                continue;
            }
            let Some(open) = f.opened.clone().filter(|m| m.kind == Kind::Fault) else {
                continue;
            };
            f.pending.push(Message {
                kind: Kind::Reminder,
                title: open.title,
                text: open.text,
            });
        }
    }

    /// A claim that was never settled, from a run that died or was cut off: back to the queue.
    pub fn recover(&mut self, now: i64) {
        for f in self.faults.values_mut() {
            if f.inflight.is_some() && f.claimed_at != 0 && now - f.claimed_at >= CLAIM_S {
                if let Some(m) = f.inflight.take() {
                    f.pending.insert(0, m);
                }
                f.claimed_at = 0;
            }
        }
    }

    /// The next message that may go out, marked as in flight, or why nothing may. `FIRST` is
    /// asked before the other keys; each key's own messages stay in the order they were queued.
    pub fn claim(&mut self, now: i64) -> Claimed {
        self.calls.retain(|t| *t > now - RATE_WINDOW_S);
        let room = self.calls.len() < RATE_MAX;
        let mut owed = false;
        let mut keys: Vec<String> = self.faults.keys().cloned().collect();
        keys.sort_by_key(|key| *key != FIRST);
        for key in keys {
            let Some(f) = self.faults.get_mut(&key) else {
                continue;
            };
            if f.inflight.is_some() || f.pending.is_empty() {
                continue;
            }
            owed = true;
            if !room || f.next_try > now {
                continue;
            }
            let m = f.pending.remove(0);
            f.inflight = Some(m.clone());
            f.claimed_at = now;
            self.calls.push(now);
            return Claimed::Next(key, m);
        }
        match (owed, room) {
            (true, false) => Claimed::RateLimited,
            (true, true) => Claimed::Waiting,
            (false, _) => Claimed::Nothing,
        }
    }

    /// Write the answer back: done, back into the queue, or the fault reopened. A fault that
    /// is over and has nothing left owed is dropped from the file.
    pub fn apply(&mut self, key: &str, m: &Message, out: Outcome, now: i64) {
        let Some(f) = self.faults.get_mut(key) else {
            return;
        };
        f.inflight = None;
        f.claimed_at = 0;
        match out {
            Outcome::Delivered => {
                f.attempts = 0;
                f.next_try = 0;
                f.last_delivered = now;
            }
            // A request the route rejects as ours cannot be fixed by sending it again. The
            // reminder clock starts here so a bad message cannot ask for one every run.
            Outcome::Dropped => {
                f.attempts = 0;
                f.next_try = 0;
                f.last_delivered = now;
            }
            Outcome::Reopen => {
                // The server has no open key for this fault any more. Only a fault that is
                // happening now is worth opening again: if it ended while the reminder was away,
                // the end that is queued cannot be said either, so the record is left empty and
                // goes away below.
                f.attempts = 0;
                f.next_try = 0;
                if f.active {
                    let again = f.opened.clone().filter(|o| o.kind == Kind::Fault);
                    if !f.owed(Kind::Fault) {
                        f.pending.extend(again);
                    }
                } else {
                    f.pending.retain(|owed| owed.kind != Kind::Over);
                }
            }
            Outcome::Later => {
                f.next_try = now + backoff(f.attempts);
                f.attempts += 1;
                f.pending.insert(0, m.clone());
            }
            Outcome::After(s) => {
                f.next_try = now + s;
                f.attempts += 1;
                f.pending.insert(0, m.clone());
            }
        }
        if !f.active && f.pending.is_empty() {
            self.faults.remove(key);
            self.counters.remove(key);
        }
    }

    /// Messages still owed to the route.
    pub fn queued(&self) -> usize {
        self.faults.values().map(|f| f.pending.len()).sum()
    }
}

/// Why `claim` gave no message, or the message it gave.
#[derive(Debug, PartialEq)]
pub enum Claimed {
    Next(String, Message),
    /// Something is owed, but the per-minute limit is used up.
    RateLimited,
    /// Something is owed, but its retry time has not come.
    Waiting,
    /// Nothing is owed.
    Nothing,
}

impl Claimed {
    /// The message a claim took out of the queue, for the tests of this crate.
    #[cfg(test)]
    pub(crate) fn into_next(self) -> (String, Message) {
        match self {
            Claimed::Next(key, m) => (key, m),
            other => panic!("expected a message, got {other:?}"),
        }
    }
}

/// What an answer to one call means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// 201 or 200: the message is out.
    Delivered,
    /// Never again: our own bad request, or a 409 that ends what it was about.
    Dropped,
    /// 409 on a reminder: the route has no open key for it, so `Store::apply` opens the fault
    /// again when it is still happening.
    Reopen,
    /// Keep it, and retry from the ladder.
    Later,
    /// Keep it, and not before this many seconds.
    After(i64),
}

fn backoff(attempts: u32) -> i64 {
    BACKOFF_S
        .get(attempts as usize)
        .copied()
        .unwrap_or(BACKOFF_MAX_S)
}

/// The whole answer table of the contract. `retry_after` is the `Retry-After` header.
pub fn answer(status: u16, kind: Kind, retry_after: Option<&str>) -> Outcome {
    match status {
        200 | 201 => Outcome::Delivered,
        // Our own bad request, not worth a second try -- except the end of a fault: losing it
        // would leave the key open at the route for good, so it is kept and tried again later.
        400 => match kind {
            Kind::Over => Outcome::After(AUTH_HOLD_S),
            _ => Outcome::Dropped,
        },
        401 => Outcome::After(AUTH_HOLD_S),
        409 => match kind {
            Kind::Over => Outcome::Delivered,
            Kind::Reminder => Outcome::Reopen,
            _ => Outcome::Dropped,
        },
        429 => match seconds(retry_after) {
            Some(s) => Outcome::After(s.clamp(1, AUTH_HOLD_S)),
            None => Outcome::Later,
        },
        _ => Outcome::Later,
    }
}

/// A `Retry-After` in seconds; anything else is no hint at all.
fn seconds(header: Option<&str>) -> Option<i64> {
    header?.trim().parse().ok().filter(|s: &i64| *s > 0)
}

/// The alarm route of this host: `POST <url>`, the setting with the route path added once. An
/// address that is neither TLS nor this machine is taken for no address at all: an alarm token
/// must never travel over a plain line to somewhere else.
pub fn url() -> Option<String> {
    let setting = env::get(URL_KEY)?;
    let base = setting.trim_end_matches('/');
    if base.is_empty() {
        return None;
    }
    if !is_own_address(base) {
        eprintln!("alarm: {URL_KEY} is neither a TLS address nor this machine: no alarm is sent");
        return None;
    }
    Some(if base.ends_with(ROUTE) {
        base.to_string()
    } else {
        format!("{base}{ROUTE}")
    })
}

fn is_own_address(base: &str) -> bool {
    if base.starts_with(HTTPS_SCHEME) {
        return true;
    }
    PLAIN_HOSTS
        .iter()
        .any(|head| is_on_this_machine(base, head))
}

/// `head` names this machine exactly, or a port or a path on it: a plain address to anywhere else
/// would carry the alarm token over a line anyone can read.
fn is_on_this_machine(base: &str, head: &str) -> bool {
    match base.strip_prefix(head) {
        None => false,
        Some(rest) => rest.is_empty() || rest.starts_with(':') || rest.starts_with('/'),
    }
}

pub fn token_path() -> PathBuf {
    env::get(TOKEN_FILE_KEY)
        .map(PathBuf::from)
        .unwrap_or_else(|| env::home().join(DEFAULT_TOKEN_FILE))
}

/// The one line of the token file, read now. The line itself is never part of an error.
pub fn token() -> Result<String> {
    let path = token_path();
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("{} is not readable", path.display()))?;
    let line = text.lines().next().unwrap_or_default().trim().to_string();
    if line.is_empty() {
        return Err(anyhow!("{} holds no token", path.display()));
    }
    Ok(line)
}

/// The JSON of one call: exactly the five fields of the contract. A message that breaks a
/// field limit is our own bug, so it is caught here instead of being sent.
pub fn body(key: &str, m: &Message) -> Result<Value> {
    check_key(key)?;
    check(m)?;
    Ok(json!({ "kind": m.kind, "key": key, "title": m.title, "text": m.text, "source": SOURCE }))
}

fn check_key(key: &str) -> Result<()> {
    let n = key.chars().count();
    if n == 0 || n > KEY_MAX {
        return Err(anyhow!("key of {n} characters is outside 1..={KEY_MAX}"));
    }
    if !key
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | ':' | '-'))
    {
        return Err(anyhow!(
            "key {key} holds a character outside a-z 0-9 . _ : -"
        ));
    }
    Ok(())
}

fn check(m: &Message) -> Result<()> {
    for (field, value, max) in [("title", &m.title, TITLE_MAX), ("text", &m.text, TEXT_MAX)] {
        let n = value.chars().count();
        if n == 0 || n > max {
            return Err(anyhow!("{field} of {n} characters is outside 1..={max}"));
        }
        if value.chars().any(|c| c.is_control()) {
            return Err(anyhow!("{field} holds a control character"));
        }
        if value.starts_with('!') {
            return Err(anyhow!("{field} starts with !"));
        }
    }
    Ok(())
}

/// The alarm budget of one program run: no probe and no send may outlive it.
#[derive(Clone, Copy, Debug)]
pub struct Deadline(Instant);

impl Deadline {
    pub fn start() -> Deadline {
        Deadline(Instant::now())
    }

    pub fn left(&self) -> Duration {
        RUN_LIMIT.saturating_sub(self.0.elapsed())
    }

    pub fn expired(&self) -> bool {
        self.left().is_zero()
    }
}

/// True when this host was told to change nothing and send nothing.
pub fn dry() -> bool {
    env::get("POKOIN_OPS_DRY_RUN").is_some()
}

struct Lock(File);

impl Lock {
    /// Takes the lock without ever blocking: it is asked again every 50 ms, and no longer than
    /// the other program needs or the run's own budget, whichever comes first.
    fn acquire(dir: &Path, dl: &Deadline) -> Result<Lock> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(dir.join(LOCK_FILE))?;
        let stop = Instant::now() + LOCK_WAIT.min(dl.left());
        loop {
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(Lock(file));
            }
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::EWOULDBLOCK) {
                return Err(err.into());
            }
            if Instant::now() >= stop {
                return Err(anyhow!("the other program still holds the state file"));
            }
            std::thread::sleep(LOCK_RETRY);
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

fn read(dir: &Path) -> Store {
    std::fs::read(dir.join(STATE_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Replaces `to` with `bytes` at 0600, through a temporary of this process and a rename, so no
/// reader can find half a file. A step that fails leaves no temporary behind.
pub fn write_atomic(to: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = to.with_file_name(format!(
        "{}.{}.tmp",
        to.file_name().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    let made = fill(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, to).map_err(Into::into));
    if let Err(err) = made {
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("{}", to.display()));
    }
    Ok(())
}

fn fill(tmp: &Path, bytes: &[u8]) -> Result<()> {
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(tmp)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    (&file).write_all(bytes)?;
    Ok(())
}

fn write(dir: &Path, store: &Store) -> Result<()> {
    write_atomic(&dir.join(STATE_FILE), &serde_json::to_vec_pretty(store)?)
}

/// One change of the shared file, alone at a time. No network call happens inside a closure
/// here, so the other program never waits longer than a disk write; a lock that is not free
/// within the run's own budget is an error, not a wait.
pub fn update<T>(dl: &Deadline, change: impl FnOnce(&mut Store, i64) -> T) -> Result<T> {
    let dir = env::state_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("{}", dir.display()))?;
    let lock = Lock::acquire(&dir, dl).context("lock")?;
    let mut store = read(&dir);
    let out = change(&mut store, chrono::Utc::now().timestamp());
    write(&dir, &store).context("write")?;
    drop(lock);
    Ok(out)
}

/// The queue as it stands, without creating anything.
pub fn snapshot() -> Store {
    read(&env::state_dir())
}

/// What a run that sends would send now, for `--dry-run`.
pub fn print_pending(store: &Store) {
    let mut n = 0;
    for (key, f) in &store.faults {
        for m in &f.pending {
            n += 1;
            println!(
                "[dry-run alarm] {} {key}: {} — {}",
                m.kind.label(),
                m.title,
                m.text
            );
        }
    }
    if n == 0 {
        println!("[dry-run alarm] nothing to send");
    }
}

/// One call, capped by the run's budget. Every failure that is not our own bug leaves the
/// message in the queue, so a missing token file or a server that will not answer is a failure,
/// never a skip. Without an address no call is made at all: see `crate::faults`.
pub fn push(key: &str, m: &Message, dl: &Deadline) -> Outcome {
    let body = match body(key, m) {
        Ok(v) => v,
        Err(err) => {
            eprintln!("alarm: {key} {} dropped: {err}", m.kind.label());
            return Outcome::Dropped;
        }
    };
    let Some(url) = url() else {
        eprintln!("alarm: {key} {} kept: {URL_KEY} is not set", m.kind.label());
        return Outcome::Later;
    };
    let token = match token() {
        Ok(t) => t,
        Err(err) => {
            eprintln!("alarm: {key} {} kept: {err}", m.kind.label());
            return Outcome::Later;
        }
    };
    let agent = ureq::AgentBuilder::new()
        .timeout(dl.left().min(Duration::from_secs(CALL_LIMIT_S)))
        // The token goes with the request: an address the route redirects to never sees it.
        .redirects(0)
        .build();
    match agent
        .post(&url)
        .set("Authorization", &format!("Bearer {token}"))
        .send_json(body)
    {
        Ok(resp) => said(key, m, resp.status(), None),
        Err(ureq::Error::Status(code, resp)) => said(key, m, code, resp.header("Retry-After")),
        Err(err) => {
            eprintln!("alarm: {key} {} kept: {err}", m.kind.label());
            Outcome::Later
        }
    }
}

fn said(key: &str, m: &Message, code: u16, retry_after: Option<&str>) -> Outcome {
    let out = answer(code, m.kind, retry_after);
    match out {
        Outcome::Delivered => {}
        Outcome::Dropped => eprintln!("alarm: {key} {} dropped: HTTP {code}", m.kind.label()),
        Outcome::Reopen => eprintln!(
            "alarm: {key} {} dropped: HTTP {code}, the route no longer has this fault",
            m.kind.label()
        ),
        Outcome::Later | Outcome::After(_) => {
            eprintln!("alarm: {key} {} kept: HTTP {code}", m.kind.label())
        }
    }
    out
}

/// Deliver everything the queue owes, the shop before the other keys, and keep the rest for a
/// later run. Called at the end of a run, after its mail and ping work, so no alarm delays a
/// mail. A state file that cannot be had ends the alarm work of this run, not the run.
pub fn deliver(dl: &Deadline) {
    if let Err(err) = update(dl, |s, t| {
        s.recover(t);
        s.reminders(t);
    }) {
        eprintln!("alarm: state: {err:#}");
        return;
    }
    while !dl.expired() {
        let claimed = match update(dl, |s, t| s.claim(t)) {
            Ok(c) => c,
            Err(err) => {
                eprintln!("alarm: state: {err:#}");
                return;
            }
        };
        let (key, m) = match claimed {
            Claimed::Next(key, m) => (key, m),
            Claimed::RateLimited => {
                println!("alarm: the per-minute limit is used; the rest waits for the next run");
                break;
            }
            Claimed::Waiting | Claimed::Nothing => break,
        };
        let out = push(&key, &m, dl);
        if out == Outcome::Delivered {
            println!("alarm: {key} {} delivered", m.kind.label());
        }
        if let Err(err) = update(dl, |s, t| s.apply(&key, &m, out, t)) {
            eprintln!("alarm: state: {err:#}");
            return;
        }
    }
    let queued = snapshot().queued();
    if queued > 0 {
        println!("alarm: {queued} message(s) still kept for a later run");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(kind: Kind) -> Message {
        Message {
            kind,
            title: "The shop does not answer".into(),
            text: "Its health check failed twice.".into(),
        }
    }

    fn store_with(key: &str, f: Fault) -> Store {
        Store {
            faults: BTreeMap::from([(key.to_string(), f)]),
            ..Store::default()
        }
    }

    fn queued_kinds(store: &Store, key: &str) -> Vec<Kind> {
        store.faults[key].pending.iter().map(|m| m.kind).collect()
    }

    #[test]
    fn a_fault_is_opened_and_closed_once() {
        let mut s = Store::default();
        s.open("shop.down", msg(Kind::Fault));
        s.open("shop.down", msg(Kind::Fault));
        assert_eq!(s.faults["shop.down"].pending.len(), 1);
        s.close("shop.down", msg(Kind::Over));
        s.close("shop.down", msg(Kind::Over));
        let kinds: Vec<Kind> = s.faults["shop.down"]
            .pending
            .iter()
            .map(|m| m.kind)
            .collect();
        assert_eq!(kinds, vec![Kind::Fault, Kind::Over]);
        assert!(!s.faults["shop.down"].active);
    }

    #[test]
    fn a_fault_that_ends_before_anything_is_delivered_still_says_both() {
        let mut s = Store::default();
        s.open("disk.main", msg(Kind::Fault));
        s.close("disk.main", msg(Kind::Over));
        let (key, first) = s.claim(100).into_next();
        assert_eq!(first.kind, Kind::Fault);
        s.apply(&key, &first, Outcome::Delivered, 100);
        let (_, second) = s.claim(101).into_next();
        assert_eq!(second.kind, Kind::Over);
        s.apply(&key, &second, Outcome::Delivered, 101);
        assert!(s.faults.is_empty());
    }

    #[test]
    fn an_end_that_never_went_out_is_undone_by_the_next_start() {
        // Both messages are owed and nothing reached the route: the start that follows makes the
        // queue speak of the fault that is happening now, not of the end that has been undone.
        let mut s = Store::default();
        s.open("shop.down", msg(Kind::Fault));
        s.close("shop.down", msg(Kind::Over));
        s.open("shop.down", msg(Kind::Fault));
        assert_eq!(
            queued_kinds(&s, "shop.down"),
            [Kind::Fault],
            "the end was undone"
        );
        assert!(s.faults["shop.down"].active);
        s.close("shop.down", msg(Kind::Over));
        assert_eq!(queued_kinds(&s, "shop.down"), [Kind::Fault, Kind::Over]);
    }

    #[test]
    fn a_flapping_fault_ends_every_time_it_ends() {
        // The fault itself is at the route already. Every end that follows has to reach it, or the
        // key would stay open there for good.
        let mut s = Store::default();
        s.open("shop.down", msg(Kind::Fault));
        let (key, first) = s.claim(100).into_next();
        s.apply(&key, &first, Outcome::Delivered, 100);
        s.close("shop.down", msg(Kind::Over));
        s.open("shop.down", msg(Kind::Fault));
        assert_eq!(
            queued_kinds(&s, "shop.down"),
            Vec::<Kind>::new(),
            "the route has the fault already"
        );
        s.close("shop.down", msg(Kind::Over));
        let (key, second) = s.claim(200).into_next();
        assert_eq!(second.kind, Kind::Over);
        s.apply(&key, &second, Outcome::Delivered, 200);
        assert!(s.faults.is_empty(), "the second end closed the record");
    }

    #[test]
    fn twenty_flaps_queue_never_more_than_one_fault_and_one_over() {
        let mut s = Store::default();
        for n in 0..20 {
            s.open("disk.main", msg(Kind::Fault));
            s.close("disk.main", msg(Kind::Over));
            assert_eq!(
                queued_kinds(&s, "disk.main"),
                [Kind::Fault, Kind::Over],
                "flap {n}"
            );
        }
        // The same flapping with every message delivered: each flap is announced, nothing is left
        // behind and no minute is asked for more than the two calls of one flap.
        let mut t = Store::default();
        for n in 0..20u32 {
            let now = 1_000 + 61 * i64::from(n);
            t.open("disk.main", msg(Kind::Fault));
            t.close("disk.main", msg(Kind::Over));
            let mut went = Vec::new();
            while let Claimed::Next(key, m) = t.claim(now) {
                went.push(m.kind);
                t.apply(&key, &m, Outcome::Delivered, now);
            }
            assert_eq!(went, [Kind::Fault, Kind::Over], "flap {n}");
            assert!(t.faults.is_empty(), "flap {n} left a record behind");
        }
    }

    #[test]
    fn reminders_come_four_hours_after_a_delivery_only() {
        let mut f = Fault {
            active: true,
            opened: Some(msg(Kind::Fault)),
            last_delivered: 1_000,
            ..Fault::default()
        };
        let mut s = Store {
            faults: BTreeMap::from([("shop.down".to_string(), f.clone())]),
            ..Store::default()
        };
        s.reminders(1_000 + REMIND_S - 1);
        assert!(s.faults["shop.down"].pending.is_empty());
        s.reminders(1_000 + REMIND_S);
        assert_eq!(s.faults["shop.down"].pending, vec![msg(Kind::Reminder)]);
        // One reminder at a time, and none for a fault that was never delivered or is over.
        s.reminders(1_000 + 2 * REMIND_S);
        assert_eq!(s.faults["shop.down"].pending.len(), 1);
        let (key, m) = s.claim(1_000 + 2 * REMIND_S).into_next();
        s.apply(&key, &m, Outcome::Delivered, 1_000 + 2 * REMIND_S);
        s.faults.get_mut("shop.down").unwrap().active = false;
        s.reminders(1_000 + 3 * REMIND_S);
        assert!(s.faults["shop.down"].pending.is_empty());
        f.last_delivered = 0;
        let mut never = store_with("shop.down", f);
        never.reminders(i64::MAX / 2);
        assert!(never.faults["shop.down"].pending.is_empty());
    }

    #[test]
    fn a_claim_that_was_never_settled_goes_back_to_the_front() {
        let mut s = Store::default();
        s.open("shop.down", msg(Kind::Fault));
        s.close("shop.down", msg(Kind::Over));
        let (key, m) = s.claim(500).into_next();
        assert_eq!(m.kind, Kind::Fault);
        s.recover(500 + CLAIM_S - 1);
        assert_eq!(s.faults[&key].inflight.as_ref().unwrap().kind, Kind::Fault);
        assert_eq!(s.claim(500 + CLAIM_S), Claimed::Nothing);
        s.recover(500 + CLAIM_S);
        let back = s.faults[&key]
            .pending
            .iter()
            .map(|m| m.kind)
            .collect::<Vec<_>>();
        assert_eq!(back, vec![Kind::Fault, Kind::Over]);
        assert!(s.faults[&key].inflight.is_none());
    }

    #[test]
    fn a_retry_keeps_its_place_and_its_key_and_ends_the_record_when_over() {
        let mut s = Store::default();
        s.open("shop.down", msg(Kind::Fault));
        let (key, m) = s.claim(100).into_next();
        s.apply(&key, &m, Outcome::Later, 100);
        assert_eq!(s.faults[&key].next_try, 101);
        assert_eq!(s.claim(100), Claimed::Waiting);
        let (key, m) = s.claim(101).into_next();
        s.apply(&key, &m, Outcome::Later, 101);
        assert_eq!(s.faults[&key].next_try, 103);
        let (key, m) = s.claim(103).into_next();
        s.apply(&key, &m, Outcome::After(60), 103);
        assert_eq!(
            s.faults[&key].pending.len(),
            1,
            "a retry is the same one message, not a copy"
        );
        let (key, m) = s.claim(163).into_next();
        s.apply(&key, &m, Outcome::Delivered, 163);
        assert_eq!(s.faults[&key].last_delivered, 163);
        s.close(&key, msg(Kind::Over));
        let (key, over) = s.claim(164).into_next();
        assert_eq!(over.kind, Kind::Over);
        s.apply(&key, &over, Outcome::Delivered, 164);
        assert!(s.faults.is_empty());
        assert!(s.counters.is_empty());
    }

    #[test]
    fn the_backoff_ladder_ends_at_fifteen_minutes() {
        let got: Vec<i64> = (0..7).map(backoff).collect();
        assert_eq!(got, vec![1, 2, 4, 8, 900, 900, 900]);
    }

    #[test]
    fn every_answer_of_the_contract() {
        assert_eq!(answer(201, Kind::Fault, None), Outcome::Delivered);
        assert_eq!(answer(200, Kind::Over, None), Outcome::Delivered);
        assert_eq!(answer(400, Kind::Fault, None), Outcome::Dropped);
        assert_eq!(answer(400, Kind::Reminder, None), Outcome::Dropped);
        assert_eq!(answer(400, Kind::Test, None), Outcome::Dropped);
        assert_eq!(answer(400, Kind::Over, None), Outcome::After(3_600));
        assert_eq!(answer(302, Kind::Fault, None), Outcome::Later);
        assert_eq!(answer(401, Kind::Fault, None), Outcome::After(3600));
        assert_eq!(answer(409, Kind::Over, None), Outcome::Delivered);
        assert_eq!(answer(409, Kind::Reminder, None), Outcome::Reopen);
        assert_eq!(answer(429, Kind::Fault, Some("7")), Outcome::After(7));
        assert_eq!(answer(429, Kind::Fault, Some("soon")), Outcome::Later);
        assert_eq!(answer(429, Kind::Fault, Some("-4")), Outcome::Later);
        assert_eq!(
            answer(429, Kind::Fault, Some("999999")),
            Outcome::After(3600)
        );
        assert_eq!(answer(502, Kind::Fault, None), Outcome::Later);
        assert_eq!(answer(503, Kind::Test, None), Outcome::Later);
    }

    #[test]
    fn a_reminder_the_server_lost_reopens_the_fault_with_the_same_key() {
        let mut s = Store::default();
        s.open("shop.down", msg(Kind::Fault));
        let (key, fault) = s.claim(100).into_next();
        s.apply(&key, &fault, Outcome::Delivered, 100);
        s.reminders(100 + REMIND_S);
        let (key, reminder) = s.claim(100 + REMIND_S).into_next();
        assert_eq!(reminder.kind, Kind::Reminder);
        s.apply(&key, &reminder, Outcome::Reopen, 100 + REMIND_S);
        let again = s.claim(100 + REMIND_S).into_next();
        assert_eq!((again.0.as_str(), again.1.kind), ("shop.down", Kind::Fault));
        // A 409 on the reopened fault is the end of it, not another round.
        s.apply(&again.0, &again.1, Outcome::Dropped, 100 + REMIND_S + 1);
        assert!(s.faults["shop.down"].pending.is_empty());
        s.reminders(100 + 2 * REMIND_S + 1);
        assert_eq!(s.faults["shop.down"].pending.len(), 1);
    }

    #[test]
    fn a_reminder_of_a_fault_that_ended_while_it_was_away_says_nothing_more() {
        let mut s = Store::default();
        s.open("shop.down", msg(Kind::Fault));
        let (key, fault) = s.claim(100).into_next();
        s.apply(&key, &fault, Outcome::Delivered, 100);
        s.reminders(100 + REMIND_S);
        let (key, reminder) = s.claim(100 + REMIND_S).into_next();
        assert_eq!(reminder.kind, Kind::Reminder);
        // The fault ends while the reminder is on its way, so the end is owed too.
        s.close(&key, msg(Kind::Over));
        s.apply(&key, &reminder, Outcome::Reopen, 100 + REMIND_S + 1);
        // The route has no open key for it, and the fault it would reopen is over: the queue
        // would speak of a fault that is not happening, and of an end of a fault it never had.
        assert!(s.faults.is_empty(), "the record leaves with the fault");
        assert_eq!(s.claim(100 + REMIND_S + 2), Claimed::Nothing);
        // The next outage is a fault of its own, and is said as one.
        s.open("shop.down", msg(Kind::Fault));
        let (key, again) = s.claim(100 + REMIND_S + 3).into_next();
        assert_eq!((key.as_str(), again.kind), ("shop.down", Kind::Fault));
        s.apply(&key, &again, Outcome::Delivered, 100 + REMIND_S + 3);
        assert_eq!(s.claim(100 + REMIND_S + 4), Claimed::Nothing);
    }

    #[test]
    fn a_reminder_of_a_fault_that_began_again_reopens_it_once() {
        let mut s = Store::default();
        s.open("shop.down", msg(Kind::Fault));
        let (key, fault) = s.claim(100).into_next();
        s.apply(&key, &fault, Outcome::Delivered, 100);
        s.reminders(100 + REMIND_S);
        let (key, reminder) = s.claim(100 + REMIND_S).into_next();
        s.close(&key, msg(Kind::Over));
        s.open(&key, msg(Kind::Fault));
        assert!(s.faults[&key].active);
        s.apply(&key, &reminder, Outcome::Reopen, 100 + REMIND_S + 1);
        assert_eq!(queued_kinds(&s, "shop.down"), [Kind::Fault]);
        let (key, again) = s.claim(100 + REMIND_S + 2).into_next();
        assert_eq!((key.as_str(), again.kind), ("shop.down", Kind::Fault));
        s.apply(&key, &again, Outcome::Delivered, 100 + REMIND_S + 2);
        assert_eq!(
            s.claim(100 + REMIND_S + 3),
            Claimed::Nothing,
            "one fault, said once"
        );
        assert!(s.faults["shop.down"].active);
    }

    #[test]
    fn the_shop_is_asked_before_the_other_keys() {
        let mut s = Store::default();
        for key in ["machines.single", FIRST, "checks.sentinel"] {
            s.open(key, msg(Kind::Fault));
        }
        let mut order: Vec<String> = Vec::new();
        for n in 0..3 {
            let (key, m) = s.claim(100 + n).into_next();
            assert_eq!(m.kind, Kind::Fault);
            order.push(key.clone());
            s.apply(&key, &m, Outcome::Delivered, 100 + n);
        }
        assert_eq!(
            order,
            [FIRST, "checks.sentinel", "machines.single"],
            "the shop first, then the others in key order"
        );
    }

    #[test]
    fn ten_calls_a_minute_share_one_count() {
        let mut s = Store::default();
        for i in 0..12 {
            let key = format!("disk.{i}");
            s.open(&key, msg(Kind::Fault));
            s.close(&key, msg(Kind::Over));
        }
        for i in 0..10 {
            assert!(matches!(s.claim(1_000), Claimed::Next(..)), "call {i}");
        }
        assert_eq!(s.calls.len(), 10);
        assert_eq!(s.claim(1_059), Claimed::RateLimited);
        assert!(matches!(s.claim(1_061), Claimed::Next(..)));
    }

    #[test]
    fn a_dropped_request_starts_the_reminder_clock() {
        let mut s = Store::default();
        s.open("shop.down", msg(Kind::Fault));
        let (key, m) = s.claim(100).into_next();
        s.apply(&key, &m, Outcome::Dropped, 100);
        assert!(s.faults["shop.down"].pending.is_empty());
        s.reminders(101);
        assert!(s.faults["shop.down"].pending.is_empty());
        s.reminders(100 + REMIND_S);
        assert_eq!(s.faults["shop.down"].pending.len(), 1);
    }

    #[test]
    fn the_body_is_the_five_fields_of_the_contract() {
        let v = body("machines.single", &msg(Kind::Fault)).unwrap();
        let mut fields: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        fields.sort_unstable();
        assert_eq!(fields, ["key", "kind", "source", "text", "title"]);
        assert_eq!(v["kind"], "fault");
        assert_eq!(v["source"], "pokoin-ops");
        assert!(body("Bad Key", &msg(Kind::Fault)).is_err());
        assert!(body("", &msg(Kind::Fault)).is_err());
        assert!(body(&"k".repeat(121), &msg(Kind::Fault)).is_err());
        assert!(body(
            "shop.down",
            &Message {
                kind: Kind::Fault,
                title: String::new(),
                text: "t".into()
            }
        )
        .is_err());
        assert!(body(
            "shop.down",
            &Message {
                kind: Kind::Fault,
                title: "t".into(),
                text: String::new()
            }
        )
        .is_err());
        let long = "é".repeat(121);
        assert!(body(
            "shop.down",
            &Message {
                kind: Kind::Fault,
                title: long.clone(),
                text: "t".into()
            }
        )
        .is_err());
        assert!(body(
            "shop.down",
            &Message {
                kind: Kind::Fault,
                title: "t".into(),
                text: "é".repeat(1001)
            }
        )
        .is_err());
        assert!(body(
            "shop.down",
            &Message {
                kind: Kind::Fault,
                title: "t".into(),
                text: "two\nlines".into()
            }
        )
        .is_err());
        assert!(body(
            "shop.down",
            &Message {
                kind: Kind::Fault,
                title: "t".into(),
                text: "!shout".into()
            }
        )
        .is_err());
        assert!(body("shop.down", &msg(Kind::Test)).is_ok());
    }

    #[test]
    fn a_title_is_held_to_the_rules_of_a_text() {
        let at = |title: &str, text: &str| Message {
            kind: Kind::Fault,
            title: title.to_string(),
            text: text.to_string(),
        };
        assert!(body("shop.down", &at("The shop does not answer", "t")).is_ok());
        // Both fields at exactly their limit, and one character over it.
        assert!(body("shop.down", &at(&"t".repeat(120), &"x".repeat(1_000))).is_ok());
        assert!(body("shop.down", &at(&"t".repeat(121), "x")).is_err());
        assert!(body("shop.down", &at("t", &"x".repeat(1_001))).is_err());
        assert!(body("shop.down", &at("", "x")).is_err());
        assert!(body("shop.down", &at("t", "")).is_err());
        for bad in ["two\nlines", "tab\there", "bell\u{7}"] {
            assert!(body("shop.down", &at(bad, "x")).is_err(), "{bad:?}");
            assert!(body("shop.down", &at("t", bad)).is_err(), "{bad:?}");
        }
        assert!(body("shop.down", &at("!shout", "x")).is_err());
        assert!(body("shop.down", &at("t", "!shout")).is_err());
        assert!(body("shop.down", &at("!", "x")).is_err());
    }

    #[test]
    fn only_a_tls_address_or_this_machine_is_an_alarm_route() {
        for good in [
            "https://monitor.example.invalid",
            "https://monitor.example.invalid/v1/monitor/alarm",
            "http://127.0.0.1:8080",
            "http://127.0.0.1/alarm",
            "http://localhost",
            "http://localhost:3000",
        ] {
            assert!(is_own_address(good), "{good} is ours");
        }
        for bad in [
            "http://monitor.example.invalid",
            "https:/monitor.example.invalid",
            "http://127.0.0.1.evil.example.invalid",
            "http://localhost.evil.example.invalid",
            "http://127001",
            "monitor.example.invalid",
            "ftp://127.0.0.1",
        ] {
            assert!(!is_own_address(bad), "{bad} is not ours");
        }
    }

    #[test]
    fn a_write_that_cannot_finish_leaves_no_temporary_behind() {
        let dir = tempfile::tempdir().unwrap();
        // A directory cannot be replaced by a file: the rename fails after the write.
        let blocked = dir.path().join("blocked");
        std::fs::create_dir(&blocked).unwrap();
        assert!(write_atomic(&blocked, b"x").is_err());
        let good = dir.path().join("good");
        write_atomic(&good, b"y").unwrap();
        assert_eq!(std::fs::read(&good).unwrap(), b"y");
        assert_eq!(
            std::fs::metadata(&good).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn the_state_file_is_private_and_replaced_whole() {
        let dir = tempfile::tempdir().unwrap();
        let store = store_with(
            "shop.down",
            Fault {
                active: true,
                opened: Some(msg(Kind::Fault)),
                ..Fault::default()
            },
        );
        assert_eq!(read(dir.path()).faults.len(), 0);
        write(dir.path(), &store).unwrap();
        assert_eq!(read(dir.path()), store);
        assert_eq!(
            std::fs::metadata(dir.path().join(STATE_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        std::fs::write(dir.path().join(STATE_FILE), "not json").unwrap();
        assert_eq!(read(dir.path()), Store::default());
    }
}
