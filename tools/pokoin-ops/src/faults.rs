//! What the phone alarms say and when they start and end. Six things are worth waking someone
//! for: the shop or CardRails not answering, only one of the two machines running, a disk that has
//! gone read-only or is failing, a stopped part of the shop or of CardRails, and one of the checks
//! themselves not running. Every title and text is a constant of this file: nothing is ever taken
//! from a log, a command's output, a website, a unit description or a setting, and no address,
//! host name or mount path is sent. The two machines are "the main server" and "the web server".
//!
//! `sentinel --role nezopt` and `pi-health` call one function here at the end of their run,
//! after their mail and ping work. Each phase is probes first (outside the state lock, with a
//! budget of its own) and then one change of the shared queue, and a start of the sender when the
//! queue holds a message that was never tried. `crate::alarm` owns that file and the retries;
//! `alarm-send`, the unit `pokoin-alarm-send.service`, is the one that calls the route.

use crate::{alarm, env, pi, secretary};
use anyhow::{anyhow, bail, Context, Result};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The key the queue asks for first: the same one `crate::alarm` puts before the others.
const KEY_SHOP: &str = alarm::FIRST;
const KEY_MARKETPLACE: &str = "marketplace.down";
const KEY_CARDRAILS: &str = "cardrails.down";
const KEY_MACHINES: &str = "machines.single";
const KEY_DISK_MAIN: &str = "disk.main";
const KEY_DISK_WEB: &str = "disk.web";
const KEY_CONTAINERS_SHOP: &str = "containers.shop";
const KEY_CONTAINERS_CARDRAILS: &str = "containers.cardrails";
const KEY_CHECKS_SENTINEL: &str = "checks.sentinel";
const KEY_CHECKS_PI_HEALTH: &str = "checks.pi-health";
const KEY_CHECKS_MAIN_DISK: &str = "checks.main-disk";
const KEY_CHECKS_WEB_DISK: &str = "checks.web-disk";
const KEY_CHECKS_CONTAINERS: &str = "checks.containers";
/// The key of `pokoin-ops alarm-test`, which never enters the queue.
const TEST_KEY: &str = "test.alarm";

/// How old the other program's stamp may get before its check is called dead.
const CHECK_AGE_KEY: &str = "POKOIN_CHECK_MAX_AGE_S";
const CHECK_AGE_S: i64 = 600;
/// How to ask the web server about its disks; unset means that check cannot run.
const PI_SSH_KEY: &str = "POKOIN_PI_SSH";
/// The same setting and the same default as `scripts/pokoin-uptime-mail.sh`.
const HEALTH_URL_KEY: &str = "POKOIN_UPTIME_HEALTH_URL";
const HEALTH_URL_DEFAULT: &str = "https://api.pokoin.com/healthz";

/// The health endpoint of CardRails, on the same host the app reaches it at.
const CARDRAILS_URL_KEY: &str = "POKOIN_CARDRAILS_HEALTH_URL";
const CARDRAILS_URL_DEFAULT: &str = "https://cardrails-api.pokoin.com/healthz";

const STAMP_SENTINEL: &str = "sentinel.stamp";
const STAMP_PI_HEALTH: &str = "pi-health.stamp";
const MOUNTS_PATH: &str = "/proc/self/mounts";
const UPTIME_PATH: &str = "/proc/uptime";
/// The kernel log of the window the disk faults speak of.
const KLOG_ARGS: [&str; 5] = ["-k", "--since=-15min", "--no-pager", "-o", "cat"];
/// The file systems a real disk is made of: no squashfs, no tmpfs, no vfat boot partition. ZFS is
/// not among them: its mounts name a pool, not a device under `/dev/`.
const DISK_FSTYPES: [&str; 4] = ["ext4", "xfs", "btrfs", "f2fs"];
/// Snap mounts are read-only by design.
const SKIP_MOUNTS: [&str; 2] = ["/snap", "/var/snap"];

/// The shop has to fail this many `pi-health` runs in a row (its timer runs every minute).
const SHOP_BAD_RUNS: u32 = 2;
/// The live browser + API marketplace check has to fail this many `sentinel` runs in a row.
const MARKETPLACE_BAD_RUNS: u32 = 2;
/// CardRails has to fail this many of those runs in a row.
const CARDRAILS_BAD_RUNS: u32 = 3;
/// A check that cannot run is only worth an alarm after this many runs in a row.
const PROBE_RUNS: u32 = 3;
/// A group of containers seen stopped without a break for longer than this is a fault.
const CONTAINER_STOPPED_S: i64 = 300;
/// The shop's health check, and the whole ask of the web server.
const SHOP_LIMIT_S: u64 = 8;
const WEB_LIMIT_S: u64 = 15;
/// CardRails' health check, and the list both container groups come out of.
const CARDRAILS_LIMIT_S: u64 = 6;
const CONTAINER_LIMIT_S: u64 = 4;
const POLL: Duration = Duration::from_millis(20);

/// The containers of each group. One list of the run answers for both groups, so the names are
/// fixed here and not a setting.
const SHOP_CONTAINERS: [&str; 2] = ["pokoin-marketplace-postgres-15t", "pokoin-k3s"];
const CARDRAILS_CONTAINERS: [&str; 2] = ["cardrails-postgres", "cardrails-api"];
const CONTAINER_FORMAT: &str = "{{.Names}}\t{{.State}}";
const CONTAINER_ARGS: [&str; 4] = ["ps", "-a", "--format", CONTAINER_FORMAT];
const CONTAINER_RUNNING: &str = "running";

/// One fault's fixed words: what starts it, and what ends it.
#[derive(Clone, Copy)]
struct Say {
    open: &'static str,
    open_text: &'static str,
    back: &'static str,
    back_text: &'static str,
}

const SAY_SHOP: Say = Say {
    open: "The shop does not answer",
    open_text: "The public health check of the shop failed twice in a row when the main server asked it. \
                The shop may be unreachable for customers while both machines still look healthy. This \
                alarm says nothing about the databases.",
    back: "The shop answers again",
    back_text: "The public health check of the shop is good when the main server asks it.",
};

const SAY_MARKETPLACE: Say = Say {
    open: "The marketplace failed to load",
    open_text: "The live browser and API check of the marketplace failed twice in a row when                 the main server ran it. Customers may be seeing a broken or crashed page even                 if the health endpoint still answers. Look at the latest deploy and browser errors.",
    back: "The marketplace loads again",
    back_text: "The live browser and API check of the marketplace is good when the main server runs it.",
};

const SAY_CARDRAILS: Say = Say {
    open: "CardRails does not answer",
    open_text:
        "The public health check of CardRails failed three times in a row when the main server \
                asked it. CardRails may be unreachable for the app while both machines still look \
                healthy. This alarm says nothing about the databases.",
    back: "CardRails answers again",
    back_text: "The public health check of CardRails is good when the main server asks it.",
};

const SAY_MACHINES: Say = Say {
    open: "Only one machine is up",
    open_text: "The web server no longer answers the main server, so only one of the two machines is \
                running. The shop may still be served by the other one, but there is no standby behind \
                it now. Look at the web server: power first, then its network.",
    back: "Both machines are up again",
    back_text: "The web server answers the main server again.",
};

const SAY_DISK_MAIN: Say = Say {
    open: "Read-only or failing disk on the main server",
    open_text: "The main server has a real disk mounted read-only, or its kernel log of the last 15 \
                minutes names a disk I/O or file-system error. Writes there are failing now: the \
                databases, the backups and anything spooled on that disk are at risk. Do not reboot \
                the machine before you have looked at that log.",
    back: "No new disk errors for 15 minutes",
    back_text: "No new disk or file-system error was logged on the main server in the last 15 minutes. \
                Nothing here says a disk is repaired: the machine may still be running on a damaged \
                one, and what made that log is still there to be looked at.",
};

const SAY_DISK_WEB: Say = Say {
    open: "Read-only or failing disk on the web server",
    open_text: "The main server asked the web server about its disks and found a read-only mount or a \
                disk error in its kernel log of the last 15 minutes. The database replica and the \
                spooled write-ahead log live on that machine, so a backup or a failover could fail there.",
    back: "No new disk errors for 15 minutes",
    back_text: "The web server logged no new disk or file-system error in the last 15 minutes, which is \
                what it was asked about. Nothing here says a disk is repaired: the machine may still be \
                running on a damaged one, and what made that log is still there to be looked at.",
};

const SAY_CONTAINERS_SHOP: Say = Say {
    open: "A part of the shop is stopped",
    open_text: "The shop runs on two containers: the writer database and the overflow node. One of them \
                has been stopped on the main server, or is not there at all, for more than five minutes, \
                so the shop may still answer while it cannot be written to. Look at what stopped there \
                first, then at the disk of that machine.",
    back: "All parts of the shop run again",
    back_text: "Both containers the shop runs on are up again on the main server.",
};

const SAY_CONTAINERS_CARDRAILS: Say = Say {
    open: "A part of CardRails is stopped",
    open_text: "CardRails runs on two containers: its database and its service. One of them has been \
                stopped on the main server, or is not there at all, for more than five minutes, so \
                CardRails may be unreachable while the shop still answers. Look at what stopped there \
                first, then at the disk of that machine.",
    back: "All parts of CardRails run again",
    back_text: "Both containers CardRails runs on are up again on the main server.",
};

/// The end of a disk fault that was a disk mounted read-only, and is mounted read-write again. The
/// fault's own words start it; an alarm never promises that a disk was fixed.
const SAY_RO_MAIN: Say = Say {
    back: "The disk is writable again",
    back_text: "The disk of the main server that was mounted read-only is mounted read-write again, and \
                its kernel log of the last 15 minutes names no disk or file-system error. Nothing here \
                says the disk is repaired: what made it read-only still has to be looked at.",
    ..SAY_DISK_MAIN
};

const SAY_RO_WEB: Say = Say {
    back: "The disk is writable again",
    back_text: "The disk of the web server that was mounted read-only is mounted read-write again, and \
                its kernel log of the last 15 minutes names no disk or file-system error. Nothing here \
                says the disk is repaired: what made it read-only still has to be looked at.",
    ..SAY_DISK_WEB
};

const SAY_CHECKS_SENTINEL: Say = Say {
    open: "The sentinel is not running",
    open_text: "The sentinel of the main server has not finished a check run within the allowed age, so \
                nothing is watching the writer, the replication, the disks or the backups. Its timer \
                produced no result: run the sentinel once by hand and find out why the timer stopped.",
    back: "The sentinel runs again",
    back_text: "The sentinel of the main server finished a check run within the allowed age again.",
};

const SAY_CHECKS_PI_HEALTH: Say = Say {
    open: "The web server probe is not running",
    open_text: "The program on the main server that watches the reachability of the web server has not \
                finished a run within the allowed age, so an outage of that machine would go unnoticed. \
                Its timer produced no result: run it once by hand and find out why the timer stopped.",
    back: "The web server probe runs again",
    back_text: "The program that watches the web server finished a run within the allowed age again.",
};

const SAY_CHECKS_MAIN_DISK: Say = Say {
    open: "The main server disk check cannot run",
    open_text: "The disk check of the main server cannot read what it needs: its mount table, or its \
                kernel log. Until it works again, a read-only or failing disk on that machine can go \
                unnoticed. Reading the kernel log needs permission for the journal.",
    back: "The main server disk check runs again",
    back_text: "The disk check of the main server can read its mount table and its kernel log again.",
};

const SAY_CHECKS_WEB_DISK: Say = Say {
    open: "The web server disk check cannot run",
    open_text: "The main server cannot ask the web server about its disks: the way to ask it is not \
                configured, or the question did not answer in time. Until it works again, a read-only \
                or failing disk on the web server can go unnoticed.",
    back: "The web server disk check runs again",
    back_text: "The main server can ask the web server about its disks again.",
};

const SAY_CHECKS_CONTAINERS: Say = Say {
    open: "The container check cannot run",
    open_text: "The check that lists the containers of the shop and of CardRails cannot read that list on \
                the main server: the command is missing, answered with an error or never answered. Until \
                it works again, a stopped container on that machine can go unnoticed.",
    back: "The container check runs again",
    back_text: "The check that lists the containers can read that list on the main server again.",
};

const TEST_TITLE: &str = "Test alarm from the operations checks";
const TEST_TEXT: &str =
    "This is the fixed text of the alarm test command. It says nothing about a real \
                         fault: it only shows that the route, the token and the queue work.";

/// The short message that takes the place of a fault the route answered with a 400, or that our own
/// field check would not let out. From then on the key owes this one, and the opening message of
/// the key becomes it too.
const REFUSED_TITLE: &str = "A fault was reported";
const REFUSED_TEXT: &str = "The operations checks found a fault and its full message was refused. \
                           Look at the main server.";

/// How a check starts the sender after it wrote the queue: it does not wait for the run, and one
/// log line is all that happens when the start fails.
const SENDER_ARGS: [&str; 4] = ["--user", "--no-block", "start", alarm::UNIT];
/// How long a check may spend on that start, and never more than its own budget has left.
const SENDER_START_S: u64 = 5;

/// What a disk probe could learn. `Unknown` is a probe that could not run: never good news.
/// `ReadOnly` and `Damaged` start the same fault; which of them it was decides what ends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Disk {
    Healthy,
    Damaged,
    ReadOnly,
    Unknown,
}

/// What the container list of one `pi-health` run could say. `NotAsked` and `Unreadable` are kept
/// apart because only one of them is a bad run of the check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Listed {
    /// The list was not asked for: the run had no time left for it. Nothing about containers
    /// changes, not the counts and not the times.
    NotAsked,
    /// It could not be read: the command is missing, answered with an error or never answered.
    Unreadable,
    /// It came in, with whether every container of each group runs.
    Groups { shop: bool, cardrails: bool },
}

/// What a disk probe last saw, kept in the shared state for the words of the fault's end.
const CAUSE_MOUNT: u8 = 1;
const CAUSE_LOG: u8 = 2;

/// The markers of the web server's answer. A kernel log that could not be read makes the whole
/// answer unusable, even when its mount table came through.
const MOUNT_MARK: &str = "pokoin-ops-mounts";
const KLOG_MARK: &str = "pokoin-ops-klog";
const KLOG_NONE: &str = "pokoin-ops-klog-no";
/// The one command the web server is asked to run: two reads, no argument from anywhere else,
/// nothing written and no privilege asked for. A journal this user may not read answers with
/// success and nothing at all, so an empty log is named as no answer too.
const WEB_PROBE: &str = "echo pokoin-ops-mounts; cat /proc/self/mounts; echo pokoin-ops-klog; \
                        journalctl -k --since=-15min --no-pager -o cat || echo pokoin-ops-klog-no; \
                        test -n \"$(journalctl -k -n1 -o cat)\" || echo pokoin-ops-klog-no";

fn message(say: &Say, kind: alarm::Kind, now: i64) -> alarm::Message {
    let (title, text) = if kind == alarm::Kind::Over {
        (say.back, say.back_text)
    } else {
        (say.open, say.open_text)
    };
    alarm::Message::new(kind, title, text, now)
}

/// The short message a refused fault is replaced by. The sender queues it with the time the fault
/// it replaces was queued at, so the age of an undelivered fault does not start anew.
fn refused(now: i64) -> alarm::Message {
    alarm::Message::new(alarm::Kind::Fault, REFUSED_TITLE, REFUSED_TEXT, now)
}

/// Start a fault once, end it once. `may_open` holds a start (the grace after a boot), never an
/// end; a fault that was never opened has nothing to say either way.
fn set(s: &mut alarm::Store, key: &str, active: bool, say: &Say, may_open: bool, now: i64) {
    match (active, may_open) {
        (true, true) => s.open(key, message(say, alarm::Kind::Fault, now)),
        (true, false) => {}
        (false, _) => s.close(key, message(say, alarm::Kind::Over, now)),
    }
}

/// A damaged disk starts the fault, a healthy one ends it, and a probe that could not run
/// changes nothing: `checks.*` is the fault for that. Which words end it is decided by what the
/// probe last saw, kept in the state because the end usually comes in another run.
fn disk(s: &mut alarm::Store, key: &str, state: Disk, say: &Say, writable: &Say, now: i64) {
    let mut c = s.counters.get(key).copied().unwrap_or_default();
    match state {
        Disk::Healthy => {
            let back = if c.cause == CAUSE_MOUNT {
                writable
            } else {
                say
            };
            set(s, key, false, back, true, now);
        }
        Disk::ReadOnly => {
            c.cause = CAUSE_MOUNT;
            s.counters.insert(key.to_string(), c);
            set(s, key, true, say, true, now);
        }
        Disk::Damaged => {
            c.cause = CAUSE_LOG;
            s.counters.insert(key.to_string(), c);
            set(s, key, true, say, true, now);
        }
        Disk::Unknown => {}
    }
}

/// The streak of one detector, and the fault its streak is worth.
fn streak(
    s: &mut alarm::Store,
    key: &str,
    seen: bool,
    after: u32,
    say: &Say,
    may_open: bool,
    now: i64,
) {
    let mut c = s.counters.get(key).copied().unwrap_or_default();
    c.streak = if seen { c.streak + 1 } else { 0 };
    s.counters.insert(key.to_string(), c);
    set(s, key, c.streak >= after, say, may_open, now);
}

/// The other program's stamp: a fault once it is older than the allowed age. A stamp that is
/// missing is counted from the first run that found it missing, not from the last one that
/// wrote it.
fn stale_stamp(
    s: &mut alarm::Store,
    key: &str,
    stamp: Option<i64>,
    age: i64,
    now: i64,
    say: &Say,
    may_open: bool,
) {
    let mut c = s.counters.get(key).copied().unwrap_or_default();
    let stale = match stamp {
        Some(at) => {
            c.since = 0;
            now - at > age
        }
        None => {
            if c.since == 0 {
                c.since = now;
            }
            now - c.since > age
        }
    };
    s.counters.insert(key.to_string(), c);
    set(s, key, stale, say, may_open, now);
}

/// A group of containers not all running, seen without a break for longer than the wait, is its own
/// fault. The time it was first seen stopped is kept in `Counter::since`, as a missing stamp keeps
/// its own; a group that runs again ends the fault and forgets that time.
fn stopped_group(
    s: &mut alarm::Store,
    key: &str,
    running: bool,
    wait: i64,
    say: &Say,
    may_open: bool,
    now: i64,
) {
    let mut c = s.counters.get(key).copied().unwrap_or_default();
    let down = if running {
        c.since = 0;
        false
    } else {
        if c.since == 0 {
            c.since = now;
        }
        now - c.since > wait
    };
    s.counters.insert(key.to_string(), c);
    set(s, key, down, say, may_open, now);
}

/// A read-only real disk mount in a mount table: a device under `/dev/`, in a file system that
/// a failure can remount read-only, and no squashfs, loop device or snap mount. An
/// `emergency_ro` option counts as read-only.
fn read_only_mounts(table: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in table.lines() {
        let c: Vec<&str> = line.split_whitespace().collect();
        if c.len() < 4 {
            continue;
        }
        let (dev, mount, fstype, opts) = (c[0], c[1].replace("\\040", " "), c[2], c[3]);
        if !dev.starts_with("/dev/")
            || dev.starts_with("/dev/loop")
            || !DISK_FSTYPES.contains(&fstype)
        {
            continue;
        }
        if SKIP_MOUNTS.iter().any(|skip| under(&mount, skip)) {
            continue;
        }
        if opts.split(',').any(|o| o == "ro" || o == "emergency_ro") {
            out.push(mount);
        }
    }
    out
}

/// `mount` is `dir` itself or something below it: `/snapshot` is not under `/snap`.
fn under(mount: &str, dir: &str) -> bool {
    mount == dir
        || mount
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// A kernel log that names a disk or a file-system error. The kernel's own case is not ours, so
/// every needle is matched lower-cased. A timeout is only a disk when the line names an nvme
/// device: a service that gives up on a socket says nothing about a disk.
fn klog_damage(log: &str) -> bool {
    const NEEDLES: [&str; 4] = [
        "i/o error",
        "ext4-fs error",
        "remounting filesystem read-only",
        "critical medium error",
    ];
    log.lines().any(|line| {
        let low = line.to_lowercase();
        NEEDLES.iter().any(|n| low.contains(n))
            || (low.contains("nvme") && low.contains("timeout"))
            || (low.contains("xfs") && (low.contains("corruption") || low.contains("shut down")))
    })
}

/// Both parts of the web server's answer, or no answer at all.
fn web_answer(text: &str) -> Disk {
    let mut parts = [String::new(), String::new()];
    let mut section: Option<usize> = None;
    for line in text.lines() {
        match line.trim() {
            MOUNT_MARK => section = Some(0),
            KLOG_NONE => return Disk::Unknown,
            KLOG_MARK => section = Some(1),
            other => {
                if let Some(part) = section {
                    parts[part].push_str(other);
                    parts[part].push('\n');
                }
            }
        }
    }
    if section != Some(1) {
        return Disk::Unknown;
    }
    disk_state(&parts[0], &parts[1])
}

fn disk_state(mounts: &str, klog: &str) -> Disk {
    if !read_only_mounts(mounts).is_empty() {
        Disk::ReadOnly
    } else if klog_damage(klog) {
        Disk::Damaged
    } else {
        Disk::Healthy
    }
}

/// The seconds since boot in the text of `/proc/uptime`; nothing at all for a text that does not
/// hold a number.
fn uptime_of(text: Option<&str>) -> Option<f64> {
    text?.split_whitespace().next()?.parse().ok()
}

/// Right after a boot the other program has not had its timer yet, so no `checks.` fault starts
/// until the machine has been up for the age of a check. A counter that cannot be read is not a
/// young machine: the checks are not held back by it.
fn may_start(up: Option<f64>, age: i64) -> bool {
    match up {
        Some(seconds) => past_grace(seconds, age),
        None => {
            eprintln!("alarm: {UPTIME_PATH} cannot be read: no grace for the checks");
            true
        }
    }
}

fn past_grace(up_s: f64, age: i64) -> bool {
    up_s >= age as f64
}

fn may_start_checks(age: i64) -> bool {
    let text = std::fs::read_to_string(UPTIME_PATH).ok();
    may_start(uptime_of(text.as_deref()), age)
}

fn write_stamp(name: &str) -> Result<()> {
    let dir = env::state_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("{}", dir.display()))?;
    let at = format!("{}\n", chrono::Utc::now().timestamp());
    alarm::write_atomic(&dir.join(name), at.as_bytes())
}

fn read_stamp(name: &str) -> Option<i64> {
    std::fs::read_to_string(env::state_dir().join(name))
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// One child run with a hard total limit, for a command that crosses the network or may never
/// answer. Its pipes are drained while it runs, so a long answer cannot fill them and hang the
/// child; at the limit the child is killed and there is no answer at all.
/// Like [`capped`], but starts the child in its own process group (`process_group(0)`) so a
/// timeout kills the entire subtree (e.g. Node + headless Chrome) with zero orphaned processes.
pub(crate) fn capped_pg(program: &str, args: &[&str], limit: Duration) -> Result<String> {
    use std::os::unix::process::CommandExt;
    let mut child = Command::new(program)
        .args(args)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn {program}"))?;
    let pgid = child.id() as libc::pid_t;
    let mut out = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("{program} has no stdout pipe"))?;
    let mut err = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("{program} has no stderr pipe"))?;
    nonblocking(out.as_raw_fd()).context("stdout")?;
    nonblocking(err.as_raw_fd()).context("stderr")?;
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let stop = Instant::now() + limit;
    let status = loop {
        drain(&mut out, &mut stdout)?;
        drain(&mut err, &mut stderr)?;
        match child.try_wait()? {
            Some(done) => break done,
            None if Instant::now() >= stop => {
                if pgid > 0 {
                    unsafe {
                        libc::kill(-pgid, libc::SIGTERM);
                    }
                    std::thread::sleep(Duration::from_millis(200));
                    unsafe {
                        libc::kill(-pgid, libc::SIGKILL);
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
                bail!("{program} did not answer within {} s", limit.as_secs());
            }
            None => std::thread::sleep(POLL),
        }
    };
    drain(&mut out, &mut stdout)?;
    drain(&mut err, &mut stderr)?;
    if !status.success() {
        let tail = String::from_utf8_lossy(&stderr);
        bail!(
            "{program} exited {status}: {}",
            secretary::clip(tail.trim(), 200)
        );
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

fn capped(program: &str, args: &[&str], limit: Duration) -> Result<String> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("spawn {program}"))?;
    let mut out = child
        .stdout
        .take()
        .ok_or_else(|| anyhow!("{program} has no stdout pipe"))?;
    let mut err = child
        .stderr
        .take()
        .ok_or_else(|| anyhow!("{program} has no stderr pipe"))?;
    nonblocking(out.as_raw_fd()).context("stdout")?;
    nonblocking(err.as_raw_fd()).context("stderr")?;
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let stop = Instant::now() + limit;
    let status = loop {
        drain(&mut out, &mut stdout)?;
        drain(&mut err, &mut stderr)?;
        match child.try_wait()? {
            Some(done) => break done,
            None if Instant::now() >= stop => {
                let _ = child.kill();
                let _ = child.wait();
                bail!("{program} did not answer within {} s", limit.as_secs());
            }
            None => std::thread::sleep(POLL),
        }
    };
    drain(&mut out, &mut stdout)?;
    drain(&mut err, &mut stderr)?;
    if !status.success() {
        let tail = String::from_utf8_lossy(&stderr);
        bail!(
            "{program} exited {status}: {}",
            secretary::clip(tail.trim(), 200)
        );
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

fn nonblocking(fd: std::os::fd::RawFd) -> Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

/// What a non-blocking pipe has to give right now.
fn drain<R: Read>(pipe: &mut R, into: &mut Vec<u8>) -> Result<()> {
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => into.extend_from_slice(&buf[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                ) =>
            {
                return Ok(())
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// A probe of the run is only started while the run still has all of the time its own limit asks
/// for. Being out of time is not a bad answer: it changes no count and no time.
fn can_ask(dl: &alarm::Deadline, key: &str, limit: u64) -> bool {
    if dl.left() >= Duration::from_secs(limit) {
        return true;
    }
    eprintln!("alarm: {key}: out of time for its {limit} s");
    false
}

/// The shop's public health check: HTTP 2xx with `ok` true, and nothing less is good.
fn shop_answers() -> bool {
    let url = env::get_or(HEALTH_URL_KEY, HEALTH_URL_DEFAULT);
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(SHOP_LIMIT_S))
        .build();
    match agent.get(&url).call() {
        Ok(resp) => {
            let code = resp.status();
            // A body that is not JSON, or that does not answer the check, is not good news.
            let body = resp.into_json::<serde_json::Value>().ok();
            let ok = body
                .as_ref()
                .and_then(|v| v.get("ok").and_then(serde_json::Value::as_bool));
            matches!(code, 200..=299) && ok == Some(true)
        }
        Err(ureq::Error::Status(code, _)) => {
            eprintln!("alarm: {KEY_SHOP}: HTTP {code}");
            false
        }
        Err(err) => {
            eprintln!("alarm: {KEY_SHOP}: {err}");
            false
        }
    }
}

/// The CardRails health check: exactly HTTP 200, and the body says nothing. A redirect is neither
/// followed nor good, and no other code is either.
fn cardrails_answers() -> bool {
    let url = env::get_or(CARDRAILS_URL_KEY, CARDRAILS_URL_DEFAULT);
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(CARDRAILS_LIMIT_S))
        .redirects(0)
        .build();
    match agent.get(&url).call() {
        Ok(resp) => {
            let code = resp.status();
            if code != 200 {
                eprintln!("alarm: {KEY_CARDRAILS}: HTTP {code}");
            }
            code == 200
        }
        Err(ureq::Error::Status(code, _)) => {
            eprintln!("alarm: {KEY_CARDRAILS}: HTTP {code}");
            false
        }
        Err(err) => {
            eprintln!("alarm: {KEY_CARDRAILS}: {err}");
            false
        }
    }
}

/// Whether every name of one group stands in the list with the state `running`. A name that is not
/// in the list at all is not running: a container that is gone is as stopped as one that is down.
fn all_running(list: &str, names: &[&str]) -> bool {
    names.iter().all(|name| {
        list.lines().any(|row| {
            let mut fields = row.split('\t');
            fields.next() == Some(*name) && fields.next() == Some(CONTAINER_RUNNING)
        })
    })
}

/// Both groups come out of the one list the run reads, so one ask answers for the two faults and
/// for the check of the command itself.
fn read_containers(dl: &alarm::Deadline) -> Listed {
    if !can_ask(dl, KEY_CHECKS_CONTAINERS, CONTAINER_LIMIT_S) {
        return Listed::NotAsked;
    }
    match capped(
        "docker",
        &CONTAINER_ARGS,
        Duration::from_secs(CONTAINER_LIMIT_S),
    ) {
        Ok(list) => Listed::Groups {
            shop: all_running(&list, &SHOP_CONTAINERS),
            cardrails: all_running(&list, &CARDRAILS_CONTAINERS),
        },
        Err(err) => {
            eprintln!(
                "alarm: {KEY_CHECKS_CONTAINERS}: {}",
                secretary::clip(&format!("{err:#}"), 200)
            );
            Listed::Unreadable
        }
    }
}

fn main_disk(dl: &alarm::Deadline) -> Disk {
    let Ok(mounts) = std::fs::read_to_string(MOUNTS_PATH) else {
        eprintln!("alarm: {KEY_DISK_MAIN}: {MOUNTS_PATH} cannot be read");
        return Disk::Unknown;
    };
    if dl.expired() {
        eprintln!("alarm: {KEY_DISK_MAIN}: out of time for the kernel log");
        return Disk::Unknown;
    }
    // The same capped run as the ask of the web server: a command that does not answer within
    // what the alarm part of this run has left is killed, and is no answer at all.
    match capped("journalctl", &KLOG_ARGS, dl.left()) {
        Ok(klog) => disk_state(&mounts, &klog),
        Err(err) => {
            // A mount table that can be read while the kernel log cannot is not a clean answer.
            eprintln!(
                "alarm: {KEY_DISK_MAIN}: kernel log: {}",
                secretary::clip(&format!("{err:#}"), 200)
            );
            Disk::Unknown
        }
    }
}

/// The web server as it may be asked about: a plain name, because the value goes to `ssh` as one
/// argument of its own. A leading `-` would become an option, and white space several arguments.
/// Nothing at all when there is no way to ask.
fn ssh_target() -> Option<String> {
    let Some(dest) = env::get(PI_SSH_KEY) else {
        eprintln!("alarm: {KEY_CHECKS_WEB_DISK}: {PI_SSH_KEY} is not set");
        return None;
    };
    if dest.starts_with('-') || dest.chars().any(|c| c.is_whitespace() || c.is_control()) {
        eprintln!("alarm: {KEY_CHECKS_WEB_DISK}: {PI_SSH_KEY} is not a plain host name");
        return None;
    }
    Some(dest)
}

fn web_disk(dl: &alarm::Deadline) -> Disk {
    let Some(dest) = ssh_target() else {
        return Disk::Unknown;
    };
    if dl.expired() {
        eprintln!("alarm: {KEY_CHECKS_WEB_DISK}: out of time to ask");
        return Disk::Unknown;
    }
    let args = [
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=5",
        dest.as_str(),
        WEB_PROBE,
    ];
    match capped(
        "ssh",
        &args,
        Duration::from_secs(WEB_LIMIT_S).min(dl.left()),
    ) {
        Ok(text) => web_answer(&text),
        Err(err) => {
            eprintln!("alarm: {KEY_CHECKS_WEB_DISK}: {err:#}");
            Disk::Unknown
        }
    }
}

/// What one `sentinel --role nezopt` run could see.
struct Seen {
    main: Disk,
    /// `None` = the web server was not asked, so nothing about it may change.
    web: Option<Disk>,
    /// `None` = live marketplace browser probe not configured or errored.
    marketplace: Option<bool>,
    peer_stamp: Option<i64>,
    age: i64,
    may_open: bool,
}

/// What one `pi-health` run could see.
struct Watched {
    /// `None` = the shop was not asked.
    shop: Option<bool>,
    /// `None` = CardRails was not asked.
    cardrails: Option<bool>,
    /// The one list of the run, which answers for both container groups and for its own check.
    containers: Listed,
    web_down: bool,
    /// A declared maintenance window holds the alarms an outage would cause.
    held: bool,
    peer_stamp: Option<i64>,
    age: i64,
    may_open: bool,
}

/// The web server is only asked when it is meant to be reachable: while it is down, or while a
/// declared window holds it, its disk state does not change.
fn ask_web(now: i64) -> bool {
    let state = pi::load();
    state.link != pi::Link::Down && state.maintenance_until <= now
}

fn probe_sentinel(dl: &alarm::Deadline, now: i64, marketplace: Option<bool>) -> Seen {
    let age = env::get_num(CHECK_AGE_KEY, CHECK_AGE_S);
    Seen {
        main: main_disk(dl),
        web: ask_web(now).then(|| web_disk(dl)),
        marketplace,
        peer_stamp: read_stamp(STAMP_PI_HEALTH),
        age,
        may_open: may_start_checks(age),
    }
}

fn probe_pi_health(dl: &alarm::Deadline, now: i64) -> Watched {
    let age = env::get_num(CHECK_AGE_KEY, CHECK_AGE_S);
    let state = pi::load();
    // The probes share the time of the run and are taken in this order: the shop, the containers,
    // CardRails. One that can no longer get its full limit is left out rather than cut short.
    let shop = (!dl.expired()).then(shop_answers);
    let containers = read_containers(dl);
    let cardrails = can_ask(dl, KEY_CARDRAILS, CARDRAILS_LIMIT_S).then(cardrails_answers);
    Watched {
        shop,
        cardrails,
        containers,
        web_down: state.link == pi::Link::Down,
        held: state.maintenance_until > now,
        peer_stamp: read_stamp(STAMP_SENTINEL),
        age,
        may_open: may_start_checks(age),
    }
}

/// The alarms of the main server, from what its run just saw. Pure, so a test can hand it a time.
fn apply_sentinel(s: &mut alarm::Store, seen: &Seen, now: i64) {
    disk(
        s,
        KEY_DISK_MAIN,
        seen.main,
        &SAY_DISK_MAIN,
        &SAY_RO_MAIN,
        now,
    );
    if let Some(web) = seen.web {
        disk(s, KEY_DISK_WEB, web, &SAY_DISK_WEB, &SAY_RO_WEB, now);
        streak(
            s,
            KEY_CHECKS_WEB_DISK,
            web == Disk::Unknown,
            PROBE_RUNS,
            &SAY_CHECKS_WEB_DISK,
            seen.may_open,
            now,
        );
    }
    streak(
        s,
        KEY_CHECKS_MAIN_DISK,
        seen.main == Disk::Unknown,
        PROBE_RUNS,
        &SAY_CHECKS_MAIN_DISK,
        seen.may_open,
        now,
    );
    if let Some(ok) = seen.marketplace {
        streak(
            s,
            KEY_MARKETPLACE,
            !ok,
            MARKETPLACE_BAD_RUNS,
            &SAY_MARKETPLACE,
            true,
            now,
        );
    }
    stale_stamp(
        s,
        KEY_CHECKS_PI_HEALTH,
        seen.peer_stamp,
        seen.age,
        now,
        &SAY_CHECKS_PI_HEALTH,
        seen.may_open,
    );
}

/// The alarms of the shop, of CardRails, of the containers and of the two machines, from what
/// `pi-health` just saw.
fn apply_pi_health(s: &mut alarm::Store, seen: &Watched, now: i64) {
    if let Some(ok) = seen.shop {
        streak(s, KEY_SHOP, !ok, SHOP_BAD_RUNS, &SAY_SHOP, true, now);
    }
    if let Some(ok) = seen.cardrails {
        streak(
            s,
            KEY_CARDRAILS,
            !ok,
            CARDRAILS_BAD_RUNS,
            &SAY_CARDRAILS,
            seen.may_open,
            now,
        );
    }
    match seen.containers {
        Listed::NotAsked => {}
        Listed::Unreadable => streak(
            s,
            KEY_CHECKS_CONTAINERS,
            true,
            PROBE_RUNS,
            &SAY_CHECKS_CONTAINERS,
            seen.may_open,
            now,
        ),
        Listed::Groups { shop, cardrails } => {
            stopped_group(
                s,
                KEY_CONTAINERS_SHOP,
                shop,
                CONTAINER_STOPPED_S,
                &SAY_CONTAINERS_SHOP,
                seen.may_open,
                now,
            );
            stopped_group(
                s,
                KEY_CONTAINERS_CARDRAILS,
                cardrails,
                CONTAINER_STOPPED_S,
                &SAY_CONTAINERS_CARDRAILS,
                seen.may_open,
                now,
            );
            streak(
                s,
                KEY_CHECKS_CONTAINERS,
                false,
                PROBE_RUNS,
                &SAY_CHECKS_CONTAINERS,
                seen.may_open,
                now,
            );
        }
    }
    if !seen.held {
        set(s, KEY_MACHINES, seen.web_down, &SAY_MACHINES, true, now);
    }
    stale_stamp(
        s,
        KEY_CHECKS_SENTINEL,
        seen.peer_stamp,
        seen.age,
        now,
        &SAY_CHECKS_SENTINEL,
        seen.may_open,
    );
}

/// The alarm phase of `sentinel --role nezopt`. Nothing happens for the `pi` role: it is the
/// main server that owns these faults. With no alarm address the phase does nothing at all: no
/// probe, no ask, no state file, no stamp. A dry run still says what it would see. The phase ends
/// with the queue written: the sender is started and not waited for, so a slow answer of the route
/// holds up no check.
pub fn sentinel_phase(dry_run: bool, marketplace: Option<bool>) {
    let dl = alarm::Deadline::start();
    let now = chrono::Utc::now().timestamp();
    let shown = dry_run || alarm::dry();
    if !shown && alarm::url().is_none() {
        return;
    }
    let seen = probe_sentinel(&dl, now, marketplace);
    if shown {
        let mut s = alarm::snapshot();
        apply_sentinel(&mut s, &seen, now);
        alarm::print_pending(&s);
        return;
    }
    let owed = match alarm::update(&dl, |s, t| {
        apply_sentinel(s, &seen, t);
        s.owes_new()
    }) {
        Ok(owed) => owed,
        Err(err) => {
            eprintln!("alarm: state: {err:#}");
            return;
        }
    };
    if let Err(err) = write_stamp(STAMP_SENTINEL) {
        eprintln!("alarm: stamp: {err:#}");
    }
    if owed {
        start_sender(&dl);
    }
}

/// The alarm phase of `pi-health`. With no alarm address it does nothing at all, as the other
/// phase does, and it ends with the queue written as that one does.
pub fn pi_health_phase() {
    let dl = alarm::Deadline::start();
    let now = chrono::Utc::now().timestamp();
    let shown = alarm::dry();
    if !shown && alarm::url().is_none() {
        return;
    }
    let seen = probe_pi_health(&dl, now);
    if shown {
        let mut s = alarm::snapshot();
        apply_pi_health(&mut s, &seen, now);
        alarm::print_pending(&s);
        return;
    }
    let owed = match alarm::update(&dl, |s, t| {
        apply_pi_health(s, &seen, t);
        s.owes_new()
    }) {
        Ok(owed) => owed,
        Err(err) => {
            eprintln!("alarm: state: {err:#}");
            return;
        }
    };
    if let Err(err) = write_stamp(STAMP_PI_HEALTH) {
        eprintln!("alarm: stamp: {err:#}");
    }
    if owed {
        start_sender(&dl);
    }
}

/// Asks systemd to start the sender and does not wait for it. The message stays in the queue
/// whatever happens here: the next run of either check starts the sender again, and so does the
/// timer of the sender itself.
fn start_sender(dl: &alarm::Deadline) {
    let limit = Duration::from_secs(SENDER_START_S).min(dl.left());
    if limit.is_zero() {
        eprintln!("alarm: out of time to start the sender; the queue keeps the message");
        return;
    }
    if let Err(err) = capped("systemctl", &SENDER_ARGS, limit) {
        eprintln!("alarm: {err:#}");
    }
}

/// `pokoin-ops alarm-send`: the one run that calls the route. All of it is in `crate::alarm::send`;
/// what is here is the short message a refused fault is replaced by.
pub fn alarm_send() {
    alarm::send(refused(chrono::Utc::now().timestamp()));
}

/// `pokoin-ops alarm-test`: one test message, now, outside the queue and the state file. It reads
/// the credential the way the sender does, so by hand it has to run inside a unit that loads it.
pub fn alarm_test() -> Result<()> {
    if alarm::dry() {
        println!("[dry-run alarm] test {TEST_KEY}: {TEST_TITLE} — {TEST_TEXT}");
        return Err(anyhow!(
            "POKOIN_OPS_DRY_RUN is set, so alarm-test sent nothing"
        ));
    }
    // Without the credential there is no call to make: one line names it, and the command fails.
    alarm::token()?;
    // Neither time is used: this message never enters the queue.
    let m = alarm::Message::new(alarm::Kind::Test, TEST_TITLE, TEST_TEXT, 0);
    let dl = alarm::Deadline::sender();
    let (out, _status) = alarm::push(TEST_KEY, &m, &dl);
    match out {
        alarm::Outcome::Delivered => Ok(()),
        other => Err(anyhow!("the alarm route did not take the test ({other:?})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alarm::Kind;

    /// A machine with plenty of free time for its checks, seen by the sentinel.
    fn seen(main: Disk, web: Option<Disk>, stamp: Option<i64>) -> Seen {
        Seen {
            main,
            web,
            marketplace: None,
            peer_stamp: stamp,
            age: i64::MAX,
            may_open: true,
        }
    }

    /// The same for `pi-health`, with both servers answering, every container running and no
    /// window held.
    fn watched(shop: Option<bool>, web_down: bool) -> Watched {
        Watched {
            shop,
            cardrails: Some(true),
            containers: Listed::Groups {
                shop: true,
                cardrails: true,
            },
            web_down,
            held: false,
            peer_stamp: Some(0),
            age: i64::MAX,
            may_open: true,
        }
    }

    /// The same with the container list of the run as it came, or as it did not.
    fn list(state: Listed) -> Watched {
        Watched {
            containers: state,
            ..watched(Some(true), false)
        }
    }

    /// The same with one list that came in and said this about the two groups.
    fn groups(shop: bool, cardrails: bool) -> Watched {
        let state = Listed::Groups { shop, cardrails };
        list(state)
    }

    /// Everything one run took out of the queue and got delivered, oldest key first.
    fn drained(s: &mut alarm::Store, now: i64) -> Vec<(String, Kind)> {
        let mut out = Vec::new();
        while let alarm::Claimed::Next(key, m) = s.claim(now) {
            let kind = m.kind;
            s.apply(&key, &m, alarm::Outcome::Delivered, now);
            out.push((key, kind));
        }
        out
    }

    #[test]
    fn only_a_read_only_real_disk_mount_is_damage() {
        let table = "proc /proc proc rw,nosuid,nodev 0 0\n\
                     /dev/mapper/vg-root / ext4 rw,relatime,errors=remount-ro 0 0\n\
                     /dev/sda2 /data ext4 rw,relatime 0 0\n\
                     /dev/sda1 /boot/efi vfat rw,relatime 0 0\n\
                     /dev/loop7 /snap/firefox/4000 squashfs ro,nodev 0 0\n\
                     overlayfs /var/lib/docker/overlay2/x overlay ro 0 0\n";
        assert!(read_only_mounts(table).is_empty());
        assert_eq!(
            read_only_mounts(&table.replace("/data ext4 rw", "/data ext4 ro,relatime")),
            ["/data"]
        );
        assert_eq!(
            read_only_mounts(&table.replace("/data ext4 rw", "/data ext4 rw,emergency_ro")),
            ["/data"]
        );
        // Squashfs, loop devices and snaps are read-only by design; so is a mount that is not a
        // disk at all. None of them wakes anyone.
        assert!(read_only_mounts("/dev/loop3 /mnt/x ext4 ro 0 0\n").is_empty());
        assert!(read_only_mounts("/dev/sda1 /snap/keep/1 ext4 ro 0 0\n").is_empty());
        assert!(read_only_mounts("/dev/sda1 /var/snap/keep/1 ext4 ro 0 0\n").is_empty());
        assert!(read_only_mounts("/dev/sda1 /mnt/x squashfs ro 0 0\n").is_empty());
        // A ZFS mount names a pool, not a device: it is not one of the file systems of a disk.
        assert!(read_only_mounts("/dev/sda1 /mnt/x zfs ro 0 0\n").is_empty());
        assert!(read_only_mounts("tmpfs /run tmpfs ro 0 0\n").is_empty());
        assert_eq!(
            read_only_mounts("/dev/sda1 /snapshot ext4 ro 0 0\n"),
            ["/snapshot"]
        );
        assert_eq!(
            read_only_mounts("/dev/sda1 /mnt/my\\040disk ext4 ro 0 0\n"),
            ["/mnt/my disk"]
        );
        assert!(read_only_mounts("short line\n/dev/sda1 /x ext4\n").is_empty());
    }

    #[test]
    fn the_kernel_log_words_that_name_a_disk() {
        assert!(klog_damage(
            "blk_update_request: I/O error, dev sda, sector 1234"
        ));
        assert!(klog_damage("Buffer I/O error on dev sdb1, logical block 0"));
        assert!(klog_damage(
            "EXT4-fs error (device dm-0): ext4_find_entry: inode #2"
        ));
        assert!(klog_damage(
            "EXT4-fs (dm-0): Remounting filesystem read-only"
        ));
        assert!(klog_damage(
            "XFS (sdb1): Corruption detected. Unmount and run xfs_repair"
        ));
        assert!(klog_damage(
            "XFS (sdb1): Metadata I/O Error (0x1) detected; filesystem has been shut down"
        ));
        assert!(klog_damage(
            "ata3.00: failed command: READ FPDMA QUEUED, critical medium error, dev sda"
        ));
        // A timeout is a disk only when the line names the device it timed out on.
        assert!(klog_damage("nvme nvme0: I/O 128 QID 1 timeout, aborting"));
        assert!(klog_damage("NVME0(nvme0c0n1): timeout, reset controller"));
        assert!(!klog_damage(
            "systemd-journald[312]: Received client request to flush runtime journal."
        ));
        // XFS alone, or a shutdown alone, is not what the fault is about.
        assert!(!klog_damage(
            "kernel: xfs_repair was never run on /dev/sdb1"
        ));
        assert!(!klog_damage(
            "kernel: the queue of /dev/sda was shut down cleanly"
        ));
        // Neither a stick that is slow, nor a healthy disk line, nor a service that gave up.
        assert!(!klog_damage(
            "usb 3-1: device descriptor read/64, error -110 (timeout)"
        ));
        assert!(!klog_damage("nvme nvme0: allocated 8 queues, 8 per pool"));
        assert!(!klog_damage(
            "podman[904]: timeout waiting for the container to answer"
        ));
        assert!(!klog_damage(""));
    }

    #[test]
    fn the_web_server_answer_needs_both_of_its_parts() {
        let table = "/dev/mapper/vg-root / ext4 rw 0 0\n/dev/sda2 /data ext4 rw 0 0\n";
        let quiet = format!("{MOUNT_MARK}\n{table}{KLOG_MARK}\nkernel is quiet\n");
        assert_eq!(web_answer(&quiet), Disk::Healthy);
        assert_eq!(
            web_answer(&format!(
                "{MOUNT_MARK}\n{table}{KLOG_MARK}\nEXT4-fs error (device sda2)\n"
            )),
            Disk::Damaged
        );
        assert_eq!(
            web_answer(&format!(
                "{MOUNT_MARK}\n/dev/sda2 /data ext4 ro 0 0\n{KLOG_MARK}\n"
            )),
            Disk::ReadOnly
        );
        // The mount table came and the kernel log did not, and an answer that lost a marker.
        assert_eq!(
            web_answer(&format!("{MOUNT_MARK}\n{table}{KLOG_MARK}\n{KLOG_NONE}\n")),
            Disk::Unknown
        );
        assert_eq!(web_answer(&format!("{MOUNT_MARK}\n{table}")), Disk::Unknown);
        assert_eq!(
            web_answer("ssh: Permission denied (publickey)"),
            Disk::Unknown
        );
        assert_eq!(web_answer(""), Disk::Unknown);
    }

    #[test]
    fn a_shop_outage_needs_two_runs_and_ends_at_the_first_good_one() {
        let mut s = alarm::Store::default();
        apply_pi_health(&mut s, &watched(Some(false), false), 1_000);
        assert_eq!(s.queued(), 0, "one failed run is a blip");
        apply_pi_health(&mut s, &watched(Some(false), false), 1_060);
        let (key, m) = s.claim(1_060).into_next();
        assert_eq!((key.as_str(), m.kind), (KEY_SHOP, Kind::Fault));
        s.apply(&key, &m, alarm::Outcome::Delivered, 1_060);
        apply_pi_health(&mut s, &watched(Some(false), false), 1_120);
        assert_eq!(s.queued(), 0, "the outage is not repeated");
        apply_pi_health(&mut s, &watched(Some(true), false), 1_180);
        assert_eq!(drained(&mut s, 1_180), [(KEY_SHOP.to_string(), Kind::Over)]);
        // A run that could not ask the shop leaves the state as it was.
        let mut quiet = alarm::Store::default();
        quiet.open(KEY_SHOP, message(&SAY_SHOP, Kind::Fault, 1_240));
        apply_pi_health(&mut quiet, &watched(None, false), 1_240);
        assert_eq!(quiet.queued(), 1);
        assert!(quiet.faults[KEY_SHOP].active);
    }

    #[test]
    fn a_cardrails_outage_needs_three_runs_and_ends_at_the_first_good_one() {
        let bad = Watched {
            cardrails: Some(false),
            ..watched(Some(true), false)
        };
        let not_asked = Watched {
            cardrails: None,
            ..watched(Some(true), false)
        };
        let mut s = alarm::Store::default();
        for n in 1..=2 {
            apply_pi_health(&mut s, &bad, 1_000 + 60 * n);
            assert_eq!(s.queued(), 0, "run {n} of three is a blip");
        }
        apply_pi_health(&mut s, &bad, 1_180);
        let (key, m) = s.claim(1_180).into_next();
        assert_eq!((key.as_str(), m.kind), (KEY_CARDRAILS, Kind::Fault));
        s.apply(&key, &m, alarm::Outcome::Delivered, 1_180);
        // One good answer says the end, and starts the counting again from nothing.
        apply_pi_health(&mut s, &not_asked, 1_240);
        apply_pi_health(&mut s, &watched(Some(true), false), 1_300);
        assert_eq!(
            drained(&mut s, 1_300),
            [(KEY_CARDRAILS.to_string(), Kind::Over)]
        );
        apply_pi_health(&mut s, &bad, 1_360);
        apply_pi_health(&mut s, &bad, 1_420);
        assert_eq!(
            s.queued(),
            0,
            "two bad runs behind the end are a blip again"
        );
        // A run that could not ask CardRails leaves an open fault as it was.
        let mut quiet = alarm::Store::default();
        quiet.open(KEY_CARDRAILS, message(&SAY_CARDRAILS, Kind::Fault, 1_480));
        apply_pi_health(&mut quiet, &not_asked, 1_480);
        assert_eq!(quiet.queued(), 1);
        assert!(quiet.faults[KEY_CARDRAILS].active);
    }

    #[test]
    fn one_machine_down_is_said_once_and_holds_during_a_window() {
        let mut s = alarm::Store::default();
        apply_pi_health(&mut s, &watched(Some(true), true), 1_000);
        apply_pi_health(&mut s, &watched(Some(true), true), 1_060);
        assert_eq!(s.queued(), 1);
        let (key, m) = s.claim(1_060).into_next();
        assert_eq!((key.as_str(), m.kind), (KEY_MACHINES, Kind::Fault));
        s.apply(&key, &m, alarm::Outcome::Delivered, 1_060);
        apply_pi_health(&mut s, &watched(Some(true), false), 3_000);
        assert_eq!(
            drained(&mut s, 3_000),
            [(KEY_MACHINES.to_string(), Kind::Over)]
        );
        // A declared window holds the alarm an outage would cause, and mutes nothing else.
        let window = Watched {
            held: true,
            ..watched(Some(false), true)
        };
        let mut once = alarm::Store::default();
        for n in 0..SHOP_BAD_RUNS {
            apply_pi_health(&mut once, &window, 5_000 + 60 * i64::from(n));
        }
        assert_eq!(once.queued(), 1, "a window does not mute the shop");
        assert!(!once.faults.contains_key(KEY_MACHINES));
    }

    #[test]
    fn a_disk_is_only_damaged_when_the_probe_said_so() {
        let mut s = alarm::Store::default();
        apply_sentinel(&mut s, &seen(Disk::Damaged, None, Some(0)), 1_000);
        apply_sentinel(&mut s, &seen(Disk::Damaged, None, Some(0)), 1_300);
        assert_eq!(s.faults[KEY_DISK_MAIN].pending.len(), 1);
        assert_eq!(
            s.faults[KEY_DISK_MAIN].opened.as_ref().unwrap().kind,
            Kind::Fault
        );
        // Not asked this run: the web server keeps the state it has.
        assert!(!s.faults.contains_key(KEY_DISK_WEB));
        apply_sentinel(
            &mut s,
            &seen(Disk::Damaged, Some(Disk::Damaged), Some(0)),
            1_600,
        );
        assert_eq!(s.faults[KEY_DISK_WEB].pending.len(), 1);
        apply_sentinel(
            &mut s,
            &seen(Disk::Healthy, Some(Disk::Healthy), Some(0)),
            1_900,
        );
        assert_eq!(
            drained(&mut s, 1_900),
            [
                (KEY_DISK_MAIN.to_string(), Kind::Fault),
                (KEY_DISK_WEB.to_string(), Kind::Fault),
                (KEY_DISK_MAIN.to_string(), Kind::Over),
                (KEY_DISK_WEB.to_string(), Kind::Over),
            ],
            "both say what happened once, in order"
        );
    }

    #[test]
    fn only_a_running_container_in_the_list_counts_as_running() {
        // One list of the run, with any state wanted for the node of the shop.
        let rows = |shop_last: &str| {
            [
                "pokoin-marketplace-postgres-15t\trunning",
                shop_last,
                "cardrails-postgres\trunning",
                "cardrails-api\trunning",
            ]
            .join("\n")
        };
        let four = rows("pokoin-k3s\trunning");
        assert!(all_running(&four, &SHOP_CONTAINERS));
        assert!(all_running(&four, &CARDRAILS_CONTAINERS));
        // Any other state is a stopped container, and only for the group that names it.
        for state in ["restarting", "paused", "exited", "dead", "created"] {
            let one = rows(&format!("pokoin-k3s\t{state}"));
            assert!(
                !all_running(&one, &SHOP_CONTAINERS),
                "{state} is not running"
            );
            assert!(all_running(&one, &CARDRAILS_CONTAINERS));
        }
        // A name that is not in the list at all is as stopped as one that is down.
        assert!(!all_running(
            "cardrails-api\trunning\n",
            &CARDRAILS_CONTAINERS
        ));
        assert!(!all_running("", &SHOP_CONTAINERS));
        // The name has to be the whole first field, and the state the second one.
        assert!(!all_running("pokoin-k3s-2\trunning\n", &SHOP_CONTAINERS));
        assert!(!all_running("pokoin-k3s\tnot running\n", &SHOP_CONTAINERS));
        assert!(!all_running("pokoin-k3s\n", &SHOP_CONTAINERS));
    }

    #[test]
    fn a_stopped_group_of_containers_is_a_fault_after_five_minutes_of_it() {
        let stopped = groups(false, true);
        let mut s = alarm::Store::default();
        for n in 0..=5 {
            apply_pi_health(&mut s, &stopped, 1_000 + 60 * n);
            assert_eq!(s.queued(), 0, "five minutes of it are not past the wait");
        }
        assert_eq!(s.counters[KEY_CONTAINERS_SHOP].since, 1_000);
        apply_pi_health(&mut s, &stopped, 1_301);
        let (key, m) = s.claim(1_301).into_next();
        assert_eq!((key.as_str(), m.kind), (KEY_CONTAINERS_SHOP, Kind::Fault));
        s.apply(&key, &m, alarm::Outcome::Delivered, 1_301);
        assert!(
            !s.faults.contains_key(KEY_CONTAINERS_CARDRAILS),
            "the other group runs, so it says nothing"
        );
        // The group running again ends the fault and forgets the time it was first seen stopped.
        apply_pi_health(&mut s, &groups(true, true), 1_400);
        assert_eq!(
            drained(&mut s, 1_400),
            [(KEY_CONTAINERS_SHOP.to_string(), Kind::Over)]
        );
        let kept = s
            .counters
            .get(KEY_CONTAINERS_SHOP)
            .copied()
            .unwrap_or_default();
        assert_eq!(kept.since, 0, "the end leaves no time behind");
        // Stopped again, it has to be seen stopped for the whole wait once more.
        apply_pi_health(&mut s, &stopped, 1_460);
        assert_eq!(s.counters[KEY_CONTAINERS_SHOP].since, 1_460);
        assert_eq!(s.queued(), 0);
    }

    #[test]
    fn each_group_of_containers_is_a_fault_of_its_own() {
        let keys_of = |shop, cardrails| {
            let mut s = alarm::Store::default();
            for n in 0..=6 {
                apply_pi_health(&mut s, &groups(shop, cardrails), 1_000 + 60 * n);
            }
            let mut keys: Vec<String> = drained(&mut s, 1_360)
                .into_iter()
                .filter(|(_, kind)| *kind == Kind::Fault)
                .map(|(key, _)| key)
                .collect();
            keys.sort();
            keys
        };
        assert_eq!(keys_of(false, true), [KEY_CONTAINERS_SHOP]);
        assert_eq!(keys_of(true, false), [KEY_CONTAINERS_CARDRAILS]);
        assert_eq!(
            keys_of(false, false),
            [KEY_CONTAINERS_CARDRAILS, KEY_CONTAINERS_SHOP],
            "one stopped container of each group is two faults"
        );
    }

    #[test]
    fn an_unreadable_container_list_changes_nothing_about_the_groups() {
        let mut s = alarm::Store::default();
        apply_pi_health(&mut s, &groups(false, true), 1_000);
        for n in 1..=2 {
            apply_pi_health(&mut s, &list(Listed::Unreadable), 1_000 + 600 * n);
            assert_eq!(s.queued(), 0, "run {n} of the check is not a fault yet");
        }
        // The group that was stopped keeps the time it had, and is not called a fault by a run that
        // never saw it.
        assert_eq!(s.counters[KEY_CONTAINERS_SHOP].since, 1_000);
        assert!(!s.faults.contains_key(KEY_CONTAINERS_SHOP));
        apply_pi_health(&mut s, &list(Listed::Unreadable), 2_800);
        let (key, m) = s.claim(2_800).into_next();
        assert_eq!((key.as_str(), m.kind), (KEY_CHECKS_CONTAINERS, Kind::Fault));
        s.apply(&key, &m, alarm::Outcome::Delivered, 2_800);
        // The list coming back ends that fault; the group that was stopped all along is a fault of
        // its own from that run on.
        apply_pi_health(&mut s, &groups(false, true), 2_860);
        let ended: Vec<String> = drained(&mut s, 2_860)
            .into_iter()
            .filter(|(_, kind)| *kind == Kind::Over)
            .map(|(key, _)| key)
            .collect();
        assert_eq!(ended, [KEY_CHECKS_CONTAINERS]);
        assert!(s.faults[KEY_CONTAINERS_SHOP].active);
    }

    #[test]
    fn a_container_probe_that_was_not_asked_changes_no_count_and_no_time() {
        let mut s = alarm::Store::default();
        for n in 0..=5 {
            apply_pi_health(&mut s, &groups(false, false), 1_000 + 60 * n);
        }
        apply_pi_health(&mut s, &list(Listed::NotAsked), 1_301);
        let before = s.clone();
        // A run with no time left for the list is neither a bad run of the check nor a good one.
        for n in 0..3 {
            apply_pi_health(&mut s, &list(Listed::NotAsked), 1_360 + 60 * n);
        }
        assert_eq!(s, before, "not asked leaves no trace");
        // A probe is left out only when the run cannot give it all of the time it asks for.
        let dl = alarm::Deadline::start();
        assert!(can_ask(&dl, KEY_CONTAINERS_SHOP, 1));
        assert!(!can_ask(&dl, KEY_CONTAINERS_SHOP, 999));
    }

    #[test]
    fn no_container_or_cardrails_fault_opens_in_the_first_minutes_after_a_boot() {
        // Neither server answers and neither group runs, on a machine that has just booted.
        let young = Watched {
            shop: Some(false),
            cardrails: Some(false),
            may_open: false,
            ..groups(false, false)
        };
        let mut s = alarm::Store::default();
        for n in 0..=10 {
            apply_pi_health(&mut s, &young, 1_000 + 60 * n);
        }
        // The shop is not held by the window after a boot: it is said while the machine is young,
        // and it is the only key that is.
        let mut said: Vec<String> = s.faults.keys().cloned().collect();
        said.sort();
        assert_eq!(said, [KEY_SHOP]);
        // The runs it counted and the time it kept were held back, not lost, so the first run
        // that may says them all.
        let grown = Watched {
            may_open: true,
            ..young
        };
        apply_pi_health(&mut s, &grown, 1_700);
        let mut opened: Vec<String> = drained(&mut s, 1_700)
            .into_iter()
            .filter(|(_, kind)| *kind == Kind::Fault)
            .map(|(key, _)| key)
            .collect();
        opened.sort();
        assert_eq!(
            opened,
            [
                KEY_CARDRAILS.to_string(),
                KEY_CONTAINERS_CARDRAILS.to_string(),
                KEY_CONTAINERS_SHOP.to_string(),
                KEY_SHOP.to_string(),
            ]
        );
    }

    #[test]
    fn a_check_that_cannot_run_is_a_fault_of_its_own_after_three_runs() {
        let mut s = alarm::Store::default();
        let broken = seen(Disk::Unknown, Some(Disk::Unknown), Some(0));
        for n in 1..=2 {
            apply_sentinel(&mut s, &broken, 1_000 + 300 * n);
            assert_eq!(s.queued(), 0, "run {n} of the check is not enough");
        }
        apply_sentinel(&mut s, &broken, 1_600);
        assert_eq!(s.queued(), 2);
        apply_sentinel(
            &mut s,
            &seen(Disk::Healthy, Some(Disk::Healthy), Some(0)),
            1_900,
        );
        let mut ended: Vec<String> = drained(&mut s, 1_900)
            .into_iter()
            .filter(|(_, k)| *k == Kind::Over)
            .map(|(key, _)| key)
            .collect();
        ended.sort();
        assert_eq!(ended, [KEY_CHECKS_MAIN_DISK, KEY_CHECKS_WEB_DISK]);
        // The counters of the two checks are gone with their records.
        assert!(!s.counters.contains_key(KEY_CHECKS_MAIN_DISK));
    }

    #[test]
    fn a_stale_or_missing_stamp_starts_the_other_programs_fault() {
        let at = |stamp| Seen {
            main: Disk::Healthy,
            web: None,
            marketplace: None,
            peer_stamp: stamp,
            age: 600,
            may_open: true,
        };
        let mut s = alarm::Store::default();
        apply_sentinel(&mut s, &at(Some(1_000)), 1_601);
        assert_eq!(s.claim(1_601).into_next().0, KEY_CHECKS_PI_HEALTH);
        // A stamp that is missing is counted from the first run that missed it.
        let mut fresh = alarm::Store::default();
        for now in [2_000, 2_599] {
            apply_sentinel(&mut fresh, &at(None), now);
            assert_eq!(fresh.queued(), 0, "{now} is inside the age");
        }
        apply_sentinel(&mut fresh, &at(None), 2_601);
        assert_eq!(fresh.faults[KEY_CHECKS_PI_HEALTH].pending.len(), 1);
        apply_sentinel(&mut fresh, &at(Some(2_900)), 3_000);
        assert_eq!(
            drained(&mut fresh, 3_000),
            [
                (KEY_CHECKS_PI_HEALTH.to_string(), Kind::Fault),
                (KEY_CHECKS_PI_HEALTH.to_string(), Kind::Over)
            ]
        );
    }

    #[test]
    fn no_checks_fault_opens_in_the_first_minutes_after_a_boot() {
        let early = Seen {
            main: Disk::Unknown,
            web: None,
            marketplace: None,
            peer_stamp: None,
            age: 600,
            may_open: false,
        };
        let mut s = alarm::Store::default();
        for n in 1..=4 {
            apply_sentinel(&mut s, &early, 100 * n);
        }
        assert!(s.faults.is_empty(), "a young machine is not a broken one");
        let late = Seen {
            may_open: true,
            ..early
        };
        apply_sentinel(&mut s, &late, 1_000);
        assert_eq!(s.queued(), 2);
        assert!(past_grace(600.0, 600));
        assert!(!past_grace(599.9, 600));
    }

    #[test]
    fn an_uptime_that_cannot_be_read_is_past_the_grace_time() {
        assert_eq!(uptime_of(Some("4000.12 8100.00")), Some(4_000.12));
        assert_eq!(uptime_of(Some("   77.5 rest")), Some(77.5));
        assert_eq!(uptime_of(Some("")), None);
        assert_eq!(uptime_of(Some("   ")), None);
        assert_eq!(uptime_of(Some("not a number")), None);
        assert_eq!(uptime_of(None), None);
        // A machine whose counter cannot be read is not a young one: no check fault is held back.
        assert!(may_start(None, 600));
        assert!(may_start(Some(600.0), 600));
        assert!(!may_start(Some(599.9), 600));
        assert!(!may_start(Some(1.0), 120));
    }

    #[test]
    fn a_disk_fault_ends_with_the_words_of_what_it_last_saw() {
        let ended = |state| {
            let mut s = alarm::Store::default();
            apply_sentinel(&mut s, &seen(state, None, Some(0)), 1_000);
            // A run that saw nothing this time changes neither the fault nor what ended it.
            apply_sentinel(&mut s, &seen(Disk::Unknown, None, Some(0)), 1_300);
            apply_sentinel(&mut s, &seen(Disk::Healthy, None, Some(0)), 1_600);
            let (key, m) = s.claim(1_600).into_next();
            assert_eq!((key.as_str(), m.kind), (KEY_DISK_MAIN, Kind::Fault));
            s.apply(&key, &m, alarm::Outcome::Delivered, 1_600);
            s.claim(1_601).into_next().1
        };
        let mount = ended(Disk::ReadOnly);
        assert_eq!(mount.title, SAY_RO_MAIN.back);
        assert!(mount.text.contains("read-write again"));
        let log = ended(Disk::Damaged);
        assert_eq!(log.title, SAY_DISK_MAIN.back);
        assert_ne!(mount.title, log.title);
        for over in [mount, log] {
            // An end never promises that a disk was fixed.
            assert!(
                over.text.contains("repaired"),
                "the end says what it does not mean: {}",
                over.text
            );
        }
    }

    #[test]
    fn every_alarm_stays_within_the_limits_of_the_route() {
        let say_test = Say {
            open: TEST_TITLE,
            open_text: TEST_TEXT,
            back: TEST_TITLE,
            back_text: TEST_TEXT,
        };
        // The short message that takes the place of a fault the route refused. It is a fault only;
        // the same words stand in the two fields because no end of it is ever sent.
        let say_refused = Say {
            open: REFUSED_TITLE,
            open_text: REFUSED_TEXT,
            back: REFUSED_TITLE,
            back_text: REFUSED_TEXT,
        };
        let all = [
            (KEY_SHOP, &SAY_SHOP),
            (KEY_CARDRAILS, &SAY_CARDRAILS),
            (KEY_MACHINES, &SAY_MACHINES),
            (KEY_DISK_MAIN, &SAY_DISK_MAIN),
            (KEY_DISK_WEB, &SAY_DISK_WEB),
            (KEY_DISK_MAIN, &SAY_RO_MAIN),
            (KEY_DISK_WEB, &SAY_RO_WEB),
            (KEY_CONTAINERS_SHOP, &SAY_CONTAINERS_SHOP),
            (KEY_CONTAINERS_CARDRAILS, &SAY_CONTAINERS_CARDRAILS),
            (KEY_CHECKS_SENTINEL, &SAY_CHECKS_SENTINEL),
            (KEY_CHECKS_PI_HEALTH, &SAY_CHECKS_PI_HEALTH),
            (KEY_CHECKS_MAIN_DISK, &SAY_CHECKS_MAIN_DISK),
            (KEY_CHECKS_WEB_DISK, &SAY_CHECKS_WEB_DISK),
            (KEY_CHECKS_CONTAINERS, &SAY_CHECKS_CONTAINERS),
            (TEST_KEY, &say_test),
            (KEY_SHOP, &say_refused),
        ];
        for (key, say) in all {
            for kind in [Kind::Fault, Kind::Over] {
                // The same limits `alarm::body` enforces before it sends anything.
                assert!(
                    alarm::body(key, &message(say, kind, 1_000)).is_ok(),
                    "{key} {kind:?}"
                );
            }
            for text in [say.open, say.open_text, say.back, say.back_text] {
                // The wording of an error log says "I/O": that slash is a word, not a mount path.
                let bare = text.replace("I/O", "");
                assert!(
                    !text.contains("nezopt") && !text.contains("pokoin") && !bare.contains('/'),
                    "{text}"
                );
            }
            // A disk that stopped logging errors is not a disk that was fixed: no word of an alarm
            // may be read as an all-clear for the disks.
            if key == KEY_DISK_MAIN || key == KEY_DISK_WEB {
                for text in [say.open, say.open_text, say.back, say.back_text] {
                    assert!(!text.contains("healthy"), "{key}: {text}");
                }
            }
        }
    }

    #[test]
    fn the_web_probe_command_reads_and_writes_nothing() {
        assert!(WEB_PROBE.starts_with("echo pokoin-ops-mounts; cat /proc/self/mounts"));
        assert!(
            !WEB_PROBE.contains("sudo")
                && !WEB_PROBE.contains('>')
                && !WEB_PROBE.contains("mount -")
        );
        assert!(WEB_PROBE.contains("journalctl -k --since=-15min --no-pager -o cat"));
        // A journal this user cannot read answers with success and no line: that is no answer.
        assert!(WEB_PROBE
            .contains("test -n \"$(journalctl -k -n1 -o cat)\" || echo pokoin-ops-klog-no"));
    }

    #[test]
    fn marketplace_fault_opens_after_two_bad_runs_and_recovers_on_first_good_one() {
        let mut store = alarm::Store::default();
        let mut s1 = seen(Disk::Healthy, None, Some(100));
        s1.marketplace = Some(false);
        apply_sentinel(&mut store, &s1, 100);
        assert!(!store.faults.contains_key(KEY_MARKETPLACE), "one bad run must not page");

        apply_sentinel(&mut store, &s1, 400);
        let entry = store.faults.get(KEY_MARKETPLACE).expect("two bad runs open fault");
        assert!(entry.active);
        let msg = entry.pending.first().expect("fault message queued");
        assert_eq!(msg.kind, alarm::Kind::Fault);
        assert_eq!(msg.title, SAY_MARKETPLACE.open);
        assert!(alarm::body(KEY_MARKETPLACE, msg).is_ok());

        let mut ok_seen = seen(Disk::Healthy, None, Some(700));
        ok_seen.marketplace = Some(true);
        apply_sentinel(&mut store, &ok_seen, 700);
        let ended = store.faults.get(KEY_MARKETPLACE).expect("over queued");
        let over = ended.pending.last().expect("recovery message queued");
        assert_eq!(over.kind, alarm::Kind::Over);
        assert!(alarm::body(KEY_MARKETPLACE, over).is_ok());
    }

    #[test]
    fn marketplace_none_leaves_alarm_queue_untouched() {
        let mut store = alarm::Store::default();
        let s = seen(Disk::Healthy, None, Some(100));
        apply_sentinel(&mut store, &s, 100);
        assert!(!store.faults.contains_key(KEY_MARKETPLACE));
        assert!(!store.counters.contains_key(KEY_MARKETPLACE));
    }
}
