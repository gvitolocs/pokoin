//! The client of the Limitless API: GET only, two hosts, and the rate it hands out.
//!
//! Every answer carries `RateLimit: "50-in-5min"; r=48; t=287`: `r` requests left,
//! `t` seconds until they come back. With 2 or fewer left the run waits for the
//! reset before its next request; a 429 waits `t` once and, if the same request
//! is refused again, ends the run in order. Even with no header at all the client
//! never sends more than 8 API requests in a minute. One Piece list pages live on
//! their own host and are taken one per 1.5 s: the 8-a-minute ceiling is the API's
//! quota, and the site is paced by the slower of its own two rules.
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const API: &str = "https://play.limitlesstcg.com/api";
const ONE_PIECE: &str = "https://onepiece.limitlesstcg.com";
const AGENT: &str = "pokoin-competitive/1";
const TIMEOUT: Duration = Duration::from_secs(20);
/// At this many left the run waits for the reset.
const LEFT_TO_WAIT: i64 = 2;
/// The client's own ceiling, header or no header.
const BURST: usize = 8;
const BURST_WINDOW: Duration = Duration::from_secs(60);
/// One Piece list pages, one per this long.
const LIST_GAP: Duration = Duration::from_millis(1500);
/// A wait a header claims but never returns from would stop the run anyway.
const LONGEST: i64 = 900;
/// A 429 that says nothing.
const FALLBACK_WAIT: Duration = BURST_WINDOW;
/// Pause before retrying a failed connection or body read once.
const NETWORK_WAIT: Duration = Duration::from_secs(10);
const PAGE: usize = 500;

/// Which of the two hosts a request goes to, and how it is paced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Host {
    Api,
    OnePiece,
}

/// What a `RateLimit` header says is left and when it comes back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Limit {
    pub left: i64,
    pub reset: i64,
}

/// `"50-in-5min"; r=48; t=287` → the two numbers. Nothing when either is missing:
/// a policy line alone (`q=50; w=300`) tells us nothing to wait for.
pub(super) fn parse_limit(header: &str) -> Option<Limit> {
    let mut left = None;
    let mut reset = None;
    for part in header.split(';') {
        let Some((key, value)) = part.trim().split_once('=') else {
            continue;
        };
        let Ok(number) = value.trim().parse::<i64>() else {
            continue;
        };
        match key.trim() {
            "r" => left = Some(number),
            "t" => reset = Some(number),
            _ => {}
        }
    }
    Some(Limit {
        left: left?,
        reset: reset?,
    })
}

/// How long to wait before the next API request: the burst ceiling, the reset when
/// the quota is nearly spent, whichever is longer. `None` says go now.
fn api_wait(times: &VecDeque<Instant>, limit: Option<Limit>, now: Instant) -> Option<Duration> {
    let reset = limit
        .filter(|limit| limit.left <= LEFT_TO_WAIT)
        .map(|limit| waited(limit.reset));
    let ceiling = (times.len() >= BURST).then(|| {
        times.front().map_or(Duration::ZERO, |oldest| {
            BURST_WINDOW.saturating_sub(now.duration_since(*oldest).max(Duration::ZERO))
        })
    });
    [reset, ceiling].into_iter().flatten().max()
}

/// A header's seconds to a duration, bounded: a run is not going to sleep for a day.
fn waited(seconds: i64) -> Duration {
    Duration::from_secs(seconds.clamp(1, LONGEST) as u64)
}

/// A path that cannot name another host: it starts at the root, holds nothing but
/// printable ASCII, and no `//`, `@`, `\` or `#`.
fn url(base: &str, path: &str) -> Option<String> {
    let printable = |byte: u8| (0x21..=0x7e).contains(&byte);
    if !path.starts_with('/')
        || !path.bytes().all(printable)
        || path.contains("//")
        || path.contains('@')
        || path.contains('\\')
        || path.contains('#')
    {
        return None;
    }
    Some(format!("{base}{path}"))
}

/// An id is hex or digits, so it cannot carry a path with it.
fn safe(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

pub(super) struct Client {
    http: reqwest::Client,
    /// Requests still allowed this run.
    left: usize,
    times: VecDeque<Instant>,
    limit: Option<Limit>,
    list_at: Option<Instant>,
    /// A 429 has been waited for once already.
    waited: bool,
    stopped: Option<&'static str>,
    pub requests: usize,
}

impl Client {
    pub(super) fn new(budget: usize) -> Result<Self> {
        // `no_proxy` so no environment variable is read, and no redirect policy so
        // a hop cannot move the request to another host.
        let http = reqwest::Client::builder()
            .user_agent(AGENT)
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .context("the Limitless client could not be built")?;
        Ok(Self {
            http,
            left: budget,
            times: VecDeque::new(),
            limit: None,
            list_at: None,
            waited: false,
            stopped: None,
            requests: 0,
        })
    }

    /// Why the run stopped early: `budget`, `rate` or a path it was not given.
    pub(super) fn stopped(&self) -> Option<&'static str> {
        self.stopped
    }

    pub(super) fn remaining(&self) -> usize {
        self.left
    }

    pub(super) fn stop_budget(&mut self) {
        if self.stopped.is_none() {
            self.stopped = Some("budget");
        }
    }

    fn spent(&self) -> bool {
        self.left == 0 || self.stopped.is_some()
    }

    /// `GET /tournaments?game=<api>&limit=500&page=n`, newest first.
    pub(super) async fn tournaments(
        &mut self,
        api: &str,
        page: usize,
    ) -> Result<Option<Vec<Value>>> {
        let path = format!("/tournaments?game={api}&limit={PAGE}&page={page}");
        self.json(api, &path)
            .await
            .map(|body| body.and_then(|body| body.as_array().cloned()))
    }

    pub(super) async fn standings(&mut self, id: &str) -> Result<Option<Vec<Value>>> {
        let path = format!("/tournaments/{id}/standings");
        self.json(id, &path)
            .await
            .map(|body| body.and_then(|body| body.as_array().cloned()))
    }

    /// `GET /decks/list/<number>` of the One Piece site, as HTML. Only a plain
    /// number: an event's own id never reaches this path.
    pub(super) async fn one_piece_list(&mut self, number: &str) -> Result<Option<String>> {
        if number.is_empty()
            || number.len() > 12
            || !number.bytes().all(|byte| byte.is_ascii_digit())
        {
            return Ok(None);
        }
        self.send(Host::OnePiece, &format!("{ONE_PIECE}/decks/list/{number}"))
            .await
    }

    /// One GET of the JSON API. `id` is checked as part of the path it carries.
    /// Non-JSON answers return `Ok(None)` so the event is left for the next run.
    async fn json(&mut self, id: &str, path: &str) -> Result<Option<Value>> {
        if !safe(id) {
            self.stopped = Some("path");
            return Ok(None);
        }
        let Some(target) = url(API, path) else {
            self.stopped = Some("path");
            return Ok(None);
        };
        let Some(body) = self.send(Host::Api, &target).await? else {
            return Ok(None);
        };
        Ok(parse_json(&body))
    }

    /// One GET, paced, with a single 429 retry and a single 10 s retry on network
    /// or body errors. `None` is a missing/bad answer or a run that has to end;
    /// [`Client::stopped`] says which.
    async fn send(&mut self, host: Host, target: &str) -> Result<Option<String>> {
        for attempt in 0..2 {
            if self.spent() {
                if self.stopped.is_none() {
                    self.stopped = Some("budget");
                }
                return Ok(None);
            }
            if let Some(wait) = self.gate(host) {
                if !wait.is_zero() {
                    tokio::time::sleep(wait).await;
                }
                if host == Host::Api && self.limit.is_some_and(|l| l.left <= LEFT_TO_WAIT) {
                    self.limit = None;
                }
            }
            self.left -= 1;
            self.requests += 1;
            let now = Instant::now();
            match host {
                Host::Api => self.times.push_back(now),
                Host::OnePiece => self.list_at = Some(now),
            }
            let response = match self.http.get(target).send().await {
                Ok(response) => response,
                Err(_) => {
                    if attempt == 1 {
                        self.stopped = Some("network");
                        return Ok(None);
                    }
                    tokio::time::sleep(NETWORK_WAIT).await;
                    continue;
                }
            };
            let status = response.status();
            if let Some(header) = response
                .headers()
                .get("ratelimit")
                .and_then(|v| v.to_str().ok())
            {
                self.limit = parse_limit(header);
            }
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                if attempt == 1 || self.waited {
                    self.stopped = Some("rate");
                    return Ok(None);
                }
                self.waited = true;
                let pause = self
                    .limit
                    .take()
                    .map_or(FALLBACK_WAIT, |limit| waited(limit.reset));
                tokio::time::sleep(pause).await;
                continue;
            }
            if !status.is_success() {
                return Ok(None);
            }
            match response.text().await {
                Ok(body) => return Ok(Some(body)),
                Err(_) => {
                    if attempt == 1 {
                        self.stopped = Some("network");
                        return Ok(None);
                    }
                    tokio::time::sleep(NETWORK_WAIT).await;
                    continue;
                }
            }
        }
        Ok(None)
    }

    /// How long the next request has to wait, if at all.
    fn gate(&mut self, host: Host) -> Option<Duration> {
        let now = Instant::now();
        match host {
            Host::Api => {
                self.times
                    .retain(|at| now.duration_since(*at) < BURST_WINDOW);
                api_wait(&self.times, self.limit, now)
            }
            Host::OnePiece => self.list_at.map(|at| LIST_GAP.saturating_sub(at.elapsed())),
        }
    }
}

/// An answer that is no JSON yields `None` instead of failing the whole run.
fn parse_json(body: &str) -> Option<Value> {
    serde_json::from_str(body).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_header_is_read_and_obeyed() {
        assert_eq!(
            parse_limit("\"50-in-5min\"; r=48; t=287"),
            Some(Limit {
                left: 48,
                reset: 287
            })
        );
        assert_eq!(
            parse_limit("\"50-in-5min\"; r=2; t=45"),
            Some(Limit { left: 2, reset: 45 })
        );
        // The policy line alone, a missing `t`, or a value that is no number.
        assert_eq!(parse_limit("\"50-in-5min\"; q=50; w=300"), None);
        assert_eq!(parse_limit("r=3"), None);
        assert_eq!(parse_limit("r=many; t=30"), None);

        let now = Instant::now();
        // Plenty left and no burst: go now.
        assert_eq!(
            api_wait(
                &VecDeque::new(),
                Some(Limit {
                    left: 40,
                    reset: 200
                }),
                now
            ),
            None
        );
        // Two left: wait for the reset.
        assert_eq!(
            api_wait(&VecDeque::new(), Some(Limit { left: 2, reset: 45 }), now),
            Some(Duration::from_secs(45))
        );
        // No header at all: eight in a minute is the client's own rule.
        let times = (0..BURST)
            .map(|n| now - Duration::from_secs(50 - n as u64 * 5))
            .collect::<VecDeque<_>>();
        assert_eq!(api_wait(&times, None, now), Some(Duration::from_secs(10)));
        // A reset further away than the window wins.
        assert_eq!(
            api_wait(
                &times,
                Some(Limit {
                    left: 0,
                    reset: 300
                }),
                now
            ),
            Some(Duration::from_secs(300))
        );
        // A header that claims a year is clamped.
        assert_eq!(waited(31_536_000), Duration::from_secs(LONGEST as u64));
    }

    #[tokio::test]
    async fn only_the_two_hosts_are_reachable() {
        let mut client = Client::new(4).unwrap();
        for path in [
            "//evil.example/x",
            "/a b",
            "/@evil",
            "/x\\y",
            "http://evil.example",
        ] {
            assert_eq!(url(API, path), None, "{path}");
        }
        assert_eq!(
            url(API, "/tournaments?game=OP&page=1").as_deref(),
            Some("https://play.limitlesstcg.com/api/tournaments?game=OP&page=1")
        );
        // A path that is not a path ends the run instead of asking elsewhere.
        assert!(client.standings("../etc/passwd").await.unwrap().is_none());
        assert_eq!(client.stopped(), Some("path"));
        assert_eq!(client.requests, 0, "a refused path sent nothing");
        assert!(!safe("6b35 8d46"));
        assert!(safe("6b358d4605a20e299439fa23"));
        assert!(parse_json("<html>502 Bad Gateway</html>").is_none());
        assert!(parse_json("[{\"placing\":1}]").is_some());
    }

    #[tokio::test]
    async fn the_budget_ends_the_run() {
        let mut client = Client::new(0).unwrap();
        assert!(client
            .standings("6b358d4605a20e299439fa23")
            .await
            .unwrap()
            .is_none());
        assert_eq!(client.stopped(), Some("budget"));
        // Only a plain number reaches the One Piece site: an event id of the API
        // is hex and would name nothing there.
        let mut client = Client::new(2).unwrap();
        assert!(client
            .one_piece_list("6b358d4605a2")
            .await
            .unwrap()
            .is_none());
        assert!(client.one_piece_list("").await.unwrap().is_none());
        assert_eq!(client.requests, 0);
    }
}
