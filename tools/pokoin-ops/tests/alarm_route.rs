//! The phone-alarm path of the built program, against a stand-in route and stand-in commands.
//! Every address, token path and external command is pinned to a fixture, so no run can reach a
//! real server, mailbox, phone or machine, and no fixture word may appear in what is sent.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const TOKEN_MARK: &str = "marker-alarm-token-4471";
const ALARM_PATH: &str = "/v1/monitor/alarm";
const KLOG_QUIET: &str = "echo standin-kernel-9131 quiet";
/// What the web server answers when nothing is wrong with its disks.
const SSH_HEALTHY: &str = "echo pokoin-ops-mounts\necho '/dev/sdb1 /mnt/standin ext4 rw 0 0'\necho pokoin-ops-klog\necho standin-kernel-9131 quiet";

/// One answer of the stand-in route.
#[derive(Clone)]
struct Answer {
    status: u16,
    retry_after: Option<String>,
    location: Option<String>,
}

impl Answer {
    fn taken() -> Answer {
        Answer {
            status: 201,
            retry_after: None,
            location: None,
        }
    }
    fn with(status: u16) -> Answer {
        Answer {
            status,
            retry_after: None,
            location: None,
        }
    }
    fn after(seconds: &str) -> Answer {
        Answer {
            status: 429,
            retry_after: Some(seconds.to_string()),
            location: None,
        }
    }
    /// A redirect to `url`: an alarm sender must not follow it, because the token goes with it.
    fn to(url: &str) -> Answer {
        Answer {
            status: 302,
            retry_after: None,
            location: Some(url.to_string()),
        }
    }
}

/// The stand-in route. It records every alarm call and doubles as the shop's public health check.
struct Route {
    port: u16,
    alarms: Arc<Mutex<Vec<(String, String, String)>>>,
    /// Every path it was asked for, the health check included: what a probe would look like.
    asked: Arc<Mutex<Vec<String>>>,
    script: Arc<Mutex<VecDeque<Answer>>>,
    fallback: Arc<Mutex<Answer>>,
    shop_ok: Arc<AtomicBool>,
    pause: Arc<Mutex<Duration>>,
}

impl Route {
    fn start() -> Route {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let route = Route {
            port,
            alarms: Arc::new(Mutex::new(Vec::new())),
            asked: Arc::new(Mutex::new(Vec::new())),
            script: Arc::new(Mutex::new(VecDeque::new())),
            fallback: Arc::new(Mutex::new(Answer::taken())),
            shop_ok: Arc::new(AtomicBool::new(true)),
            pause: Arc::new(Mutex::new(Duration::ZERO)),
        };
        let (alarms, asked, script, fallback, shop_ok, pause) = (
            route.alarms.clone(),
            route.asked.clone(),
            route.script.clone(),
            route.fallback.clone(),
            route.shop_ok.clone(),
            route.pause.clone(),
        );
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let (alarms, asked, script, fallback, shop_ok, pause) = (
                    alarms.clone(),
                    asked.clone(),
                    script.clone(),
                    fallback.clone(),
                    shop_ok.clone(),
                    pause.clone(),
                );
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                    let Some((path, auth, body)) = read_request(&mut stream) else {
                        return;
                    };
                    asked.lock().unwrap().push(path.clone());
                    if path.starts_with("/healthz") {
                        let ok = shop_ok.load(Ordering::SeqCst);
                        reply(
                            &mut stream,
                            200,
                            "OK",
                            None,
                            None,
                            &format!("{{\"ok\":{ok}}}"),
                        );
                        return;
                    }
                    alarms.lock().unwrap().push((path, auth, body));
                    let next = script
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or_else(|| fallback.lock().unwrap().clone());
                    let wait = *pause.lock().unwrap();
                    if !wait.is_zero() {
                        std::thread::sleep(wait);
                    }
                    reply(
                        &mut stream,
                        next.status,
                        "Answer",
                        next.retry_after.as_deref(),
                        next.location.as_deref(),
                        "{}",
                    );
                });
            }
        });
        route
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// The answers the next calls give, in order; after them comes `every`.
    fn answer(&self, answers: Vec<Answer>, every: Answer) {
        *self.script.lock().unwrap() = answers.into();
        *self.fallback.lock().unwrap() = every;
    }

    fn shop(&self, ok: bool) {
        self.shop_ok.store(ok, Ordering::SeqCst);
    }

    fn hold(&self, wait: Duration) {
        *self.pause.lock().unwrap() = wait;
    }

    fn clear(&self) {
        self.alarms.lock().unwrap().clear();
        self.asked.lock().unwrap().clear();
    }

    /// Every path this route was asked for, oldest first.
    fn asks(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }

    /// The alarm calls, oldest first.
    fn sent(&self) -> Vec<(String, String)> {
        self.bodies()
            .iter()
            .map(|b| (text(b, "key"), text(b, "kind")))
            .collect()
    }

    fn bodies(&self) -> Vec<serde_json::Value> {
        self.alarms
            .lock()
            .unwrap()
            .iter()
            .map(|(_, _, body)| serde_json::from_str(body).expect("every body is JSON"))
            .collect()
    }

    fn auths(&self) -> Vec<String> {
        self.alarms
            .lock()
            .unwrap()
            .iter()
            .map(|(_, auth, _)| auth.clone())
            .collect()
    }

    fn paths(&self) -> Vec<String> {
        self.alarms
            .lock()
            .unwrap()
            .iter()
            .map(|(path, _, _)| path.clone())
            .collect()
    }

    fn words(&self) -> Vec<String> {
        self.bodies()
            .iter()
            .flat_map(|b| [text(b, "title"), text(b, "text")])
            .collect()
    }

    fn count(&self) -> usize {
        self.alarms.lock().unwrap().len()
    }
}

fn text(body: &serde_json::Value, field: &str) -> String {
    body[field].as_str().unwrap_or_default().to_string()
}

fn read_request(stream: &mut TcpStream) -> Option<(String, String, String)> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut first = String::new();
    if reader.read_line(&mut first).ok()? == 0 {
        return None;
    }
    let path = first
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .to_string();
    let mut auth = String::new();
    let mut length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("authorization") {
                auth = value.trim().to_string();
            }
            if name.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap_or(0);
            }
        }
        if line.trim().is_empty() {
            break;
        }
    }
    let mut body = vec![0u8; length.min(65_536)];
    if !body.is_empty() {
        reader.read_exact(&mut body).ok()?;
    }
    Some((path, auth, String::from_utf8_lossy(&body).into_owned()))
}

fn reply(
    stream: &mut TcpStream,
    code: u16,
    reason: &str,
    retry_after: Option<&str>,
    location: Option<&str>,
    body: &str,
) {
    let mut text = format!("HTTP/1.1 {code} {reason}\r\n");
    if let Some(after) = retry_after {
        text.push_str(&format!("retry-after: {after}\r\n"));
    }
    if let Some(where_to) = location {
        text.push_str(&format!("location: {where_to}\r\n"));
    }
    text.push_str(&format!(
        "content-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    ));
    let _ = stream.write_all(text.as_bytes());
    let _ = stream.flush();
}

/// A port that accepts and never answers, so a call has to reach its own limit.
fn silent_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut held: Vec<TcpStream> = Vec::new();
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => held.push(stream),
                Err(_) => break,
            }
        }
    });
    port
}

/// A port that accepts and closes: a machine that answers.
fn open_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if stream.is_err() {
                break;
            }
        }
    });
    port
}

/// A port nothing listens on.
fn closed_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn stamp(dir: &Path, name: &str, at: i64) {
    std::fs::write(dir.join(name), format!("{at}\n")).unwrap();
}

fn uptime() -> f64 {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|t| t.split_whitespace().next().and_then(|s| s.parse().ok()))
        .unwrap_or(86_400.0)
}

struct Harness {
    home: tempfile::TempDir,
    route: Route,
    bin: PathBuf,
    state: PathBuf,
    up: u16,
    down: u16,
    /// How old a check result may be. Never above what this machine has been up for, so the
    /// grace after a boot cannot hold a check fault back.
    age: i64,
}

impl Harness {
    fn start() -> Harness {
        let home = tempfile::tempdir().unwrap();
        let bin = home.path().join("bin");
        let state = home.path().join("state");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(home.path().join("alarm.token"), format!("{TOKEN_MARK}\n")).unwrap();
        let h = Harness {
            home,
            route: Route::start(),
            bin,
            state,
            up: open_port(),
            down: closed_port(),
            age: uptime().clamp(120.0, 600.0) as i64,
        };
        h.standin("systemctl", "exit 0");
        h.standin("docker", "exit 0");
        h.standin("kubectl", "exit 0");
        h.standin("journalctl", KLOG_QUIET);
        h.ssh_healthy();
        h
    }

    /// A stand-in command; the body is its whole script.
    fn standin(&self, name: &str, body: &str) {
        let path = self.bin.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn ssh_healthy(&self) {
        self.standin("ssh", SSH_HEALTHY);
    }

    fn envs(&self) -> Vec<(String, String)> {
        let closed = format!("http://127.0.0.1:{}", self.down);
        [
            ("HOME", self.home.path().display().to_string()),
            ("PATH", format!("{}:/usr/bin:/bin", self.bin.display())),
            ("POKOIN_OPS_STATE_DIR", self.state.display().to_string()),
            ("POKOIN_OPS_ALARM_URL", self.route.base()),
            (
                "POKOIN_OPS_ALARM_TOKEN_FILE",
                self.home.path().join("alarm.token").display().to_string(),
            ),
            (
                "POKOIN_UPTIME_HEALTH_URL",
                format!("{}/healthz", self.route.base()),
            ),
            ("POKOIN_PI_SSH", "standin@example.invalid".to_string()),
            ("POKOIN_PI_ADDR", format!("127.0.0.1:{}", self.up)),
            ("POKOIN_PI_DOWN_AFTER", "1".to_string()),
            ("POKOIN_PI_UNITS", String::new()),
            ("POKOIN_PI_CATCHUP_UNITS", String::new()),
            ("POKOIN_PI_HC_PAUSE", String::new()),
            ("POKOIN_CHECK_MAX_AGE_S", self.age.to_string()),
            (
                "POKOIN_SENTINEL_IMMEDIATE",
                "^nomatch-nothing-mails$".to_string(),
            ),
            ("POKOIN_SENTINEL_DISK_MIN_GB", "0".to_string()),
            ("POKOIN_SENTINEL_FORWARDS", String::new()),
            ("POKOIN_SENTINEL_METRICS_URL", closed.clone()),
            (
                "POKOIN_SENTINEL_PEER_TCP",
                format!("127.0.0.1:{}", self.down),
            ),
            ("POKOIN_RESEND_URL", closed.clone()),
            ("POKOIN_SECRETARY_URL", closed.clone()),
            (
                "POKOIN_SECRETARY_TOKEN_FILE",
                self.home
                    .path()
                    .join("absent-secretary.token")
                    .display()
                    .to_string(),
            ),
            ("POKOIN_HC_PING_BASE", closed.clone()),
            ("POKOIN_HC_API_BASE", closed),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }

    fn with(&self, extra: &[(String, String)]) -> Vec<(String, String)> {
        let mut envs = self.envs();
        for (key, value) in extra {
            envs.retain(|(k, _)| k != key);
            envs.push((key.clone(), value.clone()));
        }
        envs
    }

    fn run(&self, args: &[&str]) -> Output {
        self.run_extra(&[], args)
    }

    fn run_extra(&self, extra: &[(String, String)], args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_pokoin-ops"))
            .env_clear()
            .envs(self.with(extra))
            .args(args)
            .output()
            .expect("the program runs")
    }

    fn spawn(&self, args: &[&str]) -> std::process::Child {
        Command::new(env!("CARGO_BIN_EXE_pokoin-ops"))
            .env_clear()
            .envs(self.envs())
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("the program starts")
    }

    fn alarm_url(&self, url: &str) -> Vec<(String, String)> {
        vec![("POKOIN_OPS_ALARM_URL".to_string(), url.to_string())]
    }

    fn queue(&self) -> serde_json::Value {
        std::fs::read_to_string(self.state.join("alarms.json"))
            .map(|t| serde_json::from_str(&t).expect("the queue is JSON"))
            .unwrap_or(serde_json::Value::Null)
    }

    /// What the queue still owes the route.
    fn pending(&self) -> Vec<(String, String)> {
        let q = self.queue();
        let Some(faults) = q["faults"].as_object() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (key, f) in faults {
            for m in f["pending"].as_array().cloned().unwrap_or_default() {
                out.push((key.clone(), text(&m, "kind")));
            }
        }
        out
    }

    fn next_try(&self, key: &str) -> i64 {
        self.queue()["faults"][key]["next_try"]
            .as_i64()
            .unwrap_or_default()
    }

    fn text(&self, out: &Output) -> String {
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    }
}

/// One key's messages, oldest first. A fault that depends on the machine the test runs on is
/// judged this way, so an answer of the real host cannot change what a case asserts.
fn said(h: &Harness, key: &str) -> Vec<String> {
    h.route
        .sent()
        .into_iter()
        .filter(|(k, _)| k == key)
        .map(|(_, kind)| kind)
        .collect()
}

/// Nothing that reaches the phone may carry a word from a command, a path, an address or the token.
fn assert_said_nothing_of_the_fixture(h: &Harness) {
    for banned in [
        "standin",
        "ext4",
        "/dev",
        "/mnt",
        "127.0.0.1",
        "example.invalid",
        "pokoin",
        "nezopt",
        TOKEN_MARK,
        "9131",
    ] {
        for word in h.route.words() {
            assert!(
                !word.contains(banned),
                "the text {word:?} carries {banned:?}"
            );
        }
    }
    for word in h.route.words() {
        assert!(!word.starts_with('!'), "the text {word:?} starts with !");
        assert!(
            !word.chars().any(char::is_control),
            "the text {word:?} holds a control character"
        );
    }
}

/// One message of one kind per key: what was sent was sent once.
fn assert_nothing_twice(h: &Harness) {
    let mut seen: Vec<(String, String)> = Vec::new();
    for (key, kind) in h.route.sent() {
        assert!(
            !seen.contains(&(key.clone(), kind.clone())),
            "{key} went out as {kind} twice"
        );
        seen.push((key, kind));
    }
}

#[test]
fn the_shop_fault_goes_out_once_and_its_end_once() {
    let h = Harness::start();
    h.route.shop(false);
    h.run(&["pi-health"]);
    assert_eq!(h.route.count(), 0, "one failed run is a blip");
    h.run(&["pi-health"]);
    assert_eq!(
        h.route.sent(),
        [("shop.down".to_string(), "fault".to_string())]
    );
    let body = h.route.bodies().remove(0);
    assert_eq!(body["source"], "pokoin-ops");
    assert_eq!(body["kind"], "fault");
    assert!(!text(&body, "title").is_empty());
    assert!(text(&body, "title").chars().count() <= 120);
    assert!(text(&body, "text").chars().count() <= 1000);
    // The outage goes on, and the fault is not repeated.
    h.run(&["pi-health"]);
    assert_eq!(h.route.count(), 1);
    // The first good run ends it, once.
    h.route.shop(true);
    h.run(&["pi-health"]);
    assert_eq!(
        h.route.sent()[1..],
        [("shop.down".to_string(), "over".to_string())]
    );
    h.run(&["pi-health"]);
    assert_eq!(h.route.count(), 2, "an ended fault says nothing more");
    assert_eq!(h.pending(), []);
    assert_said_nothing_of_the_fixture(&h);
    assert_nothing_twice(&h);
}

#[test]
fn one_machine_speaks_when_the_other_stops_and_starts() {
    let h = Harness::start();
    let gone = vec![(
        "POKOIN_PI_ADDR".to_string(),
        format!("127.0.0.1:{}", h.down),
    )];
    h.run_extra(&gone, &["pi-health"]);
    assert_eq!(
        h.route.sent(),
        [("machines.single".to_string(), "fault".to_string())]
    );
    h.run_extra(&gone, &["pi-health"]);
    assert_eq!(h.route.count(), 1, "the outage is not repeated");
    h.run(&["pi-health"]);
    assert_eq!(
        h.route.sent()[1..],
        [("machines.single".to_string(), "over".to_string())]
    );
    h.run(&["pi-health"]);
    assert_eq!(h.route.count(), 2);
    assert_eq!(h.pending(), []);
    assert_said_nothing_of_the_fixture(&h);
    assert_nothing_twice(&h);
}

#[test]
fn a_disk_error_in_the_log_is_said_once() {
    let h = Harness::start();
    h.standin(
        "journalctl",
        "echo 'standin-kernel-9131 Buffer I/O error on dev sdb1, logical block 0'",
    );
    h.run(&["sentinel", "--role", "nezopt"]);
    h.run(&["sentinel", "--role", "nezopt"]);
    let main = said(&h, "disk.main");
    // The mount table of the machine itself is part of the answer, so which run first saw the
    // fault is not fixed here; that it is said exactly once is.
    assert_eq!(main, ["fault".to_string()]);
    assert!(
        h.route
            .sent()
            .iter()
            .all(|(key, _)| key != "checks.main-disk"),
        "a log that answers is not a dead check"
    );
    assert_said_nothing_of_the_fixture(&h);
    assert_nothing_twice(&h);
}

#[test]
fn the_other_machine_is_asked_in_one_read_only_command() {
    let h = Harness::start();
    h.standin(
        "ssh",
        "echo pokoin-ops-mounts\necho '/dev/sdb1 /mnt/standin ext4 ro 0 0'\necho pokoin-ops-klog\necho marker-kernel-9131 quiet",
    );
    h.run(&["sentinel", "--role", "nezopt"]);
    assert_eq!(said(&h, "disk.web"), ["fault".to_string()]);
    h.run(&["sentinel", "--role", "nezopt"]);
    assert_eq!(
        said(&h, "disk.web"),
        ["fault".to_string()],
        "the answer is not repeated"
    );
    // What the answer was made of never travels to the phone.
    assert_said_nothing_of_the_fixture(&h);
    // The same question with a healthy table ends it.
    h.standin(
        "ssh",
        "echo pokoin-ops-mounts\necho '/dev/sdb1 /mnt/standin ext4 rw 0 0'\necho pokoin-ops-klog\necho marker-kernel-9131 quiet",
    );
    h.run(&["sentinel", "--role", "nezopt"]);
    assert_eq!(
        said(&h, "disk.web"),
        ["fault".to_string(), "over".to_string()]
    );
    assert_eq!(
        said(&h, "checks.web-disk"),
        Vec::<String>::new(),
        "an answer that came is not a dead check"
    );
    assert_nothing_twice(&h);
}

#[test]
fn a_check_that_cannot_answer_becomes_a_fault_of_its_own() {
    let h = Harness::start();
    // The mount table comes and the kernel log does not: that is not a clean answer.
    h.standin(
        "ssh",
        "echo pokoin-ops-mounts\necho '/dev/sdb1 /mnt/standin ext4 rw 0 0'\necho pokoin-ops-klog\necho pokoin-ops-klog-no",
    );
    stamp(&h.state, "pi-health.stamp", chrono::Utc::now().timestamp());
    for _ in 0..2 {
        h.run(&["sentinel", "--role", "nezopt"]);
        assert!(
            h.route
                .sent()
                .iter()
                .all(|(key, _)| key != "checks.web-disk"),
            "two runs without an answer are not yet a fault"
        );
        assert!(
            h.route.sent().iter().all(|(key, _)| key != "disk.web"),
            "an answer that did not come says nothing about the disk"
        );
    }
    h.run(&["sentinel", "--role", "nezopt"]);
    assert_eq!(said(&h, "checks.web-disk"), ["fault".to_string()]);
    assert_eq!(
        said(&h, "disk.web"),
        Vec::<String>::new(),
        "an answer that did not come says nothing about the disk"
    );
    assert_said_nothing_of_the_fixture(&h);
    // The check working again ends it.
    h.ssh_healthy();
    h.run(&["sentinel", "--role", "nezopt"]);
    assert_eq!(
        said(&h, "checks.web-disk"),
        ["fault".to_string(), "over".to_string()]
    );
    assert_nothing_twice(&h);
}

#[test]
fn a_result_that_never_arrives_is_said_by_the_other_program() {
    let h = Harness::start();
    stamp(
        &h.state,
        "sentinel.stamp",
        chrono::Utc::now().timestamp() - 100_000,
    );
    h.run(&["pi-health"]);
    assert_eq!(
        h.route.sent(),
        [("checks.sentinel".to_string(), "fault".to_string())]
    );
    h.run(&["pi-health"]);
    assert_eq!(h.route.count(), 1, "one dead timer is said once");
    // A result of its own ends the fault.
    stamp(&h.state, "sentinel.stamp", chrono::Utc::now().timestamp());
    h.run(&["pi-health"]);
    assert_eq!(
        h.route.sent()[1..],
        [("checks.sentinel".to_string(), "over".to_string())]
    );
    h.run(&["pi-health"]);
    assert_eq!(h.route.count(), 2);
    assert_eq!(h.pending(), []);
    assert_said_nothing_of_the_fixture(&h);
    // And the other way round, for the probe of the web server.
    let other = Harness::start();
    stamp(
        &other.state,
        "pi-health.stamp",
        chrono::Utc::now().timestamp() - 100_000,
    );
    other.run(&["sentinel", "--role", "nezopt"]);
    assert_eq!(said(&other, "checks.pi-health"), ["fault".to_string()]);
    assert_said_nothing_of_the_fixture(&other);
}

#[test]
fn a_push_that_cannot_be_made_is_a_failure_never_a_skip() {
    let missing = vec![(
        "POKOIN_OPS_ALARM_TOKEN_FILE".to_string(),
        "/nonexistent/standin/alarm.token".to_string(),
    )];
    let empty_token: Vec<(String, String)> = Vec::new();
    let dead_url = vec![(
        "POKOIN_OPS_ALARM_URL".to_string(),
        format!("http://127.0.0.1:{}", closed_port()),
    )];
    for (name, extra) in [
        ("a token file that is not there", missing),
        ("a token file with no line", empty_token),
        ("a route that is not there", dead_url),
    ] {
        let h = Harness::start();
        h.route.shop(false);
        if name.starts_with("a token file with") {
            std::fs::write(h.home.path().join("alarm.token"), "\n").unwrap();
        }
        // The first bad run is a blip; the second one is the fault that has to be delivered.
        h.run_extra(&extra, &["pi-health"]);
        let out = h.run_extra(&extra, &["pi-health"]);
        assert!(
            h.text(&out).contains("alarm: shop.down fault kept"),
            "{name}: {}",
            h.text(&out)
        );
        assert_eq!(h.route.count(), 0, "{name}: nothing reached the network");
        assert_eq!(
            h.pending(),
            [("shop.down".to_string(), "fault".to_string())],
            "{name}: the message stays queued"
        );
        let state = std::fs::read_to_string(h.state.join("alarms.json")).unwrap();
        assert!(
            !state.contains(TOKEN_MARK),
            "{name}: the token was written down"
        );
    }
}

#[test]
fn a_bad_gateway_keeps_the_message_and_the_retry_keeps_its_key() {
    let h = Harness::start();
    h.route.answer(vec![Answer::with(502)], Answer::taken());
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    assert_eq!(
        h.route.sent(),
        [("shop.down".to_string(), "fault".to_string())]
    );
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())]
    );
    std::thread::sleep(Duration::from_millis(1_200));
    h.run(&["pi-health"]);
    assert_eq!(h.route.sent().len(), 2, "the kept message goes out again");
    assert!(
        h.route
            .sent()
            .iter()
            .all(|(key, kind)| (key.as_str(), kind.as_str()) == ("shop.down", "fault")),
        "the same key and the same message"
    );
    let bodies = h.route.bodies();
    assert_eq!(bodies[0], bodies[1]);
    assert_eq!(h.pending(), []);
    // 503 is kept the same way.
    let h2 = Harness::start();
    h2.route.answer(
        vec![Answer::with(503), Answer::with(503), Answer::with(503)],
        Answer::taken(),
    );
    h2.route.shop(false);
    h2.run(&["pi-health"]);
    h2.run(&["pi-health"]);
    assert_eq!(h2.route.count(), 1);
    assert_eq!(
        h2.pending(),
        [("shop.down".to_string(), "fault".to_string())]
    );
}

#[test]
fn a_retry_after_hint_is_honoured_before_the_next_try() {
    let h = Harness::start();
    h.route.answer(vec![Answer::after("3")], Answer::taken());
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    let kept = chrono::Utc::now().timestamp();
    assert_eq!(h.route.count(), 1);
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())]
    );
    assert!(
        h.next_try("shop.down") >= kept + 2,
        "the hint sets the wait, not the one-second ladder"
    );
    std::thread::sleep(Duration::from_millis(3_200));
    h.run(&["pi-health"]);
    assert_eq!(h.route.count(), 2, "and then the same message goes out");
    assert_eq!(h.pending(), []);
}

#[test]
fn a_rejected_token_is_not_asked_again_within_the_hour() {
    let h = Harness::start();
    h.route.answer(Vec::new(), Answer::with(401));
    h.route.shop(false);
    h.run(&["pi-health"]);
    assert_eq!(h.route.count(), 0, "one failed run is a blip");
    h.run(&["pi-health"]);
    assert_eq!(h.route.count(), 1);
    let held = chrono::Utc::now().timestamp();
    assert!(
        h.next_try("shop.down") >= held + 3_000,
        "the hold is about an hour"
    );
    for _ in 0..3 {
        h.run(&["pi-health"]);
    }
    assert_eq!(
        h.route.count(),
        1,
        "a rejected token is not tried again at once"
    );
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())]
    );
    let state = std::fs::read_to_string(h.state.join("alarms.json")).unwrap();
    assert!(
        !state.contains(TOKEN_MARK),
        "a rejected token is logged without the token"
    );
}

#[test]
fn a_request_the_route_rejects_is_dropped_with_one_line() {
    let h = Harness::start();
    h.route.answer(vec![Answer::with(400)], Answer::with(400));
    h.route.shop(false);
    h.run(&["pi-health"]);
    let out = h.run(&["pi-health"]);
    let printed = h.text(&out);
    assert_eq!(h.route.count(), 1, "our own bad request is not sent again");
    assert_eq!(printed.matches("shop.down").count(), 1, "{printed}");
    assert!(printed.contains("400"), "{printed}");
    assert_eq!(h.pending(), [], "it is dropped, not kept");
    h.run(&["pi-health"]);
    assert_eq!(h.route.count(), 1);
}

#[test]
fn an_end_the_route_no_longer_has_is_still_the_end() {
    let h = Harness::start();
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    assert_eq!(
        h.route.sent(),
        [("shop.down".to_string(), "fault".to_string())]
    );
    h.route.answer(vec![Answer::with(409)], Answer::taken());
    h.route.shop(true);
    h.run(&["pi-health"]);
    assert_eq!(
        h.route.sent()[1..],
        [("shop.down".to_string(), "over".to_string())]
    );
    assert_eq!(h.pending(), [], "409 on the end needs no retry");
    assert_eq!(
        h.queue()["faults"]
            .as_object()
            .map(|f| f.contains_key("shop.down")),
        Some(false)
    );
    h.run(&["pi-health"]);
    assert_eq!(h.route.count(), 2);
}

#[test]
fn the_token_is_a_header_and_nowhere_else() {
    let h = Harness::start();
    h.route.shop(false);
    let first = h.run(&["pi-health"]);
    let second = h.run(&["pi-health"]);
    assert_eq!(h.route.auths(), [format!("Bearer {TOKEN_MARK}")]);
    let printed = format!("{}{}", h.text(&first), h.text(&second));
    assert!(!printed.contains(TOKEN_MARK), "the token was printed");
    assert!(
        h.queue().to_string().contains("shop.down"),
        "the queue holds the fault"
    );
    let copies: Vec<PathBuf> = walk(&h.state)
        .into_iter()
        .chain(walk(h.home.path()))
        .filter(|p| p.is_file())
        .filter(|p| {
            p.file_name()
                .map(|n| n != std::ffi::OsStr::new("alarm.token"))
                .unwrap_or(true)
        })
        .filter(|p| {
            std::fs::read(p)
                .map(|b| {
                    b.windows(TOKEN_MARK.len())
                        .any(|w| w == TOKEN_MARK.as_bytes())
                })
                .unwrap_or_default()
        })
        .collect();
    assert!(copies.is_empty(), "the token was written into {copies:?}");
    assert_eq!(
        h.route.paths(),
        [ALARM_PATH.to_string()],
        "the route path is added once"
    );
}

/// A base that already names the route must not have it added a second time.
#[test]
fn the_route_path_is_added_only_once() {
    let h = Harness::start();
    h.route.shop(false);
    let full = format!("{}{ALARM_PATH}", h.route.base());
    let extra = h.alarm_url(&full);
    h.run_extra(&extra, &["pi-health"]);
    h.run_extra(&extra, &["pi-health"]);
    assert_eq!(h.route.paths(), [ALARM_PATH.to_string()]);
    assert_eq!(h.route.count(), 1);
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

#[test]
fn two_programs_at_once_lose_nothing_and_send_nothing_twice() {
    let h = Harness::start();
    h.route.answer(Vec::new(), Answer::with(502));
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    h.standin(
        "journalctl",
        "echo 'standin-kernel-9131 EXT4-fs error (device sdb1)'",
    );
    h.run(&["sentinel", "--role", "nezopt"]);
    let mut owed = h.pending();
    owed.sort();
    assert_eq!(
        owed,
        [
            ("disk.main".to_string(), "fault".to_string()),
            ("shop.down".to_string(), "fault".to_string())
        ],
        "two faults are owed, and nothing else"
    );
    // The route works again, and both programs deliver from one queue at the same time. The
    // overlap is repeated: a queue both programs share must answer the same way every time.
    h.route.answer(Vec::new(), Answer::taken());
    h.route.hold(Duration::from_millis(60));
    std::thread::sleep(Duration::from_millis(1_200));
    for round in 1..=10 {
        h.route.clear();
        let mut one = h.spawn(&["pi-health"]);
        let mut two = h.spawn(&["sentinel", "--role", "nezopt"]);
        let (first, second) = (one.wait(), two.wait());
        for (name, done) in [("pi-health", &first), ("sentinel", &second)] {
            assert!(
                matches!(done, Ok(status) if status.success()),
                "round {round}: {name} failed: {done:?}"
            );
        }
        let sent = h.route.sent();
        // The first pair empties the queue; after it nothing is owed, so nothing may be sent.
        let want: Vec<(String, String)> = if round == 1 {
            vec![
                ("disk.main".to_string(), "fault".to_string()),
                ("shop.down".to_string(), "fault".to_string()),
            ]
        } else {
            Vec::new()
        };
        let mut got = sent.clone();
        got.sort();
        assert_eq!(got, want, "round {round} made {} requests", sent.len());
        assert_nothing_twice(&h);
    }
    assert_eq!(h.pending(), [], "and nothing was left behind");
    assert_said_nothing_of_the_fixture(&h);
}

#[test]
fn a_call_that_never_answers_ends_within_the_run_budget() {
    let h = Harness::start();
    h.route.answer(Vec::new(), Answer::with(502));
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    let extra = h.alarm_url(&format!("http://127.0.0.1:{}", silent_port()));
    // The kept message may be tried again: the ladder of the runs above has passed.
    std::thread::sleep(Duration::from_millis(1_200));
    let started = Instant::now();
    let out = h.run_extra(&extra, &["pi-health"]);
    let took = started.elapsed();
    assert!(
        h.text(&out).contains("alarm: shop.down fault kept"),
        "{}",
        h.text(&out)
    );
    assert!(
        took <= Duration::from_secs(30),
        "one run spent {took:?} on its alarms"
    );
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())]
    );
}

#[test]
fn dry_run_sends_nothing_and_writes_nothing() {
    let h = Harness::start();
    h.standin(
        "journalctl",
        "echo 'standin-kernel-9131 XFS (sdb1): Corruption detected. Unmount and run xfs_repair'",
    );
    let out = h.run(&["sentinel", "--role", "nezopt", "--dry-run"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(h.route.count(), 0, "a dry run sends nothing");
    assert!(
        !h.state.join("alarms.json").exists(),
        "a dry run writes no queue"
    );
    assert!(
        !h.state.join("sentinel.stamp").exists(),
        "a dry run leaves no result behind"
    );
    let printed = h.text(&out);
    assert!(
        printed.contains("[dry-run alarm] fault disk.main:"),
        "{printed}"
    );
    assert!(!printed.contains(TOKEN_MARK), "{printed}");
    // A run with nothing owed says so, and sends nothing either way.
    let quiet = Harness::start();
    let out = quiet.run(&["sentinel", "--role", "nezopt", "--dry-run"]);
    assert!(
        quiet.text(&out).contains("[dry-run alarm]"),
        "{}",
        quiet.text(&out)
    );
    assert_eq!(quiet.route.count(), 0);
}

#[test]
fn the_test_command_sends_one_message_now() {
    let h = Harness::start();
    let out = h.run(&["alarm-test"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(
        h.route.sent(),
        [("test.alarm".to_string(), "test".to_string())]
    );
    assert_eq!(h.route.bodies()[0]["source"], "pokoin-ops");
    assert_eq!(h.pending(), [], "the test message never enters the queue");
    assert!(
        !h.state.join("alarms.json").exists(),
        "and it leaves no queue file"
    );
    assert_said_nothing_of_the_fixture(&h);
    // A route that will not take it fails the command.
    let dead = h.alarm_url(&format!("http://127.0.0.1:{}", closed_port()));
    assert!(!h.run_extra(&dead, &["alarm-test"]).status.success());
    h.route.answer(Vec::new(), Answer::with(502));
    assert!(!h.run(&["alarm-test"]).status.success());
    let absent = vec![(
        "POKOIN_OPS_ALARM_TOKEN_FILE".to_string(),
        h.home
            .path()
            .join("absent-alarm.token")
            .display()
            .to_string(),
    )];
    let out = h.run_extra(&absent, &["alarm-test"]);
    assert!(!out.status.success(), "{}", h.text(&out));
    assert_eq!(
        h.route.count(),
        2,
        "the runs that could not make a call reached nothing"
    );
}

#[test]
fn the_other_role_runs_no_alarms() {
    let h = Harness::start();
    h.standin(
        "journalctl",
        "echo 'standin-kernel-9131 Buffer I/O error on dev sdb1, logical block 0'",
    );
    h.run(&["sentinel", "--role", "pi"]);
    assert_eq!(h.route.count(), 0, "the web server runs no alarm phase");
    assert!(!h.state.join("alarms.json").exists());
}

/// A stand-in command that writes down every call it was asked for, and still answers `body`.
fn recorder(h: &Harness, name: &str, to: &Path, body: &str) {
    h.standin(
        name,
        &format!(
            "echo \"$*\" >> {}\n{body}",
            to.display().to_string().replace('"', "\\\"")
        ),
    );
}

fn asked(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

#[test]
fn no_alarm_address_means_no_probe_and_no_file_at_all() {
    for (args, stamp) in [
        (vec!["pi-health"], "pi-health.stamp"),
        (vec!["sentinel", "--role", "nezopt"], "sentinel.stamp"),
    ] {
        let h = Harness::start();
        let marks = h.state.join("asked");
        recorder(
            &h,
            "journalctl",
            &marks,
            "echo 'standin-kernel-9131 Buffer I/O error on dev sdb1, logical block 0'",
        );
        recorder(
            &h,
            "ssh",
            &marks,
            "echo pokoin-ops-mounts\necho '/dev/sdb1 /mnt/standin ext4 ro 0 0'\necho pokoin-ops-klog\necho standin-kernel-9131 quiet",
        );
        h.route.shop(false);
        let gone = h.alarm_url("");
        let out = h.run_extra(&gone, &args);
        assert!(out.status.success(), "{}", h.text(&out));
        let printed = h.text(&out);
        assert!(!printed.contains("alarm:"), "{printed}");
        assert_eq!(h.route.count(), 0, "{args:?} sent an alarm");
        assert!(
            !h.route.asks().iter().any(|p| p.starts_with("/healthz")),
            "{args:?} probed the shop: {:?}",
            h.route.asks()
        );
        let marks = asked(&marks);
        assert!(
            !marks.contains("--since=-15min"),
            "{args:?} read the kernel log: {marks}"
        );
        assert!(
            !marks.contains("pokoin-ops-mounts"),
            "{args:?} asked the web server: {marks}"
        );
        assert!(
            !h.state.join("alarms.json").exists(),
            "{args:?} wrote a queue without an address"
        );
        assert!(
            !h.state.join(stamp).exists(),
            "{args:?} wrote a result it will never send"
        );
    }
    // A dry run with no address still says what it would see.
    let h = Harness::start();
    h.standin(
        "journalctl",
        "echo 'standin-kernel-9131 Buffer I/O error on dev sdb1, logical block 0'",
    );
    let gone = h.alarm_url("");
    let out = h.run_extra(&gone, &["sentinel", "--role", "nezopt", "--dry-run"]);
    let printed = h.text(&out);
    assert!(
        printed.contains("[dry-run alarm] fault disk.main:"),
        "{printed}"
    );
    assert_eq!(h.route.count(), 0);
    assert!(!h.state.join("alarms.json").exists());
}

#[test]
fn an_address_that_is_not_tls_nor_this_machine_is_no_address() {
    for url in [
        "http://monitor.example.invalid",
        "https:/monitor.example.invalid",
        "http://127.0.0.1.evil.example.invalid",
        "http://localhost.evil.example.invalid",
        "ftp://127.0.0.1",
    ] {
        let h = Harness::start();
        let marks = h.state.join("asked");
        recorder(&h, "journalctl", &marks, KLOG_QUIET);
        h.route.shop(false);
        let other = h.alarm_url(url);
        let out = h.run_extra(&other, &["sentinel", "--role", "nezopt"]);
        let printed = h.text(&out);
        assert!(out.status.success(), "{url}: {printed}");
        assert_eq!(
            printed.matches("is neither a TLS address").count(),
            1,
            "{url}: {printed}"
        );
        assert_eq!(h.route.count(), 0, "{url}: a call went to the fixture");
        assert!(
            !asked(&marks).contains("--since=-15min"),
            "{url}: a probe ran: {marks:?}"
        );
        assert!(
            !h.state.join("alarms.json").exists(),
            "{url}: a queue was written"
        );
    }
}

#[test]
fn a_child_that_never_answers_is_cut_off_by_the_run_budget() {
    let h = Harness::start();
    stamp(&h.state, "pi-health.stamp", chrono::Utc::now().timestamp());
    h.standin(
        "journalctl",
        "case \"$*\" in *--since=-15min*) exec sleep 600;; esac\necho standin-kernel-9131 quiet",
    );
    let started = Instant::now();
    let out = h.run(&["sentinel", "--role", "nezopt"]);
    let took = started.elapsed();
    assert!(out.status.success(), "{}", h.text(&out));
    assert!(
        took <= Duration::from_secs(25),
        "the alarms of one run took {took:?}"
    );
    assert!(
        h.text(&out).contains("kernel log"),
        "a command that had to be killed is no answer: {}",
        h.text(&out)
    );
    assert_eq!(
        said(&h, "disk.main"),
        Vec::<String>::new(),
        "a probe that was cut off says nothing about the disk"
    );
}

#[test]
fn a_state_file_held_by_another_process_ends_only_the_alarm_part() {
    let h = Harness::start();
    h.route.shop(false);
    let held = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(h.state.join("alarms.lock"))
        .unwrap();
    assert_eq!(unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) }, 0);
    let started = Instant::now();
    let out = h.run(&["pi-health"]);
    let took = started.elapsed();
    drop(held);
    let printed = h.text(&out);
    assert!(out.status.success(), "{printed}");
    assert!(
        took <= Duration::from_secs(25),
        "the run waited {took:?} for the state file"
    );
    assert!(printed.contains("alarm: state"), "{printed}");
    assert_eq!(
        h.route.count(),
        0,
        "nothing was sent while the state was held"
    );
    assert!(
        !h.state.join("alarms.json").exists(),
        "and no queue was written"
    );
    assert!(!h.state.join("pi-health.stamp").exists());
    // The same program does its alarm work as soon as the file is free again.
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    assert_eq!(
        h.route.sent(),
        [("shop.down".to_string(), "fault".to_string())]
    );
}

#[test]
fn a_redirect_is_not_followed() {
    let h = Harness::start();
    let other = Route::start();
    h.route
        .answer(vec![Answer::to(&other.base())], Answer::taken());
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    assert_eq!(h.route.count(), 1);
    assert_eq!(
        other.asks(),
        Vec::<String>::new(),
        "the redirect target received no request at all"
    );
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "a redirect is not an answer: the message is kept"
    );
    std::thread::sleep(Duration::from_millis(1_200));
    let out = h.run(&["pi-health"]);
    assert!(
        h.text(&out).contains("alarm: shop.down fault delivered"),
        "{}",
        h.text(&out)
    );
    assert_eq!(
        other.asks(),
        Vec::<String>::new(),
        "and still no request went to that address"
    );
    assert_eq!(h.pending(), []);
}

#[test]
fn the_shop_is_the_first_message_the_route_is_asked_for() {
    let h = Harness::start();
    h.route.answer(Vec::new(), Answer::with(502));
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    assert_eq!(
        h.route.sent(),
        [("shop.down".to_string(), "fault".to_string())],
        "the second run is the first try of the shop"
    );
    h.standin(
        "journalctl",
        "echo 'standin-kernel-9131 EXT4-fs error (device sdb1)'",
    );
    std::thread::sleep(Duration::from_millis(1_200));
    h.route.clear();
    h.run(&["sentinel", "--role", "nezopt"]);
    assert_eq!(
        h.route.sent(),
        [
            ("shop.down".to_string(), "fault".to_string()),
            ("disk.main".to_string(), "fault".to_string())
        ],
        "the shop is said before the disk"
    );
}

#[test]
fn a_web_server_destination_that_is_not_plain_is_a_dead_check() {
    for dest in [
        "-oProxyCommand=sh".to_string(),
        "web server.example.invalid".to_string(),
        "web\tserver".to_string(),
        "web\u{1}server".to_string(),
    ] {
        let h = Harness::start();
        let marks = h.state.join("asked");
        recorder(
            &h,
            "ssh",
            &marks,
            "echo pokoin-ops-mounts\necho '/dev/sdb1 /mnt/standin ext4 rw 0 0'\necho pokoin-ops-klog\necho standin-kernel-9131 quiet",
        );
        stamp(&h.state, "pi-health.stamp", chrono::Utc::now().timestamp());
        let bad = vec![("POKOIN_PI_SSH".to_string(), dest.clone())];
        let mut printed = String::new();
        for _ in 0..3 {
            let out = h.run_extra(&bad, &["sentinel", "--role", "nezopt"]);
            assert!(out.status.success(), "{dest:?}: {}", h.text(&out));
            printed.push_str(&h.text(&out));
        }
        assert!(
            !asked(&marks).contains("pokoin-ops-mounts"),
            "{dest:?} was still asked: {marks:?}"
        );
        assert_eq!(
            said(&h, "checks.web-disk"),
            ["fault".to_string()],
            "{dest:?} is a check that cannot run: {printed}"
        );
        assert!(
            h.route.sent().iter().all(|(key, _)| key != "disk.web"),
            "{dest:?}: a question that was never asked says nothing about a disk"
        );
    }
}
