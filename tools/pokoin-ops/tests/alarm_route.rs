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
/// The stand-in `docker` by default: the container list of both groups, every one of them running.
/// Any other call of it is answered with nothing and success, as it was before.
const DOCKER_RUNNING: &str = "[ \"$1 $2 $3\" = \"ps -a --format\" ] && printf '%s\\trunning\\n' pokoin-marketplace-postgres-15t pokoin-k3s cardrails-postgres cardrails-api\nexit 0";
/// The ping key and the slug prefix pinned to the stand-in dead-man check. Invented values: a real
/// account is never reached, and the slug is the one of the sender.
const PING_KEY: &str = "marker-ping-key-8823";
const SLUG_PREFIX: &str = "nezopt-";
/// The short message a refused fault is replaced by: the constants of the program, written here so
/// that a test says what the phone would show.
const REFUSED_TITLE: &str = "A fault was reported";
const REFUSED_TEXT: &str = "The operations checks found a fault and its full message was refused. \
                           Look at the main server.";
/// The reason a ping of the sender names when the operations checks could not say a fault: the
/// constant of the program, written here so that a test says what the ping carries.
const PING_REFUSED: &str = "the operations checks could not say a fault";
/// How a check starts the sender, the arguments a stand-in `systemctl` is asked for.
const SENDER_START: &str = "--user --no-block start pokoin-alarm-send.service";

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

/// The stand-in route. It records every alarm call and stands for the health check of the shop and
/// of CardRails, so no probe of a run can reach an address that is not this one.
struct Route {
    port: u16,
    alarms: Arc<Mutex<Vec<(String, String, String)>>>,
    /// Every path it was asked for, the health check included: what a probe would look like.
    asked: Arc<Mutex<Vec<String>>>,
    script: Arc<Mutex<VecDeque<Answer>>>,
    fallback: Arc<Mutex<Answer>>,
    shop_ok: Arc<AtomicBool>,
    /// What the stand-in answers the CardRails health check with. Good by default.
    cardrails: Arc<Mutex<Answer>>,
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
            cardrails: Arc::new(Mutex::new(Answer::with(200))),
            pause: Arc::new(Mutex::new(Duration::ZERO)),
        };
        let (alarms, asked, script, fallback, shop_ok, cardrails, pause) = (
            route.alarms.clone(),
            route.asked.clone(),
            route.script.clone(),
            route.fallback.clone(),
            route.shop_ok.clone(),
            route.cardrails.clone(),
            route.pause.clone(),
        );
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let (alarms, asked, script, fallback, shop_ok, cardrails, pause) = (
                    alarms.clone(),
                    asked.clone(),
                    script.clone(),
                    fallback.clone(),
                    shop_ok.clone(),
                    cardrails.clone(),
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
                    // The health check of CardRails: the answer the test chose, whatever it is.
                    if path.starts_with("/cardrails") {
                        let next = cardrails.lock().unwrap().clone();
                        reply(
                            &mut stream,
                            next.status,
                            "Answer",
                            next.retry_after.as_deref(),
                            next.location.as_deref(),
                            "{}",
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

    /// The health check of CardRails answers (200) or does not (503).
    fn cardrails(&self, ok: bool) {
        *self.cardrails.lock().unwrap() = Answer::with(if ok { 200 } else { 503 });
    }

    /// The same with the answer of the test's own: only a 200 is CardRails answering.
    fn cardrails_answer(&self, answer: Answer) {
        *self.cardrails.lock().unwrap() = answer;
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

/// The dead-man check of the sender: it records every ping it is asked for, the path and the body,
/// and answers every one. No real account is behind it.
struct Deadman {
    port: u16,
    pings: Arc<Mutex<Vec<(String, String)>>>,
}

impl Deadman {
    fn start() -> Deadman {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let pings = Arc::new(Mutex::new(Vec::new()));
        let shared = pings.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                    let Some((path, _, body)) = read_request(&mut stream) else {
                        return;
                    };
                    shared.lock().unwrap().push((path, body));
                    reply(&mut stream, 200, "OK", None, None, "OK");
                });
            }
        });
        Deadman { port, pings }
    }

    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Every ping, oldest first: the path it was asked for and the body it carried.
    fn pings(&self) -> Vec<(String, String)> {
        self.pings.lock().unwrap().clone()
    }

    /// The body of every ping, oldest first.
    fn bodies(&self) -> Vec<String> {
        self.pings().into_iter().map(|(_, body)| body).collect()
    }

    /// What every ping asked for: `fail` for a failure, `ok` for a success.
    fn kinds(&self) -> Vec<String> {
        self.pings()
            .into_iter()
            .map(|(path, _)| {
                if path.contains("/fail") {
                    "fail".to_string()
                } else {
                    "ok".to_string()
                }
            })
            .collect()
    }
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
        let h = Harness {
            home,
            route: Route::start(),
            bin,
            state,
            up: open_port(),
            down: closed_port(),
            age: uptime().clamp(120.0, 600.0) as i64,
        };
        std::fs::create_dir_all(h.credential_dir()).unwrap();
        std::fs::write(h.credential_file(), format!("{TOKEN_MARK}\n")).unwrap();
        h.standin("systemctl", "exit 0");
        h.standin("docker", DOCKER_RUNNING);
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

    /// The stand-in `docker` answers a container list with exactly these rows, name and state. A
    /// container that is not among them is not there at all.
    fn docker_rows(&self, rows: &[(&str, &str)]) {
        let listed = rows
            .iter()
            .map(|(name, state)| format!("{name}\\t{state}"))
            .collect::<Vec<String>>()
            .join("\\n");
        self.standin("docker", &format!("printf '{listed}\\n'\nexit 0"));
    }

    /// Every container of both groups running, as the stand-in answers by default.
    fn containers_up(&self) {
        self.standin("docker", DOCKER_RUNNING);
    }

    /// The directory a unit's credentials are loaded into.
    fn credential_dir(&self) -> PathBuf {
        self.home.path().join("credentials")
    }

    /// The one credential of the alarm route, as the unit loads it.
    fn credential_file(&self) -> PathBuf {
        self.credential_dir().join("monitor.token")
    }

    /// The settings that point a run at that directory. `alarm-send` and `alarm-test` are the only
    /// runs that read the credential, so they are the only ones given this, and no check ever is.
    fn credential(&self) -> Vec<(String, String)> {
        vec![(
            "CREDENTIALS_DIRECTORY".to_string(),
            self.credential_dir().display().to_string(),
        )]
    }

    /// The same, with the settings a run pins of its own.
    fn with_credential(&self, extra: &[(String, String)]) -> Vec<(String, String)> {
        let mut envs = self.credential();
        for (key, value) in extra {
            envs.retain(|(k, _)| k != key);
            envs.push((key.clone(), value.clone()));
        }
        envs
    }

    fn envs(&self) -> Vec<(String, String)> {
        let closed = format!("http://127.0.0.1:{}", self.down);
        [
            ("HOME", self.home.path().display().to_string()),
            ("PATH", format!("{}:/usr/bin:/bin", self.bin.display())),
            ("POKOIN_OPS_STATE_DIR", self.state.display().to_string()),
            ("POKOIN_OPS_ALARM_URL", self.route.base()),
            (
                "POKOIN_UPTIME_HEALTH_URL",
                format!("{}/healthz", self.route.base()),
            ),
            (
                "POKOIN_CARDRAILS_HEALTH_URL",
                format!("{}/cardrails/healthz", self.route.base()),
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

    /// A program started in the background, whose output is thrown away.
    fn spawn(&self, args: &[&str]) -> std::process::Child {
        self.spawn_extra(&[], args)
    }

    /// The same, with settings of its own.
    fn spawn_extra(&self, extra: &[(String, String)], args: &[&str]) -> std::process::Child {
        Command::new(env!("CARGO_BIN_EXE_pokoin-ops"))
            .env_clear()
            .envs(self.with(extra))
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

    /// The settings that pin the dead-man ping of the sender to a stand-in: an invented key, the
    /// stand-in's own address, and the prefix of the slug.
    fn pinged(&self, deadman: &Deadman) -> Vec<(String, String)> {
        vec![
            ("POKOIN_HC_PING_KEY".to_string(), PING_KEY.to_string()),
            ("POKOIN_HC_PING_BASE".to_string(), deadman.base()),
            ("POKOIN_HC_SLUG_PREFIX".to_string(), SLUG_PREFIX.to_string()),
        ]
    }

    /// The queue file as it stands. A test that changes it needs it to be there.
    fn queue_of(&self) -> serde_json::Value {
        let path = self.state.join("alarms.json");
        serde_json::from_str(&std::fs::read_to_string(&path).expect("the queue is written"))
            .expect("the queue is JSON")
    }

    /// The hold a 401 put on every key.
    fn auth_hold(&self) -> i64 {
        self.queue_of()["auth_hold"].as_i64().unwrap_or_default()
    }

    /// One queued message of one key, as the file holds it.
    fn queued(&self, key: &str, n: usize) -> serde_json::Value {
        self.queue_of()["faults"][key]["pending"][n].clone()
    }

    /// The message a sender has in flight, as the file holds it.
    fn inflight(&self, key: &str) -> serde_json::Value {
        self.queue_of()["faults"][key]["inflight"].clone()
    }

    /// Puts one queued message back in time, so that a test does not wait for the ten minutes a
    /// fault the route was never told about may wait.
    fn queue_older(&self, key: &str, n: usize, ago: i64) {
        let mut q = self.queue_of();
        q["faults"][key]["pending"][n]["queued_at"] =
            serde_json::json!(chrono::Utc::now().timestamp() - ago);
        self.replace_queue(&q);
    }

    /// Puts back in time the moment a detector first saw what it is watching: a test does not wait
    /// for the five minutes a stopped container has to be stopped for.
    fn seen_since(&self, key: &str, ago: i64) {
        let mut q = self.queue_of();
        q["counters"][key] = serde_json::json!({
            "streak": q["counters"][key]["streak"].as_u64().unwrap_or_default(),
            "since": chrono::Utc::now().timestamp() - ago,
            "cause": q["counters"][key]["cause"].as_u64().unwrap_or_default(),
        });
        self.replace_queue(&q);
    }

    /// Ends the hold a 401 put on every key, the way the passing of time would.
    fn hold_ended(&self) {
        let mut q = self.queue_of();
        q["auth_hold"] = serde_json::json!(chrono::Utc::now().timestamp() - 1);
        self.replace_queue(&q);
    }

    fn replace_queue(&self, q: &serde_json::Value) {
        std::fs::write(
            self.state.join("alarms.json"),
            serde_json::to_vec_pretty(q).unwrap(),
        )
        .unwrap();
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

/// Waits for `what` to hold, so that a test does not race the program it drives.
fn wait_for(why: &str, mut what: impl FnMut() -> bool) {
    let stop = Instant::now() + Duration::from_secs(20);
    while !what() {
        assert!(Instant::now() < stop, "waited for {why}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A ping names its reason and nothing else: no token, no key of a fault, no title and no text.
fn assert_ping_holds_nothing(h: &Harness, deadman: &Deadman) {
    for (path, body) in deadman.pings() {
        for banned in [TOKEN_MARK, "shop.down", "disk.main", "127.0.0.1", "standin"] {
            assert!(
                !path.contains(banned),
                "the ping path {path:?} carries {banned:?}"
            );
            assert!(
                !body.contains(banned),
                "the ping body {body:?} carries {banned:?}"
            );
        }
        for word in h.route.words().into_iter().filter(|w| !w.is_empty()) {
            assert!(
                !body.contains(&word),
                "the ping body {body:?} carries the alarm text {word:?}"
            );
        }
    }
}

#[test]
fn the_shop_fault_goes_out_once_and_its_end_once() {
    let h = Harness::start();
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 0, "one failed run is a blip");
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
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
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 1);
    // The first good run ends it, once.
    h.route.shop(true);
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent()[1..],
        [("shop.down".to_string(), "over".to_string())]
    );
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 2, "an ended fault says nothing more");
    assert_eq!(h.pending(), []);
    assert_said_nothing_of_the_fixture(&h);
    assert_nothing_twice(&h);
}

#[test]
fn a_cardrails_outage_needs_three_runs_and_ends_at_the_first_good_one() {
    let h = Harness::start();
    h.route.cardrails(false);
    for n in 1..=2 {
        h.run(&["pi-health"]);
        h.run_extra(&h.credential(), &["alarm-send"]);
        assert_eq!(h.route.count(), 0, "run {n} of three is a blip");
    }
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent(),
        [("cardrails.down".to_string(), "fault".to_string())]
    );
    // The outage goes on, and the fault is not repeated.
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 1);
    // The first good answer ends it, once.
    h.route.cardrails(true);
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent()[1..],
        [("cardrails.down".to_string(), "over".to_string())]
    );
    h.route.cardrails(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.count(),
        2,
        "two bad answers behind the end are a blip again"
    );
    assert_eq!(
        said(&h, "shop.down"),
        Vec::<String>::new(),
        "the shop of the same run says nothing"
    );
    assert_eq!(h.pending(), []);
    assert_said_nothing_of_the_fixture(&h);
    assert_nothing_twice(&h);
}

/// Only the code decides: a 204, a 503, a 302 and a redirect all of them are not CardRails
/// answering, and the address a redirect points to is never asked.
#[test]
fn only_an_answer_of_200_is_cardrails_answering() {
    let target = Route::start();
    let away = format!("{}/cardrails/healthz", target.base());
    for answer in [
        Answer::with(204),
        Answer::with(503),
        Answer::with(302),
        Answer::to(&away),
    ] {
        let code = answer.status;
        let h = Harness::start();
        h.route.cardrails_answer(answer);
        for _ in 0..3 {
            h.run(&["pi-health"]);
        }
        h.run_extra(&h.credential(), &["alarm-send"]);
        assert_eq!(
            h.route.sent(),
            [("cardrails.down".to_string(), "fault".to_string())],
            "an answer of {code} is CardRails not answering"
        );
        // 200 is: the run after it ends the fault.
        h.route.cardrails(true);
        h.run(&["pi-health"]);
        h.run_extra(&h.credential(), &["alarm-send"]);
        assert_eq!(
            h.route.sent()[1..],
            [("cardrails.down".to_string(), "over".to_string())],
            "an answer of 200 is CardRails answering"
        );
        assert_said_nothing_of_the_fixture(&h);
    }
    assert_eq!(
        target.asks(),
        Vec::<String>::new(),
        "the address a redirect points to was never asked"
    );
}

#[test]
fn a_stopped_part_of_the_shop_is_said_once_and_ends_when_the_group_is_whole_again() {
    let h = Harness::start();
    // The overflow node of the shop is restarting; everything of CardRails runs.
    h.docker_rows(&[
        ("pokoin-marketplace-postgres-15t", "running"),
        ("pokoin-k3s", "restarting"),
        ("cardrails-postgres", "running"),
        ("cardrails-api", "running"),
    ]);
    h.run(&["pi-health"]);
    h.seen_since("containers.shop", 301);
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent(),
        [("containers.shop".to_string(), "fault".to_string())]
    );
    assert_eq!(
        said(&h, "containers.cardrails"),
        Vec::<String>::new(),
        "the group that runs says nothing of its own"
    );
    assert_eq!(
        said(&h, "checks.containers"),
        Vec::<String>::new(),
        "a list that came in is not a dead check"
    );
    // Gone from the list is the same fault, and it is not said twice.
    h.docker_rows(&[
        ("pokoin-marketplace-postgres-15t", "running"),
        ("cardrails-postgres", "running"),
        ("cardrails-api", "running"),
    ]);
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 1);
    // The whole group in the list again ends it, once.
    h.containers_up();
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent()[1..],
        [("containers.shop".to_string(), "over".to_string())]
    );
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 2, "an ended fault says nothing more");
    assert_eq!(h.pending(), []);
    assert_said_nothing_of_the_fixture(&h);
    assert_nothing_twice(&h);
}

/// The list is the one ask both groups come out of: a CardRails-only outage is the other key, and
/// never a second word about the shop.
#[test]
fn a_stopped_part_of_cardrails_is_a_fault_of_the_other_key() {
    let h = Harness::start();
    h.docker_rows(&[
        ("pokoin-marketplace-postgres-15t", "running"),
        ("pokoin-k3s", "running"),
        ("cardrails-api", "paused"),
    ]);
    h.run(&["pi-health"]);
    h.seen_since("containers.cardrails", 301);
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent(),
        [("containers.cardrails".to_string(), "fault".to_string())]
    );
    assert_eq!(
        said(&h, "containers.shop"),
        Vec::<String>::new(),
        "the shop runs, so it says nothing"
    );
    h.containers_up();
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent()[1..],
        [("containers.cardrails".to_string(), "over".to_string())]
    );
    assert_said_nothing_of_the_fixture(&h);
    assert_nothing_twice(&h);
}

/// A `docker` that never answers is killed at its own limit: the run still finishes, still writes
/// its result, and says nothing about either group. The third such run is the dead check.
#[test]
fn a_container_list_that_never_answers_is_a_dead_check_and_still_a_result() {
    let h = Harness::start();
    stamp(&h.state, "sentinel.stamp", chrono::Utc::now().timestamp());
    h.standin(
        "docker",
        "case \"$1 $2 $3\" in \"ps -a --format\") exec sleep 600;; esac\nexit 0",
    );
    for n in 1..=2 {
        let started = Instant::now();
        let out = h.run(&["pi-health"]);
        let took = started.elapsed();
        assert!(out.status.success(), "{}", h.text(&out));
        assert!(
            took <= Duration::from_secs(25),
            "one run spent {took:?} on its alarms"
        );
        h.run_extra(&h.credential(), &["alarm-send"]);
        assert_eq!(
            said(&h, "checks.containers"),
            Vec::<String>::new(),
            "run {n} of three of a dead check is not a fault"
        );
    }
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(said(&h, "checks.containers"), ["fault".to_string()]);
    assert!(
        h.state.join("pi-health.stamp").exists(),
        "a child that had to be killed still leaves the run its result"
    );
    for key in ["containers.shop", "containers.cardrails"] {
        assert_eq!(
            said(&h, key),
            Vec::<String>::new(),
            "a list that never came says nothing about {key}"
        );
    }
    // The list coming back ends the fault of the check.
    h.containers_up();
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        said(&h, "checks.containers"),
        ["fault".to_string(), "over".to_string()]
    );
    assert_said_nothing_of_the_fixture(&h);
    assert_nothing_twice(&h);
}

/// A dry run of the probe says what the queue owes and changes nothing at all: no write, no start
/// of the sender, no ask of the route.
#[test]
fn a_dry_run_of_the_probe_changes_nothing_at_all() {
    let h = Harness::start();
    let marks = h.state.join("asked");
    recorder(&h, "systemctl", &marks, "exit 0");
    h.route.cardrails(false);
    for _ in 0..3 {
        h.run(&["pi-health"]);
    }
    assert_eq!(h.route.count(), 0, "a check sends nothing itself");
    let mut owed = h.pending();
    owed.sort();
    assert_eq!(
        owed,
        [("cardrails.down".to_string(), "fault".to_string())],
        "the three runs opened it"
    );
    let queue = std::fs::read(h.state.join("alarms.json")).unwrap();
    let started = asked(&marks).matches(SENDER_START).count();
    let dry = vec![("POKOIN_OPS_DRY_RUN".to_string(), "1".to_string())];
    let out = h.run_extra(&dry, &["pi-health"]);
    let printed = h.text(&out);
    assert!(out.status.success(), "{printed}");
    assert!(
        printed.contains("[dry-run alarm] fault cardrails.down:"),
        "{printed}"
    );
    assert_eq!(
        std::fs::read(h.state.join("alarms.json")).unwrap(),
        queue,
        "a dry run rewrote the queue"
    );
    assert_eq!(
        asked(&marks).matches(SENDER_START).count(),
        started,
        "a dry run starts no sender: {printed}"
    );
    assert_eq!(h.route.count(), 0, "and asks the route nothing");
}

#[test]
fn one_machine_speaks_when_the_other_stops_and_starts() {
    let h = Harness::start();
    let gone = vec![(
        "POKOIN_PI_ADDR".to_string(),
        format!("127.0.0.1:{}", h.down),
    )];
    h.run_extra(&gone, &["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent(),
        [("machines.single".to_string(), "fault".to_string())]
    );
    h.run_extra(&gone, &["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 1, "the outage is not repeated");
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent()[1..],
        [("machines.single".to_string(), "over".to_string())]
    );
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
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
    h.run_extra(&h.credential(), &["alarm-send"]);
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
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(said(&h, "disk.web"), ["fault".to_string()]);
    h.run(&["sentinel", "--role", "nezopt"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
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
    h.run_extra(&h.credential(), &["alarm-send"]);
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
        h.run_extra(&h.credential(), &["alarm-send"]);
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
    h.run_extra(&h.credential(), &["alarm-send"]);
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
    h.run_extra(&h.credential(), &["alarm-send"]);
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
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent(),
        [("checks.sentinel".to_string(), "fault".to_string())]
    );
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 1, "one dead timer is said once");
    // A result of its own ends the fault.
    stamp(&h.state, "sentinel.stamp", chrono::Utc::now().timestamp());
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent()[1..],
        [("checks.sentinel".to_string(), "over".to_string())]
    );
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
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
    other.run_extra(&other.credential(), &["alarm-send"]);
    assert_eq!(said(&other, "checks.pi-health"), ["fault".to_string()]);
    assert_said_nothing_of_the_fixture(&other);
}

#[test]
fn a_push_that_cannot_be_made_is_a_failure_never_a_skip() {
    let h = Harness::start();
    h.route.shop(false);
    let dead_url = h.alarm_url(&format!("http://127.0.0.1:{}", closed_port()));
    // The first bad run is a blip; the second one is the fault that has to be delivered, and
    // the sender is the run that finds out it cannot be delivered.
    h.run_extra(&dead_url, &["pi-health"]);
    h.run_extra(&dead_url, &["pi-health"]);
    let out = h.run_extra(&h.with_credential(&dead_url), &["alarm-send"]);
    assert!(
        h.text(&out).contains("alarm: shop.down fault kept"),
        "{}",
        h.text(&out)
    );
    assert_eq!(h.route.count(), 0, "nothing reached the network");
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "the message stays queued"
    );
    let state = std::fs::read_to_string(h.state.join("alarms.json")).unwrap();
    assert!(!state.contains(TOKEN_MARK), "the token was written down");
}

#[test]
fn a_bad_gateway_keeps_the_message_and_the_retry_keeps_its_key() {
    let h = Harness::start();
    h.route.answer(vec![Answer::with(502)], Answer::taken());
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent(),
        [("shop.down".to_string(), "fault".to_string())]
    );
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())]
    );
    std::thread::sleep(Duration::from_millis(1_200));
    h.run_extra(&h.credential(), &["alarm-send"]);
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
    h2.run_extra(&h2.credential(), &["alarm-send"]);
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
    h.run_extra(&h.credential(), &["alarm-send"]);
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
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 2, "and then the same message goes out");
    assert_eq!(h.pending(), []);
}

#[test]
fn a_rejected_token_is_not_asked_again_for_five_minutes() {
    let h = Harness::start();
    h.route.answer(Vec::new(), Answer::with(401));
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 0, "one failed run is a blip");
    h.run(&["pi-health"]);
    let held = chrono::Utc::now().timestamp();
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 1);
    assert!(
        h.auth_hold() >= held + 290,
        "the hold is about five minutes, and it is one for every key"
    );
    for _ in 0..3 {
        h.run_extra(&h.credential(), &["alarm-send"]);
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
fn a_fault_the_route_rejects_is_replaced_and_never_dropped() {
    let h = Harness::start();
    h.route.answer(vec![Answer::with(400)], Answer::with(400));
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    let out = h.run_extra(&h.credential(), &["alarm-send"]);
    let printed = h.text(&out);
    // The fault went out, and so did the short message that takes its place: two calls, and no
    // third while its hour stands.
    assert_eq!(h.route.count(), 2, "a fault is never dropped");
    assert_eq!(
        h.route.sent(),
        [
            ("shop.down".to_string(), "fault".to_string()),
            ("shop.down".to_string(), "fault".to_string())
        ]
    );
    assert_eq!(text(&h.route.bodies()[1], "title"), REFUSED_TITLE);
    assert_eq!(text(&h.route.bodies()[1], "text"), REFUSED_TEXT);
    // One line for each refusal: the key and the status, and nothing of the message.
    assert_eq!(printed.matches("shop.down").count(), 2, "{printed}");
    assert!(printed.contains("400"), "{printed}");
    for word in h.route.words().into_iter().filter(|w| !w.is_empty()) {
        assert!(
            !printed.contains(&word),
            "the refusal line carries {word:?}"
        );
    }
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "the short message is kept"
    );
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 2, "its hour has not come");
}

#[test]
fn an_end_the_route_no_longer_has_is_still_the_end() {
    let h = Harness::start();
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent(),
        [("shop.down".to_string(), "fault".to_string())]
    );
    h.route.answer(vec![Answer::with(409)], Answer::taken());
    h.route.shop(true);
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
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
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 2);
}

#[test]
fn the_token_is_a_header_and_nowhere_else() {
    let h = Harness::start();
    h.route.shop(false);
    let first = h.run(&["pi-health"]);
    let second = h.run(&["pi-health"]);
    let third = h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.auths(), [format!("Bearer {TOKEN_MARK}")]);
    let printed = format!("{}{}{}", h.text(&first), h.text(&second), h.text(&third));
    assert!(!printed.contains(TOKEN_MARK), "the token was printed");
    assert!(
        h.queue().to_string().contains("shop.down"),
        "the queue holds the fault"
    );
    let copies: Vec<PathBuf> = walk(&h.state)
        .into_iter()
        .chain(walk(h.home.path()))
        .filter(|p| p.is_file())
        // The credential the unit loaded is the one place the token is, and no program wrote it.
        .filter(|p| p != &h.credential_file())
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
    h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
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
    // The route works again, and a check and a sender work on one queue at the same time. The
    // overlap is repeated: a queue both programs share must answer the same way every time.
    h.route.answer(Vec::new(), Answer::taken());
    h.route.hold(Duration::from_millis(60));
    std::thread::sleep(Duration::from_millis(1_200));
    for round in 1..=10 {
        h.route.clear();
        let mut one = h.spawn(&["pi-health"]);
        let mut two = h.spawn_extra(&h.credential(), &["alarm-send"]);
        let (first, second) = (one.wait(), two.wait());
        for (name, done) in [("pi-health", &first), ("alarm-send", &second)] {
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
    // The check makes no call at all, so a route that never answers holds up no check.
    let started = Instant::now();
    let out = h.run_extra(&extra, &["pi-health"]);
    let took = started.elapsed();
    assert!(out.status.success(), "{}", h.text(&out));
    assert!(
        took <= Duration::from_secs(30),
        "one run spent {took:?} on its alarms"
    );
    assert_eq!(
        h.route.count(),
        0,
        "a route that never answers was not asked by the check"
    );
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "and the message stays in the queue"
    );
}

/// The sender is the run that waits for a route that never answers, and one call of it is cut off
/// at its own limit. The fault then waits for the next second, so the run stops there and this
/// takes about 80 s.
#[test]
fn a_call_that_never_answers_is_cut_off_by_the_sender() {
    let h = Harness::start();
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    let extra = h.alarm_url(&format!("http://127.0.0.1:{}", silent_port()));
    let started = Instant::now();
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    let took = started.elapsed();
    assert!(
        h.text(&out).contains("alarm: shop.down fault kept"),
        "{}",
        h.text(&out)
    );
    assert!(
        took <= Duration::from_secs(240),
        "one sender run spent {took:?} on its alarms"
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
    // The sender of a dry run prints what it would send, and changes nothing at all.
    let dry = vec![("POKOIN_OPS_DRY_RUN".to_string(), "1".to_string())];
    let out = quiet.run_extra(&quiet.with_credential(&dry), &["alarm-send"]);
    assert!(out.status.success(), "{}", quiet.text(&out));
    assert!(
        quiet.text(&out).contains("[dry-run alarm] nothing to send"),
        "{}",
        quiet.text(&out)
    );
    assert_eq!(quiet.route.count(), 0, "and it asks the route nothing");
    assert!(
        !quiet.state.join("alarms.json").exists(),
        "a dry-run sender writes no queue"
    );
    assert!(
        !quiet.state.join("alarm-send.lock").exists(),
        "and takes no lock either"
    );
}

#[test]
fn the_test_command_sends_one_message_now() {
    let h = Harness::start();
    let out = h.run_extra(&h.credential(), &["alarm-test"]);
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
    assert!(!h
        .run_extra(&h.with_credential(&dead), &["alarm-test"])
        .status
        .success());
    h.route.answer(Vec::new(), Answer::with(502));
    assert!(!h
        .run_extra(&h.credential(), &["alarm-test"])
        .status
        .success());
    // No credential directory at all: the command names the credential that is missing and fails.
    let out = h.run(&["alarm-test"]);
    assert!(!out.status.success(), "{}", h.text(&out));
    assert!(
        h.text(&out).contains("monitor.token"),
        "the line names the credential: {}",
        h.text(&out)
    );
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
        recorder(&h, "docker", &marks, DOCKER_RUNNING);
        h.route.shop(false);
        h.route.cardrails(false);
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
        assert!(
            !h.route.asks().iter().any(|p| p.starts_with("/cardrails")),
            "{args:?} probed CardRails: {:?}",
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
            !marks.contains("ps -a --format"),
            "{args:?} listed the containers: {marks}"
        );
        assert!(
            !h.state.join("alarms.json").exists(),
            "{args:?} wrote a queue without an address"
        );
        assert!(
            !h.state.join(stamp).exists(),
            "{args:?} wrote a result it will never send"
        );
        // The sender of the same host does nothing at all either: no call, no file, no ping.
        let out = h.run_extra(&h.with_credential(&gone), &["alarm-send"]);
        assert!(out.status.success(), "{args:?}: {}", h.text(&out));
        assert_eq!(
            h.text(&out).trim(),
            "",
            "{args:?}: the sender said something"
        );
        assert_eq!(h.route.count(), 0, "{args:?} sent an alarm from the sender");
        assert!(
            !h.state.join("alarms.json").exists(),
            "{args:?}: the sender wrote a queue without an address"
        );
        assert!(
            !h.state.join("alarm-send.lock").exists(),
            "{args:?}: the sender took its lock without an address"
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
    // The same program does its alarm work as soon as the file is free again: it writes the queue
    // and the sender is the one that sends it.
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    assert_eq!(
        h.route.count(),
        0,
        "the checks that write the queue ask the route nothing"
    );
    h.run_extra(&h.credential(), &["alarm-send"]);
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
    assert_eq!(h.route.count(), 0, "the checks only write the queue");
    h.run_extra(&h.credential(), &["alarm-send"]);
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
    let out = h.run_extra(&h.credential(), &["alarm-send"]);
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
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "the second run is the first the shop is asked for, and the check only queues it"
    );
    h.standin(
        "journalctl",
        "echo 'standin-kernel-9131 EXT4-fs error (device sdb1)'",
    );
    h.run(&["sentinel", "--role", "nezopt"]);
    assert_eq!(
        h.route.count(),
        0,
        "a check writes the queue and starts the sender; it does not send"
    );
    h.run_extra(&h.credential(), &["alarm-send"]);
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
        h.run_extra(&h.credential(), &["alarm-send"]);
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

/// A check writes the queue and starts the sender, and sends nothing itself. A start that cannot
/// be made is one log line, and the message stays in the queue. A dry run starts nothing at all.
#[test]
fn a_check_starts_the_sender_and_sends_nothing_itself() {
    let h = Harness::start();
    let marks = h.state.join("asked");
    recorder(&h, "systemctl", &marks, "exit 0");
    h.route.shop(false);
    let out = h.run(&["pi-health"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(h.pending(), [], "one failed run is a blip");
    let out = h.run(&["pi-health"]);
    assert!(out.status.success(), "{}", h.text(&out));
    let recorded = asked(&marks);
    assert_eq!(
        recorded.matches(SENDER_START).count(),
        1,
        "the sender was started once: {recorded}"
    );
    assert!(
        recorded.ends_with(&format!("{SENDER_START}\n")),
        "the start of the sender is the last thing a check asks for: {recorded}"
    );
    assert_eq!(h.route.count(), 0, "the check sent nothing itself");
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "the queue holds the message"
    );
    assert!(
        h.state.join("alarms.json").exists(),
        "the check wrote the queue"
    );

    // A start that cannot be made is one line, and the queue keeps the message. The line is what
    // the command said on its standard error, so the stand-in says it there.
    let gone = Harness::start();
    let marks = gone.state.join("asked");
    recorder(
        &gone,
        "systemctl",
        &marks,
        "echo standin-systemctl-6612 refused >&2\nexit 1",
    );
    gone.route.shop(false);
    gone.run(&["pi-health"]);
    let out = gone.run(&["pi-health"]);
    assert!(out.status.success(), "{}", gone.text(&out));
    assert!(
        gone.text(&out).contains("standin-systemctl-6612 refused"),
        "{}",
        gone.text(&out)
    );
    assert_eq!(gone.route.count(), 0);
    assert_eq!(
        gone.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "the message stays when the sender cannot be started"
    );

    // A dry run writes nothing and starts nothing.
    let quiet = Harness::start();
    let marks = quiet.state.join("asked");
    recorder(&quiet, "systemctl", &marks, "exit 0");
    quiet.route.shop(false);
    let dry = vec![("POKOIN_OPS_DRY_RUN".to_string(), "1".to_string())];
    for _ in 0..2 {
        let out = quiet.run_extra(&dry, &["pi-health"]);
        assert!(out.status.success(), "{}", quiet.text(&out));
    }
    assert!(
        !asked(&marks).contains(SENDER_START),
        "a dry run starts no sender: {}",
        asked(&marks)
    );
    assert_eq!(quiet.route.count(), 0);
    assert!(
        !quiet.state.join("alarms.json").exists(),
        "a dry run writes no queue"
    );
}

/// One sender at a time. The second one finds the lock taken, says one line, exits 0, sends
/// nothing and pings nothing; the first one says everything the queue held.
#[test]
fn two_senders_at_once_send_nothing_twice() {
    let h = Harness::start();
    let deadman = Deadman::start();
    let pins = h.pinged(&deadman);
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
        "two faults are owed"
    );
    h.route.hold(Duration::from_secs(3));
    let mut first = h.spawn_extra(&h.with_credential(&pins), &["alarm-send"]);
    wait_for("the first sender to be in its call", || {
        h.route.count() == 1
    });
    let second = h.run_extra(&h.with_credential(&pins), &["alarm-send"]);
    assert!(second.status.success(), "{}", h.text(&second));
    assert!(
        h.text(&second).contains("another sender is running"),
        "{}",
        h.text(&second)
    );
    assert_eq!(h.route.count(), 1, "the second sender sent nothing");
    assert_eq!(
        deadman.pings().len(),
        0,
        "and a sender that sent nothing had no ping of its own"
    );
    assert!(first.wait().unwrap().success());
    assert_eq!(
        h.route.sent(),
        [
            ("shop.down".to_string(), "fault".to_string()),
            ("disk.main".to_string(), "fault".to_string())
        ],
        "the sender that had the lock said both"
    );
    assert_eq!(
        deadman.kinds(),
        ["ok".to_string()],
        "one ping, of the sender that ran"
    );
    assert_eq!(h.pending(), []);
    assert_nothing_twice(&h);
    assert_eq!(
        std::fs::metadata(h.state.join("alarm-send.lock"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600,
        "the sender's own lock is private"
    );
}

/// A check that runs while the sender is in a call of its own is still fast: it does not wait for
/// that call, and the sender that is already running picks the new message up in the same run.
#[test]
fn a_check_is_fast_while_the_sender_is_in_a_call() {
    let h = Harness::start();
    let hold = Duration::from_secs(10);
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    h.route.hold(hold);
    let mut sender = h.spawn_extra(&h.credential(), &["alarm-send"]);
    wait_for("the sender to be in its call", || h.route.count() == 1);
    h.standin(
        "journalctl",
        "echo 'standin-kernel-9131 EXT4-fs error (device sdb1)'",
    );
    let started = Instant::now();
    let out = h.run(&["sentinel", "--role", "nezopt"]);
    let took = started.elapsed();
    assert!(out.status.success(), "{}", h.text(&out));
    assert!(
        took < hold,
        "the check spent {took:?}, and one call of the sender takes {hold:?}"
    );
    assert!(
        h.pending()
            .contains(&("disk.main".to_string(), "fault".to_string())),
        "the queue holds the new fault: {:?}",
        h.pending()
    );
    assert!(sender.wait().unwrap().success());
    assert_eq!(
        h.route.sent(),
        [
            ("shop.down".to_string(), "fault".to_string()),
            ("disk.main".to_string(), "fault".to_string())
        ],
        "the sender that was already running said the new fault in the same run"
    );
    assert_eq!(h.pending(), []);
    assert_nothing_twice(&h);
}

/// A route that takes a minute to answer is not cut off: one call may take 75 s, and the run that
/// holds it has 240 s. A check that runs while the sender waits is still fast, and the sender says
/// the new fault in the same run. This waits for the real answer and takes about 80 s.
#[test]
fn an_answer_of_a_minute_is_not_cut_off() {
    let h = Harness::start();
    let hold = Duration::from_secs(70);
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    h.route.hold(hold);
    let started = Instant::now();
    let mut sender = h.spawn_extra(&h.credential(), &["alarm-send"]);
    wait_for("the sender to be in its call", || h.route.count() == 1);
    h.standin(
        "journalctl",
        "echo 'standin-kernel-9131 EXT4-fs error (device sdb1)'",
    );
    let checked = Instant::now();
    let out = h.run(&["sentinel", "--role", "nezopt"]);
    let took = checked.elapsed();
    assert!(out.status.success(), "{}", h.text(&out));
    assert!(
        took < Duration::from_secs(30),
        "the check spent {took:?}, and one call of the sender takes {hold:?}"
    );
    assert!(
        h.pending()
            .contains(&("disk.main".to_string(), "fault".to_string())),
        "the queue holds the new fault: {:?}",
        h.pending()
    );
    // The first call is already asleep for the whole hold, so from here on a call answers at once
    // and the run waits for one slow answer and not for a second one.
    h.route.hold(Duration::ZERO);
    assert!(sender.wait().unwrap().success());
    let spent = started.elapsed();
    assert!(spent >= hold, "the answer was not waited for: {spent:?}");
    assert!(
        spent <= Duration::from_secs(240),
        "the run spent {spent:?} on its calls"
    );
    assert_eq!(
        h.route.sent(),
        [
            ("shop.down".to_string(), "fault".to_string()),
            ("disk.main".to_string(), "fault".to_string())
        ],
        "the sender that was already running said the new fault in the same run"
    );
    assert_eq!(h.pending(), []);
}

/// A key that owes a fault goes before every key that owes only an end, whatever their names.
#[test]
fn a_fault_of_one_key_comes_before_the_end_of_another() {
    let h = Harness::start();
    h.standin(
        "ssh",
        "echo pokoin-ops-mounts\necho '/dev/sdb1 /mnt/standin ext4 rw 0 0'\necho pokoin-ops-klog\necho pokoin-ops-klog-no",
    );
    stamp(&h.state, "pi-health.stamp", chrono::Utc::now().timestamp());
    for _ in 0..3 {
        h.run(&["sentinel", "--role", "nezopt"]);
    }
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(said(&h, "checks.web-disk"), ["fault".to_string()]);
    // The check can run again: that key owes an end, and the end has not gone out yet.
    h.ssh_healthy();
    h.run(&["sentinel", "--role", "nezopt"]);
    assert_eq!(
        h.pending(),
        [("checks.web-disk".to_string(), "over".to_string())]
    );
    // A fault of another key, owed and never tried.
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    h.route.clear();
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(
        h.route.sent(),
        [
            ("shop.down".to_string(), "fault".to_string()),
            ("checks.web-disk".to_string(), "over".to_string())
        ],
        "the fault of one key comes before the end of another"
    );
    assert_eq!(h.pending(), []);
    assert_nothing_twice(&h);
}

/// A fault the route refuses holds up no other key: the run goes on, and the key that was never
/// tried goes before the short message the refusal left behind.
#[test]
fn a_fault_the_route_refuses_does_not_hold_up_the_next_key() {
    let h = Harness::start();
    h.route.answer(vec![Answer::with(400)], Answer::taken());
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    h.standin(
        "journalctl",
        "echo 'standin-kernel-9131 EXT4-fs error (device sdb1)'",
    );
    h.run(&["sentinel", "--role", "nezopt"]);
    let out = h.run_extra(&h.credential(), &["alarm-send"]);
    let printed = h.text(&out);
    assert!(out.status.success(), "{printed}");
    assert_eq!(
        h.route.sent(),
        [
            ("shop.down".to_string(), "fault".to_string()),
            ("disk.main".to_string(), "fault".to_string()),
            ("shop.down".to_string(), "fault".to_string())
        ],
        "the refusal of one key holds up no other"
    );
    assert_eq!(text(&h.route.bodies()[2], "title"), REFUSED_TITLE);
    assert_eq!(text(&h.route.bodies()[2], "text"), REFUSED_TEXT);
    // One line for the refusal: the key, the kind and the status, and nothing of the message.
    assert_eq!(
        printed
            .matches("alarm: shop.down fault refused: HTTP 400")
            .count(),
        1,
        "{printed}"
    );
    for word in h.route.words().into_iter().filter(|w| !w.is_empty()) {
        assert!(
            !printed.contains(&word),
            "the refusal line carries {word:?}"
        );
    }
    assert_eq!(h.pending(), [], "the short message reached the route");
}

/// Keys that get no answer do not keep the others waiting: one run asks every key once, and the
/// shop first.
#[test]
fn keys_that_get_no_answer_do_not_hold_up_the_others() {
    let h = Harness::start();
    stamp(
        &h.state,
        "sentinel.stamp",
        chrono::Utc::now().timestamp() - 100_000,
    );
    h.route.shop(false);
    let gone = vec![(
        "POKOIN_PI_ADDR".to_string(),
        format!("127.0.0.1:{}", h.down),
    )];
    h.run_extra(&gone, &["pi-health"]);
    h.run_extra(&gone, &["pi-health"]);
    h.standin(
        "journalctl",
        "echo 'standin-kernel-9131 EXT4-fs error (device sdb1)'",
    );
    h.run(&["sentinel", "--role", "nezopt"]);
    h.route.answer(Vec::new(), Answer::after("60"));
    let out = h.run_extra(&h.credential(), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(h.route.count(), 4, "one call each for the four keys");
    assert_eq!(h.route.sent()[0].0, "shop.down", "the shop is asked first");
    let mut keys: Vec<String> = h.route.sent().into_iter().map(|(k, _)| k).collect();
    keys.sort();
    keys.dedup();
    assert_eq!(
        keys,
        [
            "checks.sentinel".to_string(),
            "disk.main".to_string(),
            "machines.single".to_string(),
            "shop.down".to_string()
        ],
        "three keys that get no answer do not keep the fourth waiting"
    );
    assert_eq!(h.pending().len(), 4, "every key keeps its message");
    let now = chrono::Utc::now().timestamp();
    for key in keys {
        assert!(
            h.next_try(&key) >= now + 55,
            "{key} waits the minute the route asked for"
        );
    }
}

/// An end the route was never told about is undone by the fault that follows it. An end it was
/// asked about stays, and the fault that begins behind it is queued after it.
#[test]
fn an_end_is_undone_only_when_it_was_never_tried() {
    let damaged = "echo 'standin-kernel-9131 EXT4-fs error (device sdb1)'";
    let h = Harness::start();
    h.standin("journalctl", damaged);
    h.run(&["sentinel", "--role", "nezopt"]);
    h.standin("journalctl", KLOG_QUIET);
    h.run(&["sentinel", "--role", "nezopt"]);
    assert_eq!(
        h.pending(),
        [
            ("disk.main".to_string(), "fault".to_string()),
            ("disk.main".to_string(), "over".to_string())
        ]
    );
    h.standin("journalctl", damaged);
    h.run(&["sentinel", "--role", "nezopt"]);
    assert_eq!(
        h.pending(),
        [("disk.main".to_string(), "fault".to_string())],
        "the end that never went out is undone"
    );
    assert_eq!(h.route.count(), 0, "and no check sent anything");

    let h2 = Harness::start();
    h2.route.shop(false);
    h2.run(&["pi-health"]);
    h2.run(&["pi-health"]);
    h2.run_extra(&h2.credential(), &["alarm-send"]);
    assert_eq!(h2.route.count(), 1);
    h2.route.answer(vec![Answer::with(502)], Answer::taken());
    h2.route.shop(true);
    h2.run(&["pi-health"]);
    h2.run_extra(&h2.credential(), &["alarm-send"]);
    assert_eq!(h2.route.count(), 2, "the end was asked for and not taken");
    h2.route.shop(false);
    h2.run(&["pi-health"]);
    h2.run(&["pi-health"]);
    assert_eq!(
        h2.pending(),
        [
            ("shop.down".to_string(), "over".to_string()),
            ("shop.down".to_string(), "fault".to_string())
        ],
        "the end that was tried stays, and the fault goes behind it"
    );
    assert!(
        h2.queued("shop.down", 0)["tried"]
            .as_i64()
            .unwrap_or_default()
            > 0,
        "what was tried is written before the call"
    );
    assert_eq!(
        h2.queued("shop.down", 1)["tried"]
            .as_i64()
            .unwrap_or_default(),
        0,
        "the new fault was never tried"
    );
    // One key keeps the order its messages were queued in: the retry time of the call that was
    // not taken is over, and the run that follows asks for both.
    let mut q = h2.queue_of();
    q["faults"]["shop.down"]["next_try"] = serde_json::json!(0);
    h2.replace_queue(&q);
    h2.run_extra(&h2.credential(), &["alarm-send"]);
    assert_eq!(
        h2.route.sent()[1..],
        [
            ("shop.down".to_string(), "over".to_string()),
            ("shop.down".to_string(), "over".to_string()),
            ("shop.down".to_string(), "fault".to_string())
        ],
        "the end goes before the fault that began after it"
    );
    // The end the route did not answer is asked again, word for word.
    let bodies = h2.route.bodies();
    assert_eq!(bodies[1], bodies[2], "the same end, as it was queued");
    assert_eq!(h2.pending(), []);
}

/// A claim found at the start of a run comes from a sender that died: it is given back at once,
/// with no wait, and the run that finds it is the one that sends it.
#[test]
fn a_sender_that_died_gives_its_claim_back_at_once() {
    let h = Harness::start();
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    h.run_extra(&h.credential(), &["alarm-send"]);
    assert_eq!(h.route.count(), 1);
    h.route.shop(true);
    h.run(&["pi-health"]);
    h.route.hold(Duration::from_secs(5));
    let mut sender = h.spawn_extra(&h.credential(), &["alarm-send"]);
    wait_for("the sender to be in its call", || h.route.count() == 2);
    sender.kill().unwrap();
    let _ = sender.wait();
    assert_eq!(
        text(&h.inflight("shop.down"), "kind"),
        "over",
        "the end was on its way"
    );
    assert!(
        h.inflight("shop.down")["tried"]
            .as_i64()
            .unwrap_or_default()
            > 0,
        "what was tried is written before the call"
    );
    h.route.hold(Duration::ZERO);
    let out = h.run_extra(&h.credential(), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(
        said(&h, "shop.down"),
        ["fault".to_string(), "over".to_string(), "over".to_string()],
        "the claim of the sender that died is given back and sent"
    );
    assert_eq!(h.pending(), []);
    // The end the sender died on is asked again, word for word: a message with no answer is
    // repeated until the route takes it.
    let bodies = h.route.bodies();
    assert_eq!(bodies[1], bodies[2], "the same end, as it was queued");
}

/// A rejected token costs one call, holds every key for five minutes, and the dead-man of the
/// sender says fail while it stands and ok once the route takes a message again.
#[test]
fn a_rejected_token_is_said_by_the_dead_man_of_the_sender() {
    let h = Harness::start();
    let deadman = Deadman::start();
    let extra = h.pinged(&deadman);
    h.route.answer(Vec::new(), Answer::with(401));
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(h.route.count(), 1, "one call, and the run ends");
    assert_eq!(
        deadman.kinds(),
        ["fail".to_string()],
        "the route refused the token"
    );
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "the message stays"
    );
    for _ in 0..2 {
        let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
        assert!(out.status.success(), "{}", h.text(&out));
    }
    assert_eq!(h.route.count(), 1, "no key is tried while the hold stands");
    assert_eq!(
        deadman.kinds(),
        ["fail".to_string(), "fail".to_string(), "fail".to_string()]
    );
    // The hold is over and the route takes the message: the dead-man says ok.
    h.route.answer(Vec::new(), Answer::taken());
    h.hold_ended();
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(h.route.count(), 2);
    assert_eq!(
        deadman.kinds(),
        [
            "fail".to_string(),
            "fail".to_string(),
            "fail".to_string(),
            "ok".to_string()
        ]
    );
    assert_ping_holds_nothing(&h, &deadman);
}

/// A credential that is not there means no call at all: nothing is lost, the dead-man is told,
/// and the message goes out as soon as it is there.
#[test]
fn a_credential_that_is_not_there_is_said_by_the_dead_man() {
    let h = Harness::start();
    let deadman = Deadman::start();
    let extra = h.pinged(&deadman);
    std::fs::remove_file(h.credential_file()).unwrap();
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert!(
        h.text(&out).contains("monitor.token is not readable"),
        "{}",
        h.text(&out)
    );
    assert_eq!(h.route.count(), 0, "no call was made at all");
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "nothing was lost"
    );
    assert_eq!(deadman.kinds(), ["fail".to_string()]);
    // The one line of the credential, and the directory it was looked for, are in no output.
    assert!(
        !h.text(&out).contains(TOKEN_MARK),
        "the run says nothing of the token"
    );
    assert!(
        !h.text(&out)
            .contains(&h.credential_dir().display().to_string()),
        "nor of where the credential was looked for"
    );
    std::fs::write(h.credential_file(), format!("{TOKEN_MARK}\n")).unwrap();
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(h.route.count(), 1, "the same message goes out");
    assert_eq!(deadman.kinds(), ["fail".to_string(), "ok".to_string()]);
    assert_ping_holds_nothing(&h, &deadman);
}

/// A credential with no line in it is the same failure, and so is a sender that was given no
/// directory at all: the queue stays, the dead-man is told, and the next run sends what is owed.
#[test]
fn a_credential_with_no_line_is_said_by_the_dead_man() {
    let h = Harness::start();
    let deadman = Deadman::start();
    let extra = h.pinged(&deadman);
    std::fs::write(h.credential_file(), "\n").unwrap();
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert!(
        h.text(&out).contains("monitor.token holds no token"),
        "{}",
        h.text(&out)
    );
    assert_eq!(h.route.count(), 0, "no call was made at all");
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "nothing was lost"
    );
    assert_eq!(deadman.kinds(), ["fail".to_string()]);
    // The directory the credential was looked for is in no output either.
    assert!(
        !h.text(&out)
            .contains(&h.credential_dir().display().to_string()),
        "the run does not say where it looked"
    );
    std::fs::write(h.credential_file(), format!("{TOKEN_MARK}\n")).unwrap();
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(h.route.count(), 1, "the same message goes out");
    assert_eq!(deadman.kinds(), ["fail".to_string(), "ok".to_string()]);
    assert_ping_holds_nothing(&h, &deadman);
}

/// The sender of a unit that does not load the credential: no directory at all, which is what the
/// program sees when the variable is not in its environment.
#[test]
fn no_credential_directory_is_said_by_the_dead_man() {
    let h = Harness::start();
    let deadman = Deadman::start();
    let extra = h.pinged(&deadman);
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    // The pinned ping and no credential directory: what a unit that does not load the credential
    // looks like from inside the program.
    let out = h.run_extra(&extra, &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert!(
        h.text(&out).contains("no credential directory"),
        "{}",
        h.text(&out)
    );
    assert_eq!(h.route.count(), 0, "no call was made at all");
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "nothing was lost"
    );
    assert_eq!(deadman.kinds(), ["fail".to_string()]);
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(h.route.count(), 1, "the same message goes out");
    assert_eq!(deadman.kinds(), ["fail".to_string(), "ok".to_string()]);
    assert_ping_holds_nothing(&h, &deadman);
}

/// Neither check reads the credential: it queues what it saw and starts the sender, whether or not
/// the directory is there, and the sender sends it once it is given one.
#[test]
fn a_check_queues_without_a_credential_directory() {
    let h = Harness::start();
    h.route.shop(false);
    let first = h.run(&["pi-health"]);
    let second = h.run(&["pi-health"]);
    assert!(first.status.success(), "{}", h.text(&first));
    assert!(second.status.success(), "{}", h.text(&second));
    assert_eq!(h.route.count(), 0, "a check makes no call of its own");
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "the fault is queued without the credential"
    );
    let state = std::fs::read_to_string(h.state.join("alarms.json")).unwrap();
    assert!(
        !state.contains(TOKEN_MARK),
        "and none of it is written down"
    );
    let out = h.run_extra(&h.credential(), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(
        h.route.sent(),
        [("shop.down".to_string(), "fault".to_string())],
        "the sender sends what the check queued"
    );
}

/// A fault the route answers with a 400 is never dropped: the key owes the short message instead,
/// and when that one is refused too the run counts as failed and the dead-man is told.
#[test]
fn a_refused_fault_is_said_by_the_dead_man_of_the_sender() {
    let h = Harness::start();
    let deadman = Deadman::start();
    let extra = h.pinged(&deadman);
    h.route.answer(vec![Answer::with(400)], Answer::with(400));
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    let printed = h.text(&out);
    assert!(out.status.success(), "{printed}");
    assert_eq!(
        h.route.count(),
        2,
        "the fault and the short message in its place"
    );
    assert_eq!(text(&h.route.bodies()[1], "key"), "shop.down");
    assert_eq!(text(&h.route.bodies()[1], "title"), REFUSED_TITLE);
    assert_eq!(text(&h.route.bodies()[1], "text"), REFUSED_TEXT);
    assert_eq!(
        printed
            .matches("alarm: shop.down fault refused: HTTP 400")
            .count(),
        2,
        "one line per refusal, with the key, the kind and the status: {printed}"
    );
    for word in h.route.words().into_iter().filter(|w| !w.is_empty()) {
        assert!(
            !printed.contains(&word),
            "the refusal line carries {word:?}"
        );
    }
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "the short message is kept"
    );
    assert_eq!(
        deadman.kinds(),
        ["fail".to_string()],
        "a fault the checks could not say"
    );
    assert_ping_holds_nothing(&h, &deadman);
}

/// A short message the route refused too is owed at every run, not only at the run the answer came
/// in: the next run makes no call and still tells the dead-man.
#[test]
fn a_refused_short_message_is_said_at_every_run_until_the_route_takes_it() {
    let h = Harness::start();
    let deadman = Deadman::start();
    let extra = h.pinged(&deadman);
    h.route.answer(Vec::new(), Answer::with(400));
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    let first = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    assert!(first.status.success(), "{}", h.text(&first));
    assert_eq!(
        h.route.count(),
        2,
        "the fault and the short message in its place"
    );
    assert_eq!(
        deadman.kinds(),
        ["fail".to_string()],
        "the run the refusal came in"
    );
    let second = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    assert!(second.status.success(), "{}", h.text(&second));
    assert_eq!(
        h.route.count(),
        2,
        "the short message waits its hour, so nothing is asked"
    );
    assert_eq!(
        deadman.kinds(),
        ["fail".to_string(), "fail".to_string()],
        "and the dead-man is told again, though this run sent nothing"
    );
    assert_eq!(
        deadman.bodies(),
        [PING_REFUSED.to_string(), PING_REFUSED.to_string()],
        "both pings name the reason the queue is owed at"
    );
    assert_ping_holds_nothing(&h, &deadman);
}

/// A key the route refuses does not keep another one waiting: the same run goes on with the message
/// of the next key, and what the dead-man is told of is the short message that is still owed.
#[test]
fn a_refused_key_does_not_keep_another_key_waiting() {
    let h = Harness::start();
    let deadman = Deadman::start();
    let extra = h.pinged(&deadman);
    h.route.answer(vec![Answer::with(400); 3], Answer::taken());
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
        "two faults are owed"
    );
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(
        h.route.sent(),
        [
            ("shop.down".to_string(), "fault".to_string()),
            ("disk.main".to_string(), "fault".to_string()),
            ("shop.down".to_string(), "fault".to_string()),
            ("disk.main".to_string(), "fault".to_string())
        ],
        "each key is asked for its fault and for the short message in its place"
    );
    assert_eq!(
        text(&h.route.bodies()[3], "title"),
        REFUSED_TITLE,
        "what the run delivered is the short message of the other key"
    );
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "the short message of the other key was delivered, and this one waits its hour"
    );
    assert_eq!(
        deadman.kinds(),
        ["fail".to_string()],
        "one ping, and it says fail"
    );
    assert_eq!(
        deadman.bodies(),
        [PING_REFUSED.to_string()],
        "the reason it names is the queue the checks could not say"
    );
    assert_ping_holds_nothing(&h, &deadman);
}

/// The short message a refusal puts in place of a fault keeps the time that fault was queued at, so
/// the age of an undelivered fault does not start anew at every refusal.
#[test]
fn a_short_message_keeps_the_time_the_fault_was_queued_at() {
    let h = Harness::start();
    h.route.answer(Vec::new(), Answer::with(400));
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    // The fault was queued ten minutes and more ago, so it is already old.
    h.queue_older("shop.down", 0, 700);
    let aged = h.queued("shop.down", 0)["queued_at"].as_i64().unwrap();
    let out = h.run_extra(&h.credential(), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(
        h.route.count(),
        2,
        "the fault and the short message in its place"
    );
    assert_eq!(
        h.queued("shop.down", 0)["queued_at"].as_i64().unwrap(),
        aged,
        "the short message keeps the time of the fault it replaced"
    );
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "and it is still owed"
    );
}

/// A fault the route has still not been told about after ten minutes is a failure of the sender,
/// and the dead-man says so; once it is delivered, the dead-man says ok.
#[test]
fn a_fault_that_has_been_waiting_is_said_by_the_dead_man() {
    let h = Harness::start();
    let deadman = Deadman::start();
    let extra = h.pinged(&deadman);
    h.route.answer(Vec::new(), Answer::with(502));
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    h.queue_older("shop.down", 0, 700);
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(h.route.count(), 1, "the fault was asked for");
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "and kept"
    );
    assert_eq!(deadman.kinds(), ["fail".to_string()]);
    // The retry time of that call is over, so the run that follows asks again.
    let mut q = h.queue_of();
    q["faults"]["shop.down"]["next_try"] = serde_json::json!(0);
    h.replace_queue(&q);
    h.route.answer(Vec::new(), Answer::with(201));
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    assert!(out.status.success(), "{}", h.text(&out));
    assert_eq!(h.route.count(), 2);
    assert_eq!(h.pending(), []);
    assert_eq!(deadman.kinds(), ["fail".to_string(), "ok".to_string()]);
    assert_ping_holds_nothing(&h, &deadman);
}

/// The token, the title and the text of an alarm are in no log of the sender and in no ping.
#[test]
fn no_token_no_title_and_no_text_reach_a_ping_or_a_log() {
    let h = Harness::start();
    let deadman = Deadman::start();
    let extra = h.pinged(&deadman);
    h.route.answer(Vec::new(), Answer::with(502));
    h.route.shop(false);
    h.run(&["pi-health"]);
    h.run(&["pi-health"]);
    let out = h.run_extra(&h.with_credential(&extra), &["alarm-send"]);
    let printed = h.text(&out);
    assert!(out.status.success(), "{printed}");
    assert!(
        !printed.contains(TOKEN_MARK),
        "the token was printed: {printed}"
    );
    assert!(
        !printed.contains("Bearer"),
        "the token was printed: {printed}"
    );
    for word in h.route.words().into_iter().filter(|w| !w.is_empty()) {
        assert!(!printed.contains(&word), "the log carries {word:?}");
    }
    assert_eq!(
        deadman.kinds(),
        ["ok".to_string()],
        "a route that did not answer is not a token problem"
    );
    assert_ping_holds_nothing(&h, &deadman);
    let state = std::fs::read_to_string(h.state.join("alarms.json")).unwrap();
    assert!(!state.contains(TOKEN_MARK), "the token was written down");
    assert_eq!(
        h.pending(),
        [("shop.down".to_string(), "fault".to_string())],
        "and the message is still owed"
    );
}
