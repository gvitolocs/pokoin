//! Minimal, zero-async-runtime Rust webhook bridge for Prometheus Alertmanager.
//! Routes:
//!   - GET  /healthz  -> 200 ok
//!   - POST /watchdog -> Healthchecks.io dead-man switch ping
//!   - POST /lucina   -> Secretary /v1/notify push for critical alerts
use serde::Deserialize;
use serde_json::json;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const TITLE_MAX: usize = 120;
const BODY_MAX: usize = 2000;
const MAX_BODY: usize = 1_048_576;

#[derive(Clone)]
struct Config {
    secretary_url: String,
    secretary_token_file: String,
    hc_ping_key_file: String,
    hc_watchdog_slug: String,
}

#[derive(Debug, Default, Deserialize)]
struct AmPayload {
    #[serde(default)]
    status: String,
    #[serde(default, rename = "commonLabels")]
    common_labels: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    alerts: Vec<AmAlert>,
}

#[derive(Debug, Default, Deserialize)]
struct AmAlert {
    #[serde(default)]
    labels: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    annotations: std::collections::BTreeMap<String, String>,
}

fn clip(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn read_secret(path: &str) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn build_secretary_notice(payload: &AmPayload) -> serde_json::Value {
    let status = if payload.status.is_empty() {
        "firing"
    } else {
        payload.status.as_str()
    };
    let alertname = payload
        .common_labels
        .get("alertname")
        .map(String::as_str)
        .unwrap_or("Alert");
    let host = payload
        .common_labels
        .get("host")
        .map(String::as_str)
        .unwrap_or("");
    let prefix = if status.eq_ignore_ascii_case("resolved") {
        "RESOLVED: "
    } else {
        ""
    };
    let title = if host.is_empty() {
        format!("{prefix}{alertname}")
    } else {
        format!("{prefix}{alertname} ({host})")
    };

    let mut lines: Vec<String> = Vec::new();
    for a in payload.alerts.iter().take(6) {
        let msg = a
            .annotations
            .get("description")
            .or_else(|| a.annotations.get("summary"))
            .or_else(|| a.labels.get("instance"))
            .map(String::as_str)
            .unwrap_or(alertname);
        lines.push(format!("• {msg}"));
    }
    if payload.alerts.len() > 6 {
        lines.push(format!("… and {} more", payload.alerts.len() - 6));
    }
    let body = if lines.is_empty() {
        "(no detail)".to_string()
    } else {
        lines.join("\n")
    };
    let dedup = format!(
        "prom:{alertname}:{}:{}",
        if host.is_empty() { "global" } else { host },
        status.to_ascii_lowercase()
    );

    json!({
        "category": "system",
        "title": clip(&title, TITLE_MAX),
        "body": clip(&body, BODY_MAX),
        "dedupKey": clip(&dedup, 200),
        "route": "/server-health",
    })
}

fn ping_watchdog(cfg: &Config) -> Result<&'static str, String> {
    let Some(key) = read_secret(&cfg.hc_ping_key_file) else {
        return Ok("hc key absent; skipped");
    };
    let url = format!("https://hc-ping.com/{key}/{}?create=1", cfg.hc_watchdog_slug);
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(10))
        .build();
    match agent
        .get(&url)
        .set("User-Agent", "pokoin-am-relay/0.1")
        .call()
    {
        Ok(_) => {}
        Err(ureq::Error::Status(code, _)) => {
            return Err(format!("hc-ping slug={} returned HTTP {code}", cfg.hc_watchdog_slug));
        }
        Err(ureq::Error::Transport(t)) => {
            return Err(format!("hc-ping slug={} transport error: {}", cfg.hc_watchdog_slug, t.kind()));
        }
    }
    Ok("watchdog ok")
}

fn forward_lucina(cfg: &Config, payload: &AmPayload) -> Result<&'static str, String> {
    let token = read_secret(&cfg.secretary_token_file)
        .ok_or_else(|| format!("missing secretary token in {}", cfg.secretary_token_file))?;
    let notice = build_secretary_notice(payload);
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(15))
        .build();
    agent
        .post(&format!("{}/v1/notify", cfg.secretary_url))
        .set("Authorization", &format!("Bearer {token}"))
        .set("User-Agent", "pokoin-am-relay/0.1")
        .send_json(notice)
        .map_err(|e| format!("secretary notify failed: {e}"))?;
    Ok("lucina delivered")
}

fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}\n",
        body.len() + 1
    );
    let _ = stream.write_all(resp.as_bytes());
}

fn handle(mut stream: TcpStream, cfg: Arc<Config>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });

    let mut req_line = String::new();
    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    let mut content_len: usize = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0).min(MAX_BODY);
            }
        }
    }

    let mut body = vec![0u8; content_len];
    if content_len > 0 && reader.read_exact(&mut body).is_err() {
        respond(&mut stream, "400 Bad Request", "truncated body");
        return;
    }

    match (method, path) {
        ("GET", "/healthz") => respond(&mut stream, "200 OK", "ok"),
        ("POST", "/watchdog") => match ping_watchdog(&cfg) {
            Ok(msg) => respond(&mut stream, "200 OK", msg),
            Err(err) => {
                eprintln!("[am-relay] {err}");
                respond(&mut stream, "502 Bad Gateway", &err);
            }
        },
        ("POST", "/lucina") => match serde_json::from_slice::<AmPayload>(&body) {
            Ok(payload) => match forward_lucina(&cfg, &payload) {
                Ok(msg) => respond(&mut stream, "200 OK", msg),
                Err(err) => {
                    eprintln!("[am-relay] {err}");
                    respond(&mut stream, "502 Bad Gateway", &err);
                }
            },
            Err(err) => respond(&mut stream, "400 Bad Request", &format!("bad json: {err}")),
        },
        _ => respond(&mut stream, "404 Not Found", "not found"),
    }
}

fn main() {
    let bind = env::var("AM_RELAY_BIND").unwrap_or_else(|_| "127.0.0.1:9095".into());
    let cfg = Arc::new(Config {
        secretary_url: env::var("SECRETARY_URL")
            .unwrap_or_else(|_| "https://getsecretary.tech".into())
            .trim_end_matches('/')
            .to_string(),
        secretary_token_file: env::var("SECRETARY_TOKEN_FILE")
            .unwrap_or_else(|_| "/home/nes/.config/pokoin/secretary-service.token".into()),
        hc_ping_key_file: env::var("HC_PING_KEY_FILE")
            .unwrap_or_else(|_| "/home/nes/services/monitoring/runtime/secrets/hc_ping_key".into()),
        hc_watchdog_slug: env::var("HC_WATCHDOG_SLUG")
            .unwrap_or_else(|_| "pokoin-prometheus-watchdog".into()),
    });

    let listener = TcpListener::bind(&bind).expect("bind AM_RELAY_BIND");
    eprintln!("[am-relay] listening on http://{bind}");
    for stream in listener.incoming().flatten() {
        let cfg = Arc::clone(&cfg);
        thread::spawn(move || handle(stream, cfg));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_firing_and_resolved_notices() {
        let raw = r#"{
            "status": "firing",
            "commonLabels": {"alertname": "EndpointDown", "host": "pi-home"},
            "alerts": [
                {"annotations": {"description": "https://api.pokoin.com/healthz down 2m"}}
            ]
        }"#;
        let payload: AmPayload = serde_json::from_str(raw).unwrap();
        let notice = build_secretary_notice(&payload);
        assert_eq!(notice["category"], "system");
        assert_eq!(notice["title"], "EndpointDown (pi-home)");
        assert_eq!(notice["dedupKey"], "prom:EndpointDown:pi-home:firing");
        assert_eq!(notice["route"], "/server-health");
        assert!(notice["body"].as_str().unwrap().contains("api.pokoin.com"));

        let resolved: AmPayload = serde_json::from_str(&raw.replace("firing", "resolved")).unwrap();
        let notice_r = build_secretary_notice(&resolved);
        assert_eq!(notice_r["title"], "RESOLVED: EndpointDown (pi-home)");
        assert_eq!(notice_r["dedupKey"], "prom:EndpointDown:pi-home:resolved");
    }
}
