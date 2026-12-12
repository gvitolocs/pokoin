//! Phone alarms: the owner's alarm route, the queue that keeps what could not be sent, and the
//! one state file `alarm-send`, `sentinel --role nezopt` and `pi-health` share. The two checks
//! only write the queue and then start the sender without waiting for it; `alarm-send` is the one
//! that claims a message and calls the route, so a slow answer holds up no check. A message that
//! cannot be delivered stays in that file and is tried again by the next sender run, so every
//! alarm is sent at least once; the route drops a repeat by its key. Without an alarm address
//! nothing at all happens. The bearer token is the one line of the credential of the unit, read at
//! the moment of sending, and it appears in no log, error, argument or queued file. What is said,
//! and when, lives in `crate::faults`; nothing here takes a word from a log, a command or a setting.

use crate::{env, hc};
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::{Duration, Instant};

pub const URL_KEY: &str = "POKOIN_OPS_ALARM_URL";
/// The directory systemd loads the credentials of a unit into. It is read from the process
/// environment only: no env file of this host names it, and no setting points anywhere else.
const CREDENTIALS_DIR: &str = "CREDENTIALS_DIRECTORY";
/// The one credential of the alarm route, as `pokoin-alarm-send.service` loads it.
const CREDENTIAL: &str = "monitor.token";
/// The only path ever posted: a base that already ends in it is used as it is.
pub const ROUTE: &str = "/v1/monitor/alarm";
pub const SOURCE: &str = "pokoin-ops";
/// The fault the phone is asked about before any other key of the same standing.
pub const FIRST: &str = "shop.down";
/// The unit whose sender this is, and the dead-man check of that sender.
pub const UNIT: &str = "pokoin-alarm-send.service";

/// A remote address is only taken over TLS; a plain one is allowed on this machine alone.
const HTTPS_SCHEME: &str = "https://";
const PLAIN_HOSTS: [&str; 2] = ["http://127.0.0.1", "http://localhost"];

/// One POST may not outlive this: the receiver may take a minute to answer.
const CALL_LIMIT_S: u64 = 75;
/// One `alarm-send` run, which leaves room for three full calls.
const RUN_LIMIT_S: u64 = 240;
/// The alarm work of one check run: its probes and the queue, and never a call.
const CHECK_LIMIT_S: u64 = 20;
/// The route takes at most this many calls a minute; the count is in the shared state.
const RATE_MAX: usize = 10;
const RATE_WINDOW_S: i64 = 60;
/// One reminder per fault this long after the last message that was delivered.
pub const REMIND_S: i64 = 4 * 3600;
/// A 401 means the token is wrong for every key: nothing is tried again before this.
const AUTH_HOLD_S: i64 = 300;
/// An hour: the wait after a 400 on an "over", the retry of a fixed message the route refuses too,
/// and the most a `Retry-After` may ask for.
const HOUR_S: i64 = 3600;
/// A fault the route has still not been told about after this is a failure of the sender.
const STALE_S: i64 = 600;
/// A failed attempt is retried after 1, 2, 4, 8 s, then every so often for good.
const BACKOFF_S: [i64; 4] = [1, 2, 4, 8];
const BACKOFF_MAX_S: i64 = 900;
/// The state file is only held for a disk write, so waiting this long for it is enough; a lock
/// still held then means the other program is in trouble, and this run gives up on its alarms.
const LOCK_WAIT: Duration = Duration::from_secs(2);
const LOCK_RETRY: Duration = Duration::from_millis(50);
const KEY_MAX: usize = 120;
const TITLE_MAX: usize = 120;
const TEXT_MAX: usize = 1000;
const STATE_FILE: &str = "alarms.json";
const LOCK_FILE: &str = "alarms.lock";
/// The sender's own lock: only one sender runs at a time, for its whole run.
const SENDER_LOCK_FILE: &str = "alarm-send.lock";

/// The dead-man body of every reason this sender pings fail for, and of its success. No key, no
/// title, no text, no address and no token is ever part of one.
const PING_OK: &str = "the alarm queue is delivered";
const PING_TOKEN: &str = "the alarm route refused the token";
const PING_CREDENTIAL: &str = "the alarm credential cannot be used";
const PING_REFUSED: &str = "the operations checks could not say a fault";
const PING_STATE: &str = "the alarm queue file cannot be read or written";
const PING_STALE: &str = "an alarm has been waiting longer than allowed";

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

/// One alarm: the `kind`, `title` and `text` of the contract, and the two times of its place in
/// the queue. Both times survive a retry and a restart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub kind: Kind,
    pub title: String,
    pub text: String,
    /// When it was queued (unix s).
    #[serde(default)]
    pub queued_at: i64,
    /// When it was last tried (unix s); 0 = the route has never been asked about it.
    #[serde(default)]
    pub tried: i64,
}

impl Message {
    /// A message that was just queued: what it says, when, and that it was never tried.
    pub fn new(kind: Kind, title: &str, text: &str, now: i64) -> Message {
        Message {
            kind,
            title: title.to_string(),
            text: text.to_string(),
            queued_at: now,
            tried: 0,
        }
    }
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
    /// When a message of this key was last tried (unix s); 0 = never tried. A key whose last try
    /// is longest ago goes before the keys of the same standing.
    #[serde(default)]
    pub last_try: i64,
    /// The route refused a fault of this key, so what it owes now is the fixed short message of
    /// `crate::faults` and not one of the key's own.
    #[serde(default)]
    pub fixed: bool,
    /// The route refused that fixed short message too and still owes it: every sender run says so,
    /// whether or not the run made a call, until the route takes it or a new fault of the key is
    /// queued.
    #[serde(default)]
    pub refused_fixed: bool,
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

    /// A message that was not delivered goes back to the front of what this key owes, unless it is
    /// a reminder of a fault that is no longer active: that one is owed no more. True when it went
    /// back.
    fn give_back(&mut self, m: Message) -> bool {
        if m.kind == Kind::Reminder && !self.active {
            return false;
        }
        self.pending.insert(0, m);
        true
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
/// clock of each, the detector counters and the call times; one file for the sender and for the
/// two checks that write to it. Deleting it while a fault is open loses the reminders of that
/// fault.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub faults: BTreeMap<String, Fault>,
    #[serde(default)]
    pub counters: BTreeMap<String, Counter>,
    #[serde(default)]
    pub calls: Vec<i64>,
    /// Send nothing before this time (unix s) after a 401: the token is wrong for every key.
    /// 0 = no hold.
    #[serde(default)]
    pub auth_hold: i64,
    /// A 401 stands here until an answer that shows the route took the token ends it; a 5xx, a
    /// redirect and no answer at all leave it as it is. The sender pings fail while it stands.
    #[serde(default)]
    pub refused: bool,
}

impl Store {
    /// The fault has begun. A fault that is active already has said it once. An "over" the route
    /// has not been told about yet is undone by this start rather than answered with a second
    /// "fault"; one it was told about stays, because the route may have it, and the fault is said
    /// behind it.
    pub fn open(&mut self, key: &str, m: Message) {
        let f = self.faults.entry(key.to_string()).or_default();
        if f.active {
            return;
        }
        f.active = true;
        if f.opened.is_none() {
            f.opened = Some(m.clone());
        }
        if f.pending
            .last()
            .is_some_and(|last| last.kind == Kind::Over && last.tried == 0)
        {
            f.pending.pop();
            return;
        }
        if f.owed_newest() != Some(Kind::Fault) {
            f.pending.push(m);
            f.fixed = false;
            f.refused_fixed = false;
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
            f.pending
                .push(Message::new(Kind::Reminder, &open.title, &open.text, now));
        }
    }

    /// A claim that was never settled. Only the holder of the sender's lock claims a message, so
    /// one found in the file comes from a sender that died: it goes back to its place at once,
    /// with no wait, and the sender that finds it is the one that tries it again. A record that is
    /// then empty and not active goes away.
    pub fn recover(&mut self) {
        let mut gone = Vec::new();
        for (key, f) in self.faults.iter_mut() {
            if let Some(m) = f.inflight.take() {
                f.give_back(m);
            }
            f.claimed_at = 0;
            if !f.active && f.pending.is_empty() {
                gone.push(key.clone());
            }
        }
        for key in gone {
            self.faults.remove(&key);
            self.counters.remove(&key);
        }
    }

    /// The route refused a fault of ours: what the key owes is the fixed short message instead of
    /// it, due at once, and the opening message of the key becomes that one too, so reminders and
    /// a later re-opening use it. `m` is that short message with the `queued_at` of the fault it
    /// takes the place of, so the age of an undelivered fault does not start anew at every refusal.
    /// A fixed message the route refuses too is kept and tried again after an hour; the returned
    /// true says that happened.
    pub fn refuse(&mut self, key: &str, m: &Message, now: i64) -> bool {
        let Some(f) = self.faults.get_mut(key) else {
            return false;
        };
        let again = f.fixed;
        let short = Message::new(Kind::Fault, &m.title, &m.text, m.queued_at);
        f.fixed = true;
        f.refused_fixed = again;
        f.opened = Some(short.clone());
        f.pending.insert(0, short);
        f.next_try = if again { now + HOUR_S } else { 0 };
        again
    }

    /// The next message that may go out, marked as in flight, or why nothing may. A key that owes
    /// a fault goes before every key that owes only a reminder or an end; among equals the key
    /// whose last try is longest ago comes first, never tried first, then `FIRST`, then the name.
    /// Each key's own messages stay in the order they were queued.
    pub fn claim(&mut self, now: i64) -> Claimed {
        if self.auth_hold > now {
            return Claimed::Waiting;
        }
        self.calls.retain(|t| *t > now - RATE_WINDOW_S);
        let room = self.calls.len() < RATE_MAX;
        let mut owed = false;
        let mut keys: Vec<String> = self.faults.keys().cloned().collect();
        keys.sort_by(|a, b| rank(&self.faults[a], a).cmp(&rank(&self.faults[b], b)));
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
            let mut m = f.pending.remove(0);
            m.tried = now;
            f.inflight = Some(m.clone());
            f.claimed_at = now;
            f.last_try = now;
            self.calls.push(now);
            return Claimed::Next(key, m);
        }
        match (owed, room) {
            (true, false) => Claimed::RateLimited,
            (true, true) => Claimed::Waiting,
            (false, _) => Claimed::Nothing,
        }
    }

    /// Write the answer back: done, back into the queue, or the fault reopened. A fault that is
    /// over and has nothing left owed is dropped from the file.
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
                f.fixed = false;
                f.refused_fixed = false;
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
                let again = f
                    .opened
                    .clone()
                    .filter(|o| o.kind == Kind::Fault)
                    .map(|o| Message::new(Kind::Fault, &o.title, &o.text, now));
                if f.active {
                    if !f.owed(Kind::Fault) {
                        if let Some(owed) = again {
                            f.pending.push(owed);
                            f.fixed = false;
                            f.refused_fixed = false;
                        }
                    }
                } else {
                    f.pending.retain(|owed| owed.kind != Kind::Over);
                }
            }
            Outcome::Later | Outcome::After(_) => {
                let wait = match out {
                    Outcome::After(s) => s,
                    _ => backoff(f.attempts),
                };
                if f.give_back(m.clone()) {
                    f.next_try = now + wait;
                    f.attempts += 1;
                } else {
                    // The fault ended while the reminder was away: it is owed no longer, and a
                    // failed call does not queue it again.
                    f.attempts = 0;
                    f.next_try = 0;
                }
            }
            Outcome::Refused => {
                // The token is wrong for every key: the message stays, and no key is tried again
                // before the hold is over.
                self.auth_hold = now + AUTH_HOLD_S;
                f.give_back(m.clone());
            }
            // Nothing was asked, because the credential cannot be read: the message goes back to
            // the place it had and the next run reads it again.
            Outcome::NoToken => {
                f.give_back(m.clone());
            }
            // The route refused a fault of ours. Nothing of it is kept: `Store::refuse` puts the
            // fixed short message in its place, which is why the record below is not dropped.
            Outcome::Fixed => {}
        }
        if !f.active && f.pending.is_empty() && out != Outcome::Fixed {
            self.faults.remove(key);
            self.counters.remove(key);
        }
    }

    /// Messages still owed to the route.
    #[cfg(test)]
    pub fn queued(&self) -> usize {
        self.faults.values().map(|f| f.pending.len()).sum()
    }

    /// True when the queue holds a message the route has never been asked about.
    pub fn owes_new(&self) -> bool {
        self.faults
            .values()
            .any(|f| f.pending.iter().any(|m| m.tried == 0))
    }

    /// The memory of a 401, from the answer of the route. A 401 sets it; an answer that shows the
    /// route took the token ends it. A 5xx, a redirect, or no answer at all (a transport error, a
    /// credential that cannot be read, our own field check) leave it as it is, because none of them
    /// says anything of the token.
    pub fn note(&mut self, status: Option<u16>) {
        match status {
            Some(401) => self.refused = true,
            Some(200 | 201 | 400 | 409 | 429) => self.refused = false,
            _ => {}
        }
    }

    /// True when a key owes a fixed short message the route refused too: the sender says so at
    /// every run until the route takes it, and not only at the run the answer came in.
    pub fn owes_refused_short(&self) -> bool {
        self.faults
            .values()
            .any(|f| f.refused_fixed && f.owed(Kind::Fault))
    }

    /// True when a fault the route has not been told about, one in flight included, was queued
    /// more than `STALE_S` ago.
    pub fn stale_fault(&self, now: i64) -> bool {
        self.faults.values().any(|f| {
            f.pending
                .iter()
                .chain(f.inflight.iter())
                .filter(|m| m.kind == Kind::Fault)
                .any(|m| now - m.queued_at > STALE_S)
        })
    }
}

/// The standing of one key. A key that owes only a reminder or an end comes after every key that
/// owes a fault, so a message that is slow or refused never keeps another one waiting for more
/// than its own call.
fn rank<'a>(f: &Fault, key: &'a str) -> (bool, i64, bool, &'a str) {
    (!f.owed(Kind::Fault), f.last_try, key != FIRST, key)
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
    /// Never again: a reminder or a test the route rejects, or a 409 on a fault. A fault of ours
    /// is never dropped, it is refused instead.
    Dropped,
    /// 409 on a reminder: the route has no open key for it, so `Store::apply` opens the fault
    /// again when it is still happening.
    Reopen,
    /// Keep it, and retry from the ladder.
    Later,
    /// Keep it, and not before this many seconds.
    After(i64),
    /// Keep it: the credential cannot be read, so no call was made at all.
    NoToken,
    /// The token is wrong for every key: the message stays, the run ends, and no key is tried
    /// again for `AUTH_HOLD_S`.
    Refused,
    /// The route refused a fault of ours, or our own field check would not let it out: the key
    /// owes the fixed short message of `crate::faults` instead, and `Store::refuse` puts it there.
    Fixed,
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
        // A fault is never dropped: the key owes a short message that says a fault was reported
        // and its full message was refused. An "over" is kept too, because losing it would leave
        // the key open at the route for good.
        400 => match kind {
            Kind::Fault => Outcome::Fixed,
            Kind::Over => Outcome::After(HOUR_S),
            _ => Outcome::Dropped,
        },
        401 => Outcome::Refused,
        409 => match kind {
            Kind::Over => Outcome::Delivered,
            Kind::Reminder => Outcome::Reopen,
            _ => Outcome::Dropped,
        },
        429 => match seconds(retry_after) {
            Some(s) => Outcome::After(s.clamp(1, HOUR_S)),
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

/// The one line of the credential, read now. Neither the line nor the directory it was read from is
/// ever part of an error.
pub fn token() -> Result<String> {
    // The process environment only: the directory the unit's credentials are loaded into comes in
    // on this variable, and no env file of this host names it.
    let dir = std::env::var_os(CREDENTIALS_DIR)
        .ok_or_else(|| anyhow!("no credential directory: {CREDENTIAL} was not loaded"))?;
    let text = std::fs::read_to_string(Path::new(&dir).join(CREDENTIAL))
        .with_context(|| format!("{CREDENTIAL} is not readable"))?;
    let line = text.lines().next().unwrap_or_default().trim().to_string();
    if line.is_empty() {
        return Err(anyhow!("{CREDENTIAL} holds no token"));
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
pub struct Deadline {
    start: Instant,
    limit: Duration,
}

impl Deadline {
    /// The alarm work of one check run: its probes and the queue, never a call.
    pub fn start() -> Deadline {
        Deadline {
            start: Instant::now(),
            limit: Duration::from_secs(CHECK_LIMIT_S),
        }
    }

    /// One `alarm-send` run, and the one call of `alarm-test`: no send may outlive it, and no call
    /// of it outlives `CALL_LIMIT_S`.
    pub fn sender() -> Deadline {
        Deadline {
            start: Instant::now(),
            limit: Duration::from_secs(RUN_LIMIT_S),
        }
    }

    pub fn left(&self) -> Duration {
        self.limit.saturating_sub(self.start.elapsed())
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

/// Why the sender's lock was not taken. Only `Busy` is a quiet exit: the other reason is of the
/// state directory, and the run says so and pings fail.
enum LockError {
    /// Another sender holds the lock: nothing is sent twice.
    Busy,
    /// The lock file cannot be opened or locked.
    Broken(anyhow::Error),
}

impl Lock {
    fn open(dir: &Path, name: &str) -> Result<File> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(dir.join(name))?;
        // An old file of another mode is made private here, not left as it was.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        Ok(file)
    }

    /// Takes the lock without ever blocking: it is asked again every 50 ms, and no longer than
    /// the other program needs or the run's own budget, whichever comes first.
    fn acquire(dir: &Path, name: &str, dl: &Deadline) -> Result<Lock> {
        let file = Self::open(dir, name)?;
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

    /// The sender's own lock, taken once and held for its whole run. Another sender that finds it
    /// taken leaves at once, so no message is claimed and sent twice; a lock file that cannot be
    /// opened or locked is not that, and the caller is told which of the two it is.
    fn take(dir: &Path, name: &str) -> std::result::Result<Lock, LockError> {
        let file = Self::open(dir, name).map_err(LockError::Broken)?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(Lock(file));
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
            return Err(LockError::Busy);
        }
        Err(LockError::Broken(err.into()))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// The queue as it stands. A file that is not there yet is an empty queue; one that cannot be read,
/// or that holds no queue, is an error, because no run may guess what the route is owed.
fn read(dir: &Path) -> Result<Store> {
    match std::fs::read(dir.join(STATE_FILE)) {
        Ok(bytes) => serde_json::from_slice(&bytes).context(STATE_FILE),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Store::default()),
        Err(err) => Err(err).context(STATE_FILE),
    }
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
    let lock = Lock::acquire(&dir, LOCK_FILE, dl).context("lock")?;
    let mut store = read(&dir)?;
    let out = change(&mut store, chrono::Utc::now().timestamp());
    write(&dir, &store).context("write")?;
    drop(lock);
    Ok(out)
}

/// The queue as it stands, without creating anything. A dry run reads it and prints it, so a file
/// that cannot be read says nothing there.
pub fn snapshot() -> Store {
    read(&env::state_dir()).unwrap_or_default()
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
/// message in the queue, so a credential that cannot be read or a server that will not answer is a
/// failure, never a skip. Without an address no call is made at all: see `crate::faults`. The
/// second half is the status the route gave, and `None` when it gave none: no answer at all is not
/// an answer about the token.
pub fn push(key: &str, m: &Message, dl: &Deadline) -> (Outcome, Option<u16>) {
    let body = match body(key, m) {
        Ok(v) => v,
        // A fault of ours that would not pass the route's own limits is never dropped: the key
        // owes the fixed short message instead. One line, with the key and the kind, and no title,
        // no text and no answer's body.
        Err(err) if m.kind == Kind::Fault => {
            eprintln!("alarm: {key} fault refused by our own field check: {err}");
            return (Outcome::Fixed, None);
        }
        Err(err) => {
            eprintln!("alarm: {key} {} dropped: {err}", m.kind.label());
            return (Outcome::Dropped, None);
        }
    };
    let Some(url) = url() else {
        eprintln!("alarm: {key} {} kept: {URL_KEY} is not set", m.kind.label());
        return (Outcome::Later, None);
    };
    let token = match token() {
        Ok(t) => t,
        Err(err) => {
            eprintln!("alarm: {key} {} kept: {err}", m.kind.label());
            return (Outcome::NoToken, None);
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
        Ok(resp) => {
            let code = resp.status();
            (said(key, m, code, None), Some(code))
        }
        Err(ureq::Error::Status(code, resp)) => {
            (said(key, m, code, resp.header("Retry-After")), Some(code))
        }
        Err(err) => {
            eprintln!("alarm: {key} {} kept: {err}", m.kind.label());
            (Outcome::Later, None)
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
        Outcome::Fixed => eprintln!(
            "alarm: {key} {} refused: HTTP {code}, a short message takes its place",
            m.kind.label()
        ),
        Outcome::Refused => eprintln!(
            "alarm: {key} {} kept: HTTP {code}, the route refused the token",
            m.kind.label()
        ),
        Outcome::Later | Outcome::After(_) | Outcome::NoToken => {
            eprintln!("alarm: {key} {} kept: HTTP {code}", m.kind.label())
        }
    }
    out
}

/// One `alarm-send` run: the sender's own lock for its whole length, the queue, the calls, and the
/// dead-man ping of this unit at the end. `fixed` is the short message of `crate::faults` a refused
/// fault is replaced by, with the time that fault was queued at. It exits 0 whatever the route
/// answered, because a failed unit would mail every minute while the dead-man check mails once per
/// change. A call is started only while at least its own limit is left, so one run has room for
/// three full calls.
pub fn send(fixed: Message) {
    if url().is_none() {
        return;
    }
    if dry() {
        print_pending(&snapshot());
        return;
    }
    let dir = env::state_dir();
    if let Err(err) = std::fs::create_dir_all(&dir) {
        eprintln!("alarm: state: {err:#}");
        ping(hc::Kind::Fail, PING_STATE);
        return;
    }
    let _lock = match Lock::take(&dir, SENDER_LOCK_FILE) {
        Ok(lock) => lock,
        // Another sender holds it: nothing is sent twice, and this run has no ping of its own.
        Err(LockError::Busy) => {
            println!("alarm: another sender is running; this run sends nothing");
            return;
        }
        // The lock file cannot be opened or locked: the state directory is in trouble, and that is
        // said once and pinged.
        Err(LockError::Broken(err)) => {
            eprintln!("alarm: lock: {err}");
            ping(hc::Kind::Fail, PING_STATE);
            return;
        }
    };
    let dl = Deadline::sender();
    let mut bad: Option<&'static str> = None;
    // The credential is read on every run, also when nothing is queued: a run that cannot read it
    // sends nothing, leaves the queue as it is, and tells the dead-man.
    if let Err(err) = token() {
        eprintln!("alarm: {err}");
        bad = Some(PING_CREDENTIAL);
    }
    loop {
        if bad.is_some() || dl.left() < Duration::from_secs(CALL_LIMIT_S) {
            break;
        }
        let claimed = match update(&dl, |s, t| {
            // A claim found here comes from a sender that died: it is given back at once. The
            // checks only write the faults they saw, so the reminder clock is read here too, and
            // asking it twice in a run changes nothing.
            s.recover();
            s.reminders(t);
            s.claim(t)
        }) {
            Ok(c) => c,
            Err(err) => {
                eprintln!("alarm: state: {err:#}");
                bad = Some(PING_STATE);
                break;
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
        let (out, status) = push(&key, &m, &dl);
        if out == Outcome::Delivered {
            println!("alarm: {key} {} delivered", m.kind.label());
        }
        if let Err(err) = update(&dl, |s, t| {
            s.apply(&key, &m, out, t);
            s.note(status);
            if out == Outcome::Fixed {
                // The short message takes the place of the fault the route refused, and keeps the
                // time that fault was queued at, so an undelivered fault does not grow young again.
                let short = Message {
                    queued_at: m.queued_at,
                    ..fixed.clone()
                };
                s.refuse(&key, &short, t);
            }
        }) {
            eprintln!("alarm: state: {err:#}");
            bad = Some(PING_STATE);
            break;
        }
        if out == Outcome::NoToken {
            bad = Some(PING_CREDENTIAL);
        }
        if out == Outcome::Refused || out == Outcome::NoToken {
            // The token is wrong, or cannot be read: no further call of this run can do better, and
            // the next run reads the credential again.
            break;
        }
    }
    let now = chrono::Utc::now().timestamp();
    // A reason found here does not replace one the calls already gave.
    let why = bad.or_else(|| match read(&env::state_dir()) {
        Ok(store) if store.refused => Some(PING_TOKEN),
        Ok(store) if store.owes_refused_short() => Some(PING_REFUSED),
        Ok(store) if store.stale_fault(now) => Some(PING_STALE),
        Ok(_) => None,
        Err(err) => {
            eprintln!("alarm: state: {err:#}");
            Some(PING_STATE)
        }
    });
    match why {
        Some(why) => ping(hc::Kind::Fail, why),
        None => ping(hc::Kind::Success, PING_OK),
    }
}

/// One line to the dead-man check of this unit, naming the reason and nothing else, and one line
/// when the ping itself fails.
fn ping(kind: hc::Kind, body: &str) {
    let slug = hc::slug_for_unit(&hc::host_prefix(), UNIT);
    if let Err(err) = hc::ping(&slug, kind, body) {
        eprintln!("alarm: {err:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(kind: Kind) -> Message {
        Message::new(
            kind,
            "The shop does not answer",
            "Its health check failed twice.",
            0,
        )
    }

    /// The same message, queued at a given time.
    fn msg_at(kind: Kind, at: i64) -> Message {
        Message {
            queued_at: at,
            ..msg(kind)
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
        assert_eq!(
            s.faults["shop.down"].pending,
            vec![msg_at(Kind::Reminder, 1_000 + REMIND_S)]
        );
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
        // Only the sender claims, so a claim found in the file comes from a sender that died: it is
        // given back at once, there is no wait to outlive, and the time it was tried stays.
        let mut s = Store::default();
        s.open("shop.down", msg(Kind::Fault));
        s.close("shop.down", msg(Kind::Over));
        let (key, m) = s.claim(500).into_next();
        assert_eq!(m.kind, Kind::Fault);
        assert_eq!(m.tried, 500, "what was tried is written before the call");
        s.recover();
        let back = s.faults[&key]
            .pending
            .iter()
            .map(|m| (m.kind, m.tried))
            .collect::<Vec<_>>();
        assert_eq!(back, vec![(Kind::Fault, 500), (Kind::Over, 0)]);
        assert!(s.faults[&key].inflight.is_none());
        assert_eq!(s.faults[&key].claimed_at, 0);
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
        assert_eq!(answer(400, Kind::Fault, None), Outcome::Fixed);
        assert_eq!(answer(400, Kind::Reminder, None), Outcome::Dropped);
        assert_eq!(answer(400, Kind::Test, None), Outcome::Dropped);
        assert_eq!(answer(400, Kind::Over, None), Outcome::After(3_600));
        assert_eq!(answer(302, Kind::Fault, None), Outcome::Later);
        assert_eq!(answer(401, Kind::Fault, None), Outcome::Refused);
        assert_eq!(answer(401, Kind::Reminder, None), Outcome::Refused);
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
        assert!(body("shop.down", &Message::new(Kind::Fault, "", "t", 0)).is_err());
        assert!(body("shop.down", &Message::new(Kind::Fault, "t", "", 0)).is_err());
        let long = "é".repeat(121);
        assert!(body("shop.down", &Message::new(Kind::Fault, &long, "t", 0)).is_err());
        let too_long = "é".repeat(1001);
        assert!(body("shop.down", &Message::new(Kind::Fault, "t", &too_long, 0)).is_err());
        assert!(body(
            "shop.down",
            &Message::new(Kind::Fault, "t", "two\nlines", 0)
        )
        .is_err());
        assert!(body("shop.down", &Message::new(Kind::Fault, "t", "!shout", 0)).is_err());
        assert!(body("shop.down", &msg(Kind::Test)).is_ok());
    }

    #[test]
    fn a_title_is_held_to_the_rules_of_a_text() {
        let at = |title: &str, text: &str| Message::new(Kind::Fault, title, text, 0);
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
        assert_eq!(read(dir.path()).unwrap().faults.len(), 0);
        write(dir.path(), &store).unwrap();
        assert_eq!(read(dir.path()).unwrap(), store);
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
        // A file we cannot read is not an empty queue: the sender says so and nothing is lost.
        assert!(read(dir.path()).is_err());
    }

    #[test]
    fn when_a_message_was_queued_and_tried_survives_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = Store::default();
        s.open(FIRST, msg(Kind::Fault));
        let (key, m) = s.claim(100).into_next();
        s.apply(&key, &m, Outcome::Later, 100);
        write(dir.path(), &s).unwrap();
        let back = read(dir.path()).unwrap();
        let owed = &back.faults[&key].pending[0];
        assert_eq!(owed.queued_at, 0);
        assert_eq!(owed.tried, 100);
        assert_eq!(back.faults[&key].last_try, 100);
        // The two clocks are of their own: a message that was tried keeps the time it was queued.
        let mut twice = Store::default();
        twice.open(FIRST, msg_at(Kind::Fault, 500));
        let (key, m) = twice.claim(600).into_next();
        twice.apply(&key, &m, Outcome::Later, 600);
        write(dir.path(), &twice).unwrap();
        let owed = &read(dir.path()).unwrap().faults[&key].pending[0];
        assert_eq!((owed.queued_at, owed.tried), (500, 600));
    }

    #[test]
    fn a_fault_of_one_key_comes_before_the_reminder_of_another() {
        let mut s = Store::default();
        s.open("aaa.remind", msg(Kind::Fault));
        s.open("zzz.end", msg(Kind::Fault));
        for now in 100..102 {
            let (key, m) = s.claim(now).into_next();
            s.apply(&key, &m, Outcome::Delivered, now);
        }
        // One of the two owes a reminder, the other an end, and a third key owes a fault of its own.
        s.reminders(100 + REMIND_S);
        s.close("zzz.end", msg(Kind::Over));
        s.open("mid.fault", msg(Kind::Fault));
        let mut order: Vec<String> = Vec::new();
        for n in 0..3 {
            let at = 100 + REMIND_S + 1 + n;
            let (key, m) = s.claim(at).into_next();
            order.push(format!("{key}:{}", m.kind.label()));
            s.apply(&key, &m, Outcome::Delivered, at);
        }
        assert_eq!(
            order,
            ["mid.fault:fault", "aaa.remind:reminder", "zzz.end:over"],
            "a fault of one key comes before a reminder or an end of another"
        );
    }

    #[test]
    fn three_keys_that_never_get_an_answer_do_not_hold_up_a_fourth() {
        let mut s = Store::default();
        for key in ["aaa", "bbb", "ccc", FIRST] {
            s.open(key, msg(Kind::Fault));
        }
        let mut order: Vec<String> = Vec::new();
        for n in 0..4 {
            let (key, m) = s.claim(1_000 + n).into_next();
            order.push(key.clone());
            s.apply(&key, &m, Outcome::Later, 1_000 + n);
        }
        assert_eq!(
            order,
            [FIRST, "aaa", "bbb", "ccc"],
            "one call each in the first round"
        );
        for key in ["aaa", "bbb", "ccc", FIRST] {
            assert_eq!(s.faults[key].pending.len(), 1, "{key} kept its place");
            assert_eq!(s.faults[key].attempts, 1, "{key} waits its own ladder");
        }
        // The next round starts with the key tried longest ago: the shop was tried first, so it is
        // asked again first, and no key that keeps failing pushes another one back.
        assert_eq!(s.claim(1_008).into_next().0, FIRST);
        assert_eq!(s.claim(1_009).into_next().0, "aaa");
        assert_eq!(s.claim(1_010).into_next().0, "bbb");
        assert_eq!(s.claim(1_011).into_next().0, "ccc");
    }

    #[test]
    fn an_end_that_was_tried_is_kept_and_the_fault_is_queued_behind_it() {
        let mut s = Store::default();
        s.open(FIRST, msg(Kind::Fault));
        let (key, m) = s.claim(100).into_next();
        s.apply(&key, &m, Outcome::Delivered, 100);
        s.close(FIRST, msg(Kind::Over));
        let (key, over) = s.claim(200).into_next();
        s.apply(&key, &over, Outcome::Later, 200);
        assert_eq!(queued_kinds(&s, FIRST), [Kind::Over]);
        // The same fault starts again while the end is being retried: the end stays, the fault goes
        // behind it, and the route is told of both in the order they were queued.
        s.open(FIRST, msg(Kind::Fault));
        assert_eq!(queued_kinds(&s, FIRST), [Kind::Over, Kind::Fault]);
        let mut went = Vec::new();
        for n in 0..2 {
            let (key, m) = s.claim(1_000 + n).into_next();
            went.push(m.kind);
            s.apply(&key, &m, Outcome::Delivered, 1_000 + n);
        }
        assert_eq!(went, [Kind::Over, Kind::Fault]);
        assert!(s.faults[FIRST].active);
    }

    #[test]
    fn an_end_that_was_tried_and_failed_keeps_the_fault_of_the_next_start() {
        // An end that never reached the route is undone; an end the route refused is not, or the
        // key would stay open there for good.
        let mut s = Store::default();
        s.open(FIRST, msg(Kind::Fault));
        let (key, m) = s.claim(100).into_next();
        s.apply(&key, &m, Outcome::Delivered, 100);
        s.close(FIRST, msg(Kind::Over));
        let (key, over) = s.claim(200).into_next();
        s.apply(&key, &over, Outcome::Fixed, 200);
        s.refuse(FIRST, &msg(Kind::Fault), 200);
        assert_eq!(queued_kinds(&s, FIRST), [Kind::Fault]);
        s.open(FIRST, msg(Kind::Fault));
        assert_eq!(
            queued_kinds(&s, FIRST),
            [Kind::Fault],
            "one fault at a time, the fixed one already there"
        );
    }

    #[test]
    fn a_token_that_was_refused_holds_every_key_for_five_minutes() {
        let mut s = Store::default();
        s.open(FIRST, msg(Kind::Fault));
        let (key, m) = s.claim(100).into_next();
        assert_eq!(key, FIRST);
        s.apply(&key, &m, Outcome::Refused, 100);
        s.note(Some(401));
        assert_eq!(queued_kinds(&s, FIRST), [Kind::Fault], "the message stays");
        assert!(s.refused);
        assert_eq!(s.auth_hold, 100 + AUTH_HOLD_S);
        // Another key queues while the hold stands: the token is wrong for every key, so it waits.
        s.open("disk.main", msg(Kind::Fault));
        assert_eq!(s.claim(100 + AUTH_HOLD_S - 1), Claimed::Waiting);
        let (key, m) = s.claim(100 + AUTH_HOLD_S).into_next();
        assert_eq!(key, "disk.main", "the key tried longest ago goes first");
        s.apply(&key, &m, Outcome::Delivered, 100 + AUTH_HOLD_S);
        s.note(Some(200));
        assert!(
            !s.refused,
            "an answer that shows the token was taken ends the memory"
        );
        assert_eq!(
            queued_kinds(&s, FIRST),
            [Kind::Fault],
            "its message was kept"
        );
    }

    /// Only an answer of the route says anything of the token: a 5xx, a redirect and no answer at
    /// all leave the memory of a 401 as it is.
    #[test]
    fn a_call_that_was_never_answered_keeps_the_memory_of_a_401() {
        let mut s = Store::default();
        s.open(FIRST, msg_at(Kind::Fault, 100));
        let (key, m) = s.claim(200).into_next();
        s.note(Some(401));
        assert!(s.refused);
        // Nothing was answered: the credential cannot be read, there is no address, the line failed,
        // or our own field check kept the message. None of them is the route's answer.
        for out in [
            Outcome::NoToken,
            Outcome::Later,
            Outcome::After(HOUR_S),
            Outcome::Fixed,
            Outcome::Dropped,
        ] {
            let mut quiet = s.clone();
            quiet.apply(&key, &m, out, 300);
            quiet.note(None);
            assert!(quiet.refused, "{out:?} was no answer of the route");
        }
        // A 5xx and a redirect are answers, but neither shows that the route took the token.
        s.note(Some(503));
        s.note(Some(302));
        assert!(s.refused);
        // An answer that shows the route took the token ends the memory.
        for code in [200, 201, 400, 409, 429] {
            s.note(Some(401));
            assert!(s.refused);
            s.note(Some(code));
            assert!(!s.refused, "HTTP {code} shows the token was taken");
        }
    }

    #[test]
    fn a_refused_fault_is_replaced_by_the_fixed_message_and_kept_if_that_fails_too() {
        let mut s = Store::default();
        s.open(FIRST, msg(Kind::Fault));
        let (key, m) = s.claim(100).into_next();
        s.apply(&key, &m, Outcome::Fixed, 100);
        assert!(
            s.faults[&key].pending.is_empty(),
            "what was refused is not queued again"
        );
        let fixed = msg_at(Kind::Fault, 100);
        assert!(!s.refuse(&key, &fixed, 100));
        assert_eq!(queued_kinds(&s, FIRST), [Kind::Fault]);
        let queued = s.claim(100).into_next().1;
        assert_eq!(queued.tried, 100, "it is due at once");
        s.apply(&key, &queued, Outcome::Fixed, 100);
        assert!(s.faults[&key].fixed);
        assert_eq!(s.faults[&key].opened.as_ref(), Some(&fixed));
        // The fixed message itself refused: kept, tried again after an hour, and the run counts.
        assert!(s.refuse(&key, &fixed, 200));
        assert_eq!(s.faults[&key].next_try, 200 + HOUR_S);
        assert_eq!(s.claim(200 + HOUR_S - 1), Claimed::Waiting);
        assert_eq!(s.claim(200 + HOUR_S).into_next().1.kind, Kind::Fault);
    }

    /// The short message a refusal puts in place of a fault keeps the time that fault was queued
    /// at, so the age of an undelivered fault does not start anew at every refusal.
    #[test]
    fn a_short_message_keeps_the_time_of_the_fault_it_replaces() {
        let mut s = Store::default();
        // The fault was queued at 100 and the route refused it at 3_700.
        s.open(FIRST, msg_at(Kind::Fault, 100));
        let (key, m) = s.claim(3_700).into_next();
        s.apply(&key, &m, Outcome::Fixed, 3_700);
        let short = Message {
            queued_at: m.queued_at,
            ..msg(Kind::Fault)
        };
        assert!(!s.refuse(&key, &short, 3_700));
        assert_eq!(
            s.faults[&key].pending[0].queued_at, 100,
            "the fault it replaces was queued at 100"
        );
        // The route refuses the short message too, an hour later: its age is still the fault's.
        let (key, tried) = s.claim(3_700 + HOUR_S).into_next();
        s.apply(&key, &tried, Outcome::Fixed, 3_700 + HOUR_S);
        assert!(s.refuse(&key, &short, 3_700 + HOUR_S));
        assert_eq!(s.faults[&key].pending[0].queued_at, 100);
        assert!(
            s.stale_fault(3_700 + HOUR_S),
            "and it is old enough to be said"
        );
    }

    /// A short message the route refused too is a fact of its own in the file, so a run that makes
    /// no call reads it and still says so; it ends when the route takes the message.
    #[test]
    fn a_short_message_that_was_refused_too_is_owed_at_every_run_until_it_is_taken() {
        let mut s = Store::default();
        s.open(FIRST, msg_at(Kind::Fault, 100));
        let (key, m) = s.claim(200).into_next();
        s.apply(&key, &m, Outcome::Fixed, 200);
        let short = Message {
            queued_at: m.queued_at,
            ..msg(Kind::Fault)
        };
        assert!(!s.refuse(&key, &short, 200));
        assert!(
            !s.owes_refused_short(),
            "one refusal is no fact of every run"
        );
        let (key, tried) = s.claim(200).into_next();
        s.apply(&key, &tried, Outcome::Fixed, 200);
        assert!(
            s.refuse(&key, &short, 200),
            "the short message was refused too"
        );
        assert!(s.owes_refused_short());
        // The fact is in the file, so the next run reads it without making a call.
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &s).unwrap();
        let mut back = read(dir.path()).unwrap();
        assert_eq!(back.claim(201), Claimed::Waiting, "its hour has not passed");
        assert!(back.owes_refused_short(), "and the run still says so");
        // It ends when the route takes the short message.
        let (key, taken) = back.claim(200 + HOUR_S).into_next();
        assert_eq!(taken.kind, Kind::Fault);
        back.apply(&key, &taken, Outcome::Delivered, 200 + HOUR_S);
        assert!(!back.owes_refused_short(), "the route took it");
    }

    /// The fact of a short message the route refused too is in the record, and the record stays
    /// after the queue of the key is empty. The delivery is what ends it, so the fact is looked at
    /// in the record and not only in the queue. A fault said again after that delivery is a fault
    /// of its own: one refusal of it makes the key no fact of every run.
    #[test]
    fn a_refused_short_message_leaves_no_fact_behind_when_the_route_takes_it() {
        let mut s = Store::default();
        s.open(FIRST, msg_at(Kind::Fault, 100));
        let (key, m) = s.claim(200).into_next();
        s.apply(&key, &m, Outcome::Fixed, 200);
        let short = Message {
            queued_at: m.queued_at,
            ..msg(Kind::Fault)
        };
        assert!(!s.refuse(&key, &short, 200));
        let (key, tried) = s.claim(200).into_next();
        s.apply(&key, &tried, Outcome::Fixed, 200);
        assert!(s.refuse(&key, &short, 200));
        assert!(s.owes_refused_short());
        // An hour later the route takes the short message.
        let (key, taken) = s.claim(200 + HOUR_S).into_next();
        s.apply(&key, &taken, Outcome::Delivered, 200 + HOUR_S);
        assert!(!s.faults[&key].refused_fixed, "the route took the message");
        assert!(!s.owes_refused_short());
        // Four hours after that the route is asked about a reminder and has no open key for the
        // fault, so the fault is queued again.
        let later = 200 + HOUR_S + REMIND_S;
        s.reminders(later);
        assert_eq!(queued_kinds(&s, FIRST), [Kind::Reminder]);
        let (key, asked) = s.claim(later).into_next();
        s.apply(&key, &asked, Outcome::Reopen, later);
        assert_eq!(queued_kinds(&s, FIRST), [Kind::Fault]);
        // The route refuses that fault too. This is a first refusal of it, so its short message is
        // due at once and the key is no fact of every run.
        let (key, again) = s.claim(later).into_next();
        s.apply(&key, &again, Outcome::Fixed, later);
        assert!(!s.refuse(&key, &short, later));
        let (_, said) = s.claim(later).into_next();
        assert_eq!(said.tried, later, "it is due at once");
        assert!(!s.owes_refused_short(), "the new fault is not that one");
    }

    /// A fault that begins again on a key is not the fault a short message was about, so that the
    /// key owes a short message the route refused too does not make the new fault a fact of every
    /// run: the fact ends when the new fault is queued.
    #[test]
    fn a_new_fault_of_a_key_ends_the_fact_of_a_short_message_refused_before_it() {
        let mut s = Store::default();
        s.open(FIRST, msg_at(Kind::Fault, 100));
        let (key, m) = s.claim(200).into_next();
        s.apply(&key, &m, Outcome::Fixed, 200);
        let short = Message {
            queued_at: m.queued_at,
            ..msg(Kind::Fault)
        };
        assert!(!s.refuse(&key, &short, 200));
        let (key, tried) = s.claim(200).into_next();
        s.apply(&key, &tried, Outcome::Fixed, 200);
        assert!(s.refuse(&key, &short, 200));
        assert!(s.owes_refused_short());
        // The route has the short message already and drops it, then the fault is over and its end
        // is kept because the route may have it.
        let (key, taken) = s.claim(200 + HOUR_S).into_next();
        s.apply(&key, &taken, Outcome::Dropped, 200 + HOUR_S);
        s.close(FIRST, msg_at(Kind::Over, 200 + HOUR_S));
        let (key, over) = s.claim(200 + HOUR_S).into_next();
        assert_eq!(over.kind, Kind::Over);
        s.apply(&key, &over, Outcome::Later, 200 + HOUR_S);
        // A fault begins again on the key: its end is owed, so the fault goes behind it.
        s.open(FIRST, msg_at(Kind::Fault, 200 + HOUR_S + 1));
        assert_eq!(queued_kinds(&s, FIRST), [Kind::Over, Kind::Fault]);
        assert!(
            !s.faults[&key].refused_fixed,
            "the new fault is not that one"
        );
        assert!(!s.owes_refused_short());
    }

    /// A reminder of a fault that ended while it was on its way is owed no more, whichever of the
    /// four ways a message is given back takes it.
    #[test]
    fn a_reminder_of_a_fault_that_ended_is_not_put_back_by_any_of_the_four() {
        for out in [
            Outcome::Later,
            Outcome::After(HOUR_S),
            Outcome::Refused,
            Outcome::NoToken,
        ] {
            let mut s = Store::default();
            s.open(FIRST, msg_at(Kind::Fault, 100));
            let (key, m) = s.claim(200).into_next();
            s.apply(&key, &m, Outcome::Delivered, 200);
            s.reminders(200 + REMIND_S);
            let (key, reminder) = s.claim(200 + REMIND_S).into_next();
            assert_eq!(reminder.kind, Kind::Reminder);
            s.faults.get_mut(FIRST).unwrap().active = false;
            s.apply(&key, &reminder, out, 300);
            assert!(
                !s.faults.contains_key(FIRST),
                "{out:?} did not put the reminder back"
            );
        }
        // The same claim found by a sender that died is not put back either, and the record then
        // goes away.
        let mut s = Store::default();
        s.open(FIRST, msg_at(Kind::Fault, 100));
        let (key, m) = s.claim(200).into_next();
        s.apply(&key, &m, Outcome::Delivered, 200);
        s.reminders(200 + REMIND_S);
        let reminder = s.claim(200 + REMIND_S).into_next().1;
        assert_eq!(reminder.kind, Kind::Reminder);
        s.faults.get_mut(FIRST).unwrap().active = false;
        s.recover();
        assert!(
            !s.faults.contains_key(FIRST),
            "the claim was given back nowhere"
        );
    }

    /// Another sender holding the lock is a quiet exit; a lock file that cannot be opened or
    /// locked is a failure of the state directory, and the two are not the same thing.
    #[test]
    fn a_lock_held_by_another_sender_and_a_lock_that_cannot_be_taken_are_not_the_same() {
        let dir = tempfile::tempdir().unwrap();
        // The lock is taken and held: `Lock::open` makes the file and does not lock it.
        let Ok(held) = Lock::take(dir.path(), SENDER_LOCK_FILE) else {
            panic!("the lock of an idle directory cannot be taken");
        };
        assert!(matches!(
            Lock::take(dir.path(), SENDER_LOCK_FILE),
            Err(LockError::Busy)
        ));
        drop(held);
        assert!(Lock::take(dir.path(), SENDER_LOCK_FILE).is_ok());
        // A file where the lock file should be: it cannot be opened at all.
        let not_a_dir = dir.path().join("a-file");
        std::fs::write(&not_a_dir, b"").unwrap();
        assert!(matches!(
            Lock::take(&not_a_dir, SENDER_LOCK_FILE),
            Err(LockError::Broken(_))
        ));
    }

    #[test]
    fn a_fault_that_has_been_waiting_is_said_when_it_is_older_than_allowed() {
        let mut s = Store::default();
        s.open(FIRST, msg_at(Kind::Fault, 100));
        assert!(!s.stale_fault(100 + STALE_S));
        assert!(s.stale_fault(100 + STALE_S + 1));
        // A reminder and an end are not a fault waiting, whether they are queued or on their way.
        let mut r = Store::default();
        r.open(FIRST, msg_at(Kind::Fault, 100));
        let (key, fault) = r.claim(200).into_next();
        r.apply(&key, &fault, Outcome::Delivered, 200);
        r.reminders(200 + REMIND_S);
        assert!(
            !r.stale_fault(i64::MAX / 2),
            "a queued reminder is not a fault"
        );
        let (key, reminder) = r.claim(200 + REMIND_S).into_next();
        assert_eq!(reminder.kind, Kind::Reminder);
        assert!(
            !r.stale_fault(i64::MAX / 2),
            "a reminder on its way is not a fault"
        );
        r.apply(&key, &reminder, Outcome::Delivered, 200 + REMIND_S);
        r.close(FIRST, msg_at(Kind::Over, 200 + REMIND_S));
        assert!(
            !r.stale_fault(i64::MAX / 2),
            "an end is not a fault waiting"
        );
        // A fault the route was told about is no longer waiting.
        let mut d = Store::default();
        d.open(FIRST, msg_at(Kind::Fault, 100));
        let (key, m) = d.claim(200).into_next();
        d.apply(&key, &m, Outcome::Delivered, 200);
        assert!(!d.stale_fault(i64::MAX / 2));
    }
}
