//! Alert delivery: our own Stalwart server (`mail.pokoin.com`) over JMAP first, then the Resend
//! HTTP API with the key of the uptime mail env file. The recipient and the sender come from
//! configuration only.

use crate::env;
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::time::Duration;

pub const FROM_KEY: &str = "POKOIN_ALERT_MAIL_FROM";
pub const TO_KEY: &str = "POKOIN_ALERT_MAIL_TO";
pub const TO_FALLBACK_KEY: &str = "POKOIN_UPTIME_MAIL_TO";

/// Base URL of the Stalwart server, e.g. `https://mail.pokoin.com`. Its presence selects JMAP.
pub const JMAP_URL_KEY: &str = "POKOIN_ALERT_MAIL_JMAP_URL";
pub const JMAP_USER_KEY: &str = "POKOIN_ALERT_MAIL_USER";
pub const JMAP_PASS_KEY: &str = "POKOIN_ALERT_MAIL_PASS";
/// The uptime mailer's SMTP keys hold the credentials of the same mailbox, so they are the fallback.
pub const SMTP_USER_KEY: &str = "POKOIN_UPTIME_SMTP_USER";
pub const SMTP_PASS_KEY: &str = "POKOIN_UPTIME_SMTP_PASS";

const JMAP_CORE: &str = "urn:ietf:params:jmap:core";
const JMAP_MAIL: &str = "urn:ietf:params:jmap:mail";
const JMAP_SUBMISSION: &str = "urn:ietf:params:jmap:submission";
const JMAP_CAPABILITIES: &[&str] = &[JMAP_CORE, JMAP_MAIL, JMAP_SUBMISSION];

// Resend sits behind Cloudflare; the uptime mailer sends a browser-like UA for the same reason.
const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) pokoin-ops/1";
const TIMEOUT: Duration = Duration::from_secs(20);
const ATTEMPTS: u32 = 3;
const TEXT_MAX: usize = 60_000;
const HTML_MAX: usize = 120_000;

pub fn subject_icon(icon: &str, text: &str) -> String {
    format!("{icon} [pokoin {}] {}", env::hostname(), text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect()
}

pub fn subject(text: &str) -> String {
    format!("[pokoin {}] {}", env::hostname(), text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect()
}

/// The recipient comes only from configuration; there is no built-in address.
fn recipient() -> Result<String> {
    env::get(TO_KEY)
        .or_else(|| env::get(TO_FALLBACK_KEY))
        .ok_or_else(|| anyhow!("mail recipient not configured: set POKOIN_ALERT_MAIL_TO (or POKOIN_UPTIME_MAIL_TO)"))
}

/// The sender comes only from configuration; there is no built-in address.
fn sender() -> Result<String> {
    env::get(FROM_KEY)
        .ok_or_else(|| anyhow!("mail sender not configured: set POKOIN_ALERT_MAIL_FROM"))
}

pub fn send(subject: &str, body: &str) -> Result<()> {
    let now = chrono::Utc::now().timestamp();
    let html = crate::mail_html::render_plain_card_html(subject, body, &env::hostname(), now);
    send_html(subject, body, &html)
}

pub fn send_html(subject: &str, body: &str, html: &str) -> Result<()> {
    let to = recipient()?;
    let from = sender()?;
    if let Some(dump_path) = env::get("POKOIN_OPS_DUMP_HTML") {
        let _ = std::fs::write(&dump_path, html);
    }
    if env::get("POKOIN_OPS_DRY_RUN").is_some() {
        eprintln!("[dry-run mail] to={to} subject={subject}\n{body}");
        return Ok(());
    }
    if let Some(base_url) = env::get(JMAP_URL_KEY) {
        let user = env::get(JMAP_USER_KEY)
            .or_else(|| env::get(SMTP_USER_KEY))
            .ok_or_else(|| anyhow!("{JMAP_USER_KEY} (or {SMTP_USER_KEY}) is not set, so the mail server cannot be logged in to"))?;
        let pass = env::get(JMAP_PASS_KEY)
            .or_else(|| env::get(SMTP_PASS_KEY))
            .ok_or_else(|| anyhow!("{JMAP_PASS_KEY} (or {SMTP_PASS_KEY}) is not set, so the mail server cannot be logged in to"))?;
        return send_via_jmap(&base_url, &user, &pass, &from, &to, subject, body, html);
    }
    let key = env::get("POKOIN_UPTIME_RESEND_API_KEY")
        .or_else(|| env::get("RESEND_API_KEY"))
        .ok_or_else(|| anyhow!("no RESEND_API_KEY in the environment or uptime-mail.env"))?;
    let url = env::get_or("POKOIN_RESEND_URL", "https://api.resend.com/emails");
    let payload = json!({
        "from": from,
        "to": [to],
        "subject": subject,
        "text": truncate(body, TEXT_MAX),
        "html": truncate(html, HTML_MAX),
    });
    let agent = agent();
    let mut last = String::new();
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(3 * u64::from(attempt)));
        }
        match agent
            .post(&url)
            .set("Authorization", &format!("Bearer {key}"))
            .send_json(payload.clone())
        {
            Ok(_) => return Ok(()),
            Err(ureq::Error::Status(code, resp)) => {
                last = format!(
                    "HTTP {code}: {}",
                    truncate(&resp.into_string().unwrap_or_default(), 300)
                );
                if (400..500).contains(&code) && code != 429 {
                    break;
                }
            }
            Err(err) => last = err.to_string(),
        }
    }
    Err(anyhow!("resend failed: {last}"))
}

pub fn truncate(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n… (truncated)", &text[..end])
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(TIMEOUT)
        .user_agent(UA)
        // RFC 8620 /.well-known/jmap commonly redirects (307) to /jmap/session on the same host;
        // ureq strips Authorization across redirects by default, which causes Stalwart to answer
        // with an unauthenticated session whose primaryAccounts map is empty.
        .redirect_auth_headers(ureq::RedirectAuthHeaders::SameHost)
        .build()
}

/// RFC 4648 standard alphabet, padded: one Basic auth header without a new crate.
fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let second = *chunk.get(1).unwrap_or(&0);
        let third = *chunk.get(2).unwrap_or(&0);
        let n = (u32::from(chunk[0]) << 16) | (u32::from(second) << 8) | u32::from(third);
        out.push(ALPHABET[(n >> 18) as usize] as char);
        out.push(ALPHABET[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// `"Pokoin alerts <no-reply@pokoin.com>"` is a name and an address; a bare address has no name.
fn parse_mailbox_address(header: &str) -> (Option<String>, String) {
    let bare = || header.trim().to_string();
    let Some((before, tail)) = header.split_once('<') else {
        return (None, bare());
    };
    let Some((email, _)) = tail.split_once('>') else {
        return (None, bare());
    };
    if email.trim().is_empty() {
        return (None, bare());
    }
    let name = before.trim().trim_matches('"').trim();
    let name = if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    };
    (name, email.trim().to_string())
}

/// A JMAP address object; the name is dropped when the header carried none.
fn jmap_address(name: Option<&str>, email: &str) -> Value {
    match name {
        Some(name) => json!({ "name": name, "email": email }),
        None => json!({ "email": email }),
    }
}

/// Basic credentials must not cross a plaintext link, so only this machine may be reached over http.
/// `mailcheck` asks the same question `send_via_jmap` will, so a host is never checked against a
/// transport it would not use.
pub(crate) fn jmap_url_is_safe(base: &str) -> bool {
    if let Some(rest) = base.strip_prefix("https://") {
        return !rest.split('/').next().unwrap_or_default().is_empty();
    }
    let host = base
        .strip_prefix("http://")
        .and_then(|rest| rest.split('/').next())
        .unwrap_or_default()
        .split(':')
        .next()
        .unwrap_or_default();
    host == "localhost" || host.starts_with("127.")
}

/// One JMAP HTTP call. A 429, a 5xx or a transport error is retried; anything else is final.
/// `attempts` is 1 for a call that is not idempotent: retrying it could deliver the same alert twice.
/// The ureq error arrives boxed: it is 272 bytes, and this is the only place it is moved.
fn jmap_http<F>(url: &str, attempts: u32, send: F) -> Result<Value>
where
    F: Fn() -> std::result::Result<ureq::Response, Box<ureq::Error>>,
{
    let mut last = String::new();
    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(u64::from(attempt)));
        }
        let err = match send() {
            Ok(resp) => {
                return resp
                    .into_json::<Value>()
                    .map_err(|err| anyhow!("jmap {url}: unreadable answer: {err}"))
            }
            Err(err) => *err,
        };
        match err {
            ureq::Error::Status(code, resp) => {
                last = format!(
                    "HTTP {code}: {}",
                    truncate(&resp.into_string().unwrap_or_default(), 300)
                );
                if code != 429 && code < 500 {
                    break;
                }
            }
            other => last = other.to_string(),
        }
    }
    Err(anyhow!("jmap {url}: {last}"))
}

/// The arguments of one method of a JMAP answer: `["Mailbox/get", { … }, "m0"]`.
fn method_args<'a>(body: &'a Value, method: &str) -> Option<&'a Value> {
    body.get("methodResponses")?
        .as_array()?
        .iter()
        .find(|call| call.get(0).and_then(Value::as_str) == Some(method))
        .and_then(|call| call.get(1))
}

/// A `["error", { … }]` answer stands in for every method the server refused to run.
fn jmap_error(body: &Value) -> Option<String> {
    method_args(body, "error").map(jmap_problem)
}

/// The `notCreated` entries of one `set` call, each keyed by the create id it refused.
fn jmap_not_created(body: &Value, method: &str) -> Option<String> {
    let not_created = method_args(body, method)?.get("notCreated")?.as_object()?;
    let why = not_created
        .values()
        .map(jmap_problem)
        .collect::<Vec<_>>()
        .join("; ");
    (!why.is_empty()).then_some(why)
}

fn jmap_problem(value: &Value) -> String {
    let kind = value.get("type").and_then(Value::as_str).unwrap_or("error");
    let detail = value
        .get("detail")
        .or_else(|| value.get("description"))
        .and_then(Value::as_str)
        .unwrap_or("");
    format!("{kind} {detail}").trim().to_string()
}

/// The list a `get` returned, empty when the server answered without one.
fn jmap_list(body: &Value, method: &str) -> Vec<Value> {
    method_args(body, method)
        .and_then(|args| args.get("list"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// Where a sent alert is filed: the Sent mailbox, else Drafts, else the first mailbox.
fn jmap_mailbox_id(mailboxes: &[Value]) -> Option<String> {
    for role in ["sent", "drafts"] {
        if let Some(id) = mailboxes
            .iter()
            .find(|m| {
                m.get("role")
                    .and_then(Value::as_str)
                    .is_some_and(|r| r.eq_ignore_ascii_case(role))
            })
            .and_then(|m| m.get("id").and_then(Value::as_str))
        {
            return Some(id.to_string());
        }
    }
    mailboxes
        .first()
        .and_then(|m| m.get("id").and_then(Value::as_str))
        .map(str::to_string)
}

/// The identity that signs the alert: the one whose address is the configured sender.
fn jmap_identity_id(identities: &[Value], from_email: &str) -> Option<String> {
    identities
        .iter()
        .find(|i| {
            i.get("email")
                .and_then(Value::as_str)
                .is_some_and(|e| e.eq_ignore_ascii_case(from_email))
        })
        .or_else(|| identities.first())
        .and_then(|i| i.get("id").and_then(Value::as_str))
        .map(str::to_string)
}

/// File the alert in Sent and hand it to the same server's submission in one JMAP call.
#[allow(clippy::too_many_arguments)] // the whole of one mail: server, credentials, both addresses, both bodies
pub fn send_via_jmap(
    base_url: &str,
    user: &str,
    pass: &str,
    from: &str,
    to: &str,
    subject: &str,
    body: &str,
    html: &str,
) -> Result<()> {
    let base = base_url.trim().trim_end_matches('/');
    if !jmap_url_is_safe(base) {
        return Err(anyhow!(
            "jmap: {JMAP_URL_KEY} must be an https URL (http only for this host)"
        ));
    }
    let (from_name, from_email) = parse_mailbox_address(from);
    let (to_name, to_email) = parse_mailbox_address(to);
    if from_email.is_empty() || to_email.is_empty() {
        return Err(anyhow!(
            "jmap: the sender and the recipient must each hold one mail address"
        ));
    }
    let agent = agent();
    let auth = format!(
        "Basic {}",
        base64_encode(format!("{user}:{pass}").as_bytes())
    );

    let session_url = format!("{base}/.well-known/jmap");
    let session = jmap_http(&session_url, ATTEMPTS, || {
        agent
            .get(&session_url)
            .set("Authorization", &auth)
            .set("Accept", "application/json")
            .call()
            .map_err(Box::new)
    })?;
    let api_url = session
        .get("apiUrl")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("jmap: the session names no apiUrl"))?;
    let account_id = session
        .get("primaryAccounts")
        .and_then(|p| p.get(JMAP_MAIL).or_else(|| p.get(JMAP_SUBMISSION)))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("jmap: the session has no primary mail or submission account"))?;

    let query = json!({
        "using": JMAP_CAPABILITIES,
        "methodCalls": [
            ["Mailbox/get", { "accountId": account_id, "properties": ["id", "role", "name"] }, "m0"],
            ["Identity/get", { "accountId": account_id, "properties": ["id", "email", "name"] }, "i0"],
        ],
    });
    let found = jmap_http(api_url, ATTEMPTS, || {
        agent
            .post(api_url)
            .set("Authorization", &auth)
            .send_json(query.clone())
            .map_err(Box::new)
    })?;
    if let Some(err) = jmap_error(&found) {
        return Err(anyhow!(
            "jmap: the mailbox and identity query failed: {err}"
        ));
    }
    let mailbox_id = jmap_mailbox_id(&jmap_list(&found, "Mailbox/get"))
        .ok_or_else(|| anyhow!("jmap: the account has no mailbox to file the alert in"))?;
    let identity_id = jmap_identity_id(&jmap_list(&found, "Identity/get"), &from_email)
        .ok_or_else(|| anyhow!("jmap: the account has no identity to send as"))?;

    let alert = json!({
        "mailboxIds": { (mailbox_id): true },
        "keywords": { "$seen": true },
        "from": [ jmap_address(from_name.as_deref(), &from_email) ],
        "to": [ jmap_address(to_name.as_deref(), &to_email) ],
        "subject": subject,
        "textBody": [{ "partId": "t", "type": "text/plain" }],
        "htmlBody": [{ "partId": "h", "type": "text/html" }],
        "bodyValues": {
            "t": { "value": truncate(body, TEXT_MAX) },
            "h": { "value": truncate(html, HTML_MAX) },
        },
    });
    let submission = json!({
        "identityId": identity_id,
        "emailId": "#alert",
        "envelope": {
            "mailFrom": { "email": from_email },
            "rcptTo": [{ "email": to_email }],
        },
    });
    let send = json!({
        "using": JMAP_CAPABILITIES,
        "methodCalls": [
            ["Email/set", { "accountId": account_id, "create": { "alert": alert } }, "c0"],
            ["EmailSubmission/set", { "accountId": account_id, "create": { "alert": submission } }, "c1"],
        ],
    });
    let sent = jmap_http(api_url, 1, || {
        agent
            .post(api_url)
            .set("Authorization", &auth)
            .send_json(send.clone())
            .map_err(Box::new)
    })?;
    if let Some(err) = jmap_error(&sent) {
        return Err(anyhow!("jmap: sending the alert failed: {err}"));
    }
    for method in ["Email/set", "EmailSubmission/set"] {
        if let Some(err) = jmap_not_created(&sent, method) {
            return Err(anyhow!("jmap: {method} refused the alert: {err}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard};

    // RFC 4648 §10.
    #[test]
    fn base64_encode_matches_the_standard_alphabet() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(
            base64_encode(b"no-reply@pokoin.com:s3cr3t"),
            "bm8tcmVwbHlAcG9rb2luLmNvbTpzM2NyM3Q="
        );
        assert_eq!(base64_encode("é".as_bytes()), "w6k=");
    }

    #[test]
    fn parse_mailbox_address_splits_a_name_from_an_address() {
        assert_eq!(
            parse_mailbox_address("Pokoin alerts <no-reply@pokoin.com>"),
            (
                Some("Pokoin alerts".to_string()),
                "no-reply@pokoin.com".to_string()
            )
        );
        assert_eq!(
            parse_mailbox_address("  \"Pokoin alerts\"  <no-reply@pokoin.com>  "),
            (
                Some("Pokoin alerts".to_string()),
                "no-reply@pokoin.com".to_string()
            )
        );
        assert_eq!(
            parse_mailbox_address("no-reply@pokoin.com"),
            (None, "no-reply@pokoin.com".to_string())
        );
        assert_eq!(
            parse_mailbox_address("<no-reply@pokoin.com>"),
            (None, "no-reply@pokoin.com".to_string())
        );
        assert_eq!(parse_mailbox_address(""), (None, String::new()));
        assert_eq!(
            parse_mailbox_address("Pokoin alerts <>"),
            (None, "Pokoin alerts <>".to_string())
        );
    }

    #[test]
    fn jmap_credentials_never_go_over_plaintext_to_a_remote_host() {
        assert!(jmap_url_is_safe("https://mail.pokoin.com"));
        assert!(jmap_url_is_safe("http://127.0.0.1:8080"));
        assert!(jmap_url_is_safe("http://localhost:5678/jmap"));
        assert!(!jmap_url_is_safe("http://mail.pokoin.com"));
        assert!(!jmap_url_is_safe("ftp://mail.pokoin.com"));
        assert!(!jmap_url_is_safe("mail.pokoin.com"));
    }

    const QUERY_ANSWER: &str = r#"{"methodResponses":[
        ["Mailbox/get",{"accountId":"acct-1","notFound":[],"list":[
            {"id":"m-inbox","role":null,"name":"Inbox"},
            {"id":"m-sent","role":"sent","name":"Sent"},
            {"id":"m-drafts","role":"drafts","name":"Drafts"}]},"m0"],
        ["Identity/get",{"accountId":"acct-1","notFound":[],"list":[
            {"id":"i-other","email":"someone-else@pokoin.com","name":"Someone"},
            {"id":"i-alert","email":"NO-REPLY@POKoin.com","name":"Pokoin alerts"}]},"i0"]]}"#;

    #[test]
    fn jmap_picks_the_sent_mailbox_and_the_identity_of_the_sender() {
        let body: Value = serde_json::from_str(QUERY_ANSWER).unwrap();
        let mailboxes = jmap_list(&body, "Mailbox/get");
        assert_eq!(jmap_mailbox_id(&mailboxes).unwrap(), "m-sent");
        let identities = jmap_list(&body, "Identity/get");
        assert_eq!(
            jmap_identity_id(&identities, "no-reply@pokoin.com").unwrap(),
            "i-alert"
        );
        assert_eq!(
            jmap_identity_id(&identities, "nobody@pokoin.com").unwrap(),
            "i-other"
        );
        assert_eq!(jmap_mailbox_id(&[]), None);
        assert_eq!(jmap_identity_id(&[], "a@b.c"), None);
    }

    #[test]
    fn jmap_reports_a_refused_create_and_a_refused_method() {
        let body: Value = serde_json::from_str(
            r#"{"methodResponses":[["Email/set",{"accountId":"acct-1","notCreated":{
                "alert":{"type":"serverError","description":"mailbox is read-only"}}},"c0"]]}"#,
        )
        .unwrap();
        assert_eq!(
            jmap_not_created(&body, "Email/set").unwrap(),
            "serverError mailbox is read-only"
        );
        assert_eq!(jmap_not_created(&body, "EmailSubmission/set"), None);

        let error: Value = serde_json::from_str(
            r#"{"methodResponses":[["error",{"type":"unknownMethod","detail":"nope"},"c0"]]}"#,
        )
        .unwrap();
        assert_eq!(jmap_error(&error).unwrap(), "unknownMethod nope");

        let ok: Value =
            serde_json::from_str(r#"{"methodResponses":[["Email/set",{"created":{"alert":{"id":"e-1"}},"notCreated":{}},"c0"]]}"#)
                .unwrap();
        assert_eq!(jmap_not_created(&ok, "Email/set"), None);
        assert_eq!(jmap_error(&ok), None);
    }

    // ---- a mock Stalwart on loopback, with no crate beyond std ----

    #[derive(Clone, Copy)]
    enum Refused {
        Nothing,
        Email,
        Submission,
    }

    #[derive(Clone, Copy)]
    struct Mock {
        /// Answer this many session GETs with 429 before answering one.
        flaky: usize,
        /// false: the session names no primary mail account, only the submission one.
        primary_mail: bool,
        /// false: no mailbox of the account carries a role.
        with_roles: bool,
        /// true: /.well-known/jmap responds 307 -> /jmap/session (like Stalwart), and /jmap/session
        /// omits primaryAccounts unless Authorization is preserved across the redirect.
        redirect_session: bool,
        refused: Refused,
    }

    struct Seen {
        request: String,
        auth: String,
        body: String,
    }

    type SeenList = Arc<Mutex<Vec<Seen>>>;

    /// Keeps the process environment, and so every mail key, to one test at a time.
    fn mail_env() -> MutexGuard<'static, ()> {
        crate::env::ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Starts a mock server and points every mail key at it. The caller holds the guard until done;
    /// `smtp_instead_of_jmap_keys` sets the uptime mailer's SMTP keys and none of the JMAP ones.
    fn jmap_env(
        mock: Mock,
        smtp_instead_of_jmap_keys: bool,
    ) -> (SeenList, MutexGuard<'static, ()>) {
        let guard = mail_env();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let seen: SeenList = Arc::new(Mutex::new(Vec::new()));
        let (sink, url) = (Arc::clone(&seen), base.clone());
        std::thread::spawn(move || {
            let gets = AtomicUsize::new(0);
            for stream in listener.incoming().take(16).flatten() {
                let mut stream = stream;
                let Some(request) = read_request(&mut stream) else {
                    continue;
                };
                let (status, answer) = jmap_answer(&url, &gets, &request, &mock);
                sink.lock().unwrap().push(request);
                if write_response(&mut stream, status, &answer).is_err() {
                    break;
                }
            }
        });

        for key in [
            JMAP_URL_KEY,
            JMAP_USER_KEY,
            JMAP_PASS_KEY,
            SMTP_USER_KEY,
            SMTP_PASS_KEY,
            FROM_KEY,
            TO_KEY,
            TO_FALLBACK_KEY,
            "POKOIN_UPTIME_RESEND_API_KEY",
            "RESEND_API_KEY",
            "POKOIN_OPS_DRY_RUN",
            "POKOIN_OPS_DUMP_HTML",
            "POKOIN_RESEND_URL",
        ] {
            std::env::remove_var(key);
        }
        std::env::set_var(JMAP_URL_KEY, &base);
        std::env::set_var(FROM_KEY, "Pokoin alerts <no-reply@pokoin.com>");
        std::env::set_var(TO_KEY, "Giuseppe <owner@example.invalid>");
        let (user_key, pass_key) = if smtp_instead_of_jmap_keys {
            (SMTP_USER_KEY, SMTP_PASS_KEY)
        } else {
            (JMAP_USER_KEY, JMAP_PASS_KEY)
        };
        std::env::set_var(user_key, "no-reply@pokoin.com");
        std::env::set_var(pass_key, "s3cr3t");
        (seen, guard)
    }

    fn jmap_answer(base: &str, gets: &AtomicUsize, request: &Seen, mock: &Mock) -> (u16, String) {
        if request.request.starts_with("GET /.well-known/jmap") {
            if mock.redirect_session {
                return (307, "/jmap/session".to_string());
            }
            if gets.fetch_add(1, Ordering::SeqCst) < mock.flaky {
                return (429, r#"{"error":"too many"}"#.to_string());
            }
            let capability = if mock.primary_mail {
                JMAP_MAIL
            } else {
                JMAP_SUBMISSION
            };
            let session = format!(
                r#"{{"capabilities":{{"{JMAP_CORE}":{{"maxSizeUpload":33554432}}}},"accounts":{{"acct-1":{{"name":"pokoin","isPersonal":true}}}},"primaryAccounts":{{"{capability}":"acct-1"}},"apiUrl":"{base}/jmap/","session":"s-1","username":"no-reply@pokoin.com"}}"#
            );
            return (200, session);
        }
        if request.request.starts_with("GET /jmap/session") {
            if request.auth.is_empty() {
                let unauth = format!(
                    r#"{{"capabilities":{{"{JMAP_CORE}":{{"maxSizeUpload":33554432}}}},"accounts":{{}},"primaryAccounts":{{}},"apiUrl":"{base}/jmap/","session":"s-unauth","username":""}}"#
                );
                return (200, unauth);
            }
            let capability = if mock.primary_mail {
                JMAP_MAIL
            } else {
                JMAP_SUBMISSION
            };
            let session = format!(
                r#"{{"capabilities":{{"{JMAP_CORE}":{{"maxSizeUpload":33554432}}}},"accounts":{{"acct-1":{{"name":"pokoin","isPersonal":true}}}},"primaryAccounts":{{"{capability}":"acct-1"}},"apiUrl":"{base}/jmap/","session":"s-1","username":"no-reply@pokoin.com"}}"#
            );
            return (200, session);
        }
        if request.body.contains("Mailbox/get") {
            let mailboxes = if mock.with_roles {
                r#"[{"id":"m-inbox","role":null,"name":"Inbox"},{"id":"m-sent","role":"sent","name":"Sent"},{"id":"m-drafts","role":"drafts","name":"Drafts"}]"#
            } else {
                r#"[{"id":"m-inbox","role":"inbox","name":"Inbox"}]"#
            };
            let identities = r#"[{"id":"i-other","email":"someone-else@pokoin.com","name":"Someone"},{"id":"i-alert","email":"NO-REPLY@POKoin.com","name":"Pokoin alerts"}]"#;
            let query = format!(
                r#"{{"methodResponses":[["Mailbox/get",{{"accountId":"acct-1","notFound":[],"list":{mailboxes}}},"m0"],["Identity/get",{{"accountId":"acct-1","notFound":[],"list":{identities}}},"i0"]]}}"#
            );
            return (200, query);
        }
        if request.body.contains("Email/set") {
            let email = match mock.refused {
                Refused::Email => {
                    r#"{"accountId":"acct-1","notCreated":{"alert":{"type":"serverError","description":"the Sent mailbox is read-only"}}}"#
                }
                _ => {
                    r#"{"accountId":"acct-1","created":{"alert":{"id":"e-9","threadId":"t-9"}},"notCreated":{}}"#
                }
            };
            let submission = match mock.refused {
                Refused::Submission => {
                    r#"{"accountId":"acct-1","notCreated":{"alert":{"type":"invalidProperties","description":"no such identity"}}}"#
                }
                _ => {
                    r#"{"accountId":"acct-1","created":{"alert":{"id":"s-9","emailId":"e-9","identityId":"i-alert"}},"notCreated":{}}"#
                }
            };
            let sent = format!(
                r#"{{"methodResponses":[["Email/set",{email},"c0"],["EmailSubmission/set",{submission},"c1"]]}}"#
            );
            return (200, sent);
        }
        (
            404,
            r#"{"methodResponses":[["error",{"type":"unknownMethod"},"x0"]]}"#.to_string(),
        )
    }

    fn read_request(stream: &mut std::net::TcpStream) -> Option<Seen> {
        let mut buf: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        let head_end = loop {
            let n = stream.read(&mut chunk).ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let mut lines = head.lines();
        let request = lines.next()?.to_string();
        let mut length = 0usize;
        let mut auth = String::new();
        for line in lines {
            let Some((name, value)) = line.split_once(':') else {
                continue;
            };
            let value = value.trim().to_string();
            match name.trim().to_ascii_lowercase().as_str() {
                "content-length" => length = value.parse().unwrap_or(0),
                "authorization" => auth = value,
                _ => {}
            }
        }
        while buf.len() < head_end + length {
            let n = match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            buf.extend_from_slice(&chunk[..n]);
        }
        let body_end = (head_end + length).min(buf.len());
        Some(Seen {
            request,
            auth,
            body: String::from_utf8_lossy(&buf[head_end..body_end]).to_string(),
        })
    }

    fn write_response(
        stream: &mut std::net::TcpStream,
        status: u16,
        body: &str,
    ) -> std::io::Result<()> {
        if status == 307 {
            let head = format!(
                "HTTP/1.1 307 Temporary Redirect\r\nlocation: {body}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n"
            );
            stream.write_all(head.as_bytes())?;
            return stream.flush();
        }
        let reason = if status == 429 {
            "Too Many Requests"
        } else {
            "OK"
        };
        let head = format!(
            "HTTP/1.1 {status} {reason}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes())?;
        stream.write_all(body.as_bytes())?;
        stream.flush()
    }

    fn requests(seen: &SeenList) -> Vec<Seen> {
        seen.lock()
            .unwrap()
            .iter()
            .map(|r| Seen {
                request: r.request.clone(),
                auth: r.auth.clone(),
                body: r.body.clone(),
            })
            .collect()
    }

    /// The whole JMAP path: the session, one query, one create-and-submit.
    #[test]
    fn send_html_delivers_through_jmap_end_to_end() {
        let (seen, _g) = jmap_env(
            Mock {
                flaky: 0,
                primary_mail: true,
                with_roles: true,
                redirect_session: false,
                refused: Refused::Nothing,
            },
            false,
        );
        let html = "<html><body><p>nezopt is out of space</p></body></html>";
        send_html("[pokoin nezopt] disk full", "the disk is at 97%", html).unwrap();

        let got = requests(&seen);
        let paths: Vec<&str> = got.iter().map(|r| r.request.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "GET /.well-known/jmap HTTP/1.1",
                "POST /jmap/ HTTP/1.1",
                "POST /jmap/ HTTP/1.1"
            ],
            "{paths:?}"
        );
        assert_eq!(
            got[0].auth,
            format!("Basic {}", base64_encode(b"no-reply@pokoin.com:s3cr3t"))
        );
        assert_eq!(got[1].auth, got[0].auth);

        let query = &got[1].body;
        assert!(
            query.contains(JMAP_CORE)
                && query.contains(JMAP_MAIL)
                && query.contains(JMAP_SUBMISSION),
            "{query}"
        );
        assert!(
            query.contains("\"Mailbox/get\"") && query.contains("\"Identity/get\""),
            "{query}"
        );
        assert!(query.contains("\"acct-1\""), "{query}");

        let send = &got[2].body;
        assert!(
            send.contains("\"Email/set\"") && send.contains("\"EmailSubmission/set\""),
            "{send}"
        );
        assert!(send.contains("\"#alert\""), "{send}");
        assert!(send.contains("\"m-sent\":true"), "{send}");
        assert!(send.contains("\"identityId\":\"i-alert\""), "{send}");
        assert!(
            send.contains("\"text/plain\"") && send.contains("\"text/html\""),
            "{send}"
        );
        assert!(send.contains("the disk is at 97%"), "{send}");
        assert!(send.contains("<p>nezopt is out of space</p>"), "{send}");
        assert!(send.contains("[pokoin nezopt] disk full"), "{send}");
        assert!(
            send.contains("\"mailFrom\":{\"email\":\"no-reply@pokoin.com\"}"),
            "{send}"
        );
        assert!(
            send.contains("\"rcptTo\":[{\"email\":\"owner@example.invalid\"}]"),
            "{send}"
        );
        assert!(
            send.contains("\"name\":\"Pokoin alerts\"") && send.contains("\"name\":\"Giuseppe\""),
            "{send}"
        );
        assert!(
            !send.contains("s3cr3t"),
            "the password must not reach the mail"
        );

        for key in [JMAP_URL_KEY, JMAP_USER_KEY, JMAP_PASS_KEY, FROM_KEY, TO_KEY] {
            std::env::remove_var(key);
        }
    }

    /// A 429 during discovery is retried, a session that names only a submission account is enough,
    /// an account with no role-tagged mailbox uses its first one, and the SMTP keys may carry the
    /// credentials instead of the JMAP ones.
    #[test]
    fn send_html_retries_jmap_and_falls_back_to_the_smtp_keys() {
        let (seen, _g) = jmap_env(
            Mock {
                flaky: 1,
                primary_mail: false,
                with_roles: false,
                redirect_session: false,
                refused: Refused::Nothing,
            },
            true,
        );
        send_html("[pokoin pi] back", "the site is back up", "<p>back</p>").unwrap();

        let got = requests(&seen);
        let paths: Vec<&str> = got.iter().map(|r| r.request.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "GET /.well-known/jmap HTTP/1.1",
                "GET /.well-known/jmap HTTP/1.1",
                "POST /jmap/ HTTP/1.1",
                "POST /jmap/ HTTP/1.1"
            ],
            "{paths:?}"
        );
        assert!(got[1].body.is_empty());
        let query = &got[2].body;
        assert!(
            query.contains("\"Mailbox/get\"") && query.contains("\"Identity/get\""),
            "{query}"
        );
        // No mailbox of the account carries a role, so the alert goes to the first one.
        let send = &got[3].body;
        assert!(send.contains("\"m-inbox\":true"), "{send}");

        for key in [JMAP_URL_KEY, SMTP_USER_KEY, SMTP_PASS_KEY, FROM_KEY, TO_KEY] {
            std::env::remove_var(key);
        }
    }

    /// RFC 8620 /.well-known/jmap redirects (307) to /jmap/session on Stalwart; Basic auth must
    /// stay attached across that same-host redirect so Stalwart returns primaryAccounts.
    #[test]
    fn send_html_preserves_basic_auth_across_well_known_jmap_redirect() {
        let (seen, _g) = jmap_env(
            Mock {
                flaky: 0,
                primary_mail: true,
                with_roles: true,
                redirect_session: true,
                refused: Refused::Nothing,
            },
            false,
        );
        send_html("[pokoin nespc] redirect test", "ok", "<p>ok</p>").unwrap();

        let got = requests(&seen);
        let paths: Vec<&str> = got.iter().map(|r| r.request.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "GET /.well-known/jmap HTTP/1.1",
                "GET /jmap/session HTTP/1.1",
                "POST /jmap/ HTTP/1.1",
                "POST /jmap/ HTTP/1.1"
            ],
            "{paths:?}"
        );
        let expected_auth = format!("Basic {}", base64_encode(b"no-reply@pokoin.com:s3cr3t"));
        assert_eq!(got[0].auth, expected_auth);
        assert_eq!(got[1].auth, expected_auth);

        for key in [JMAP_URL_KEY, JMAP_USER_KEY, JMAP_PASS_KEY, FROM_KEY, TO_KEY] {
            std::env::remove_var(key);
        }
    }

    #[test]
    fn send_html_reports_a_jmap_create_the_server_refused() {
        for (refused, method, why) in [
            (Refused::Email, "Email/set", "the Sent mailbox is read-only"),
            (
                Refused::Submission,
                "EmailSubmission/set",
                "no such identity",
            ),
        ] {
            let (seen, _g) = jmap_env(
                Mock {
                    flaky: 0,
                    primary_mail: true,
                    with_roles: true,
                    redirect_session: false,
                    refused,
                },
                false,
            );
            let err = send_html("down", "the writer is down", "<p>down</p>")
                .unwrap_err()
                .to_string();
            assert!(
                err.contains(&format!("jmap: {method} refused the alert")),
                "{err}"
            );
            assert!(err.contains(why), "{err}");
            assert_eq!(requests(&seen).len(), 3);

            for key in [JMAP_URL_KEY, JMAP_USER_KEY, JMAP_PASS_KEY, FROM_KEY, TO_KEY] {
                std::env::remove_var(key);
            }
        }
    }

    #[test]
    fn jmap_needs_both_credentials_and_resend_stays_the_fallback() {
        let _g = mail_env();
        for key in [
            JMAP_URL_KEY,
            JMAP_USER_KEY,
            JMAP_PASS_KEY,
            SMTP_USER_KEY,
            SMTP_PASS_KEY,
            FROM_KEY,
            TO_KEY,
            TO_FALLBACK_KEY,
            "POKOIN_UPTIME_RESEND_API_KEY",
            "RESEND_API_KEY",
            "POKOIN_OPS_DRY_RUN",
        ] {
            std::env::remove_var(key);
        }
        std::env::set_var(FROM_KEY, "Pokoin alerts <no-reply@pokoin.com>");
        std::env::set_var(TO_KEY, "owner@example.invalid");

        std::env::set_var(JMAP_URL_KEY, "https://mail.pokoin.com");
        let err = send("s", "b").unwrap_err().to_string();
        assert!(
            err.contains(JMAP_USER_KEY) && err.contains(SMTP_USER_KEY),
            "{err}"
        );
        std::env::set_var(JMAP_USER_KEY, "no-reply@pokoin.com");
        let err = send("s", "b").unwrap_err().to_string();
        assert!(
            err.contains(JMAP_PASS_KEY) && err.contains(SMTP_PASS_KEY),
            "{err}"
        );

        // Plain http to another host is refused before a byte of the password leaves.
        std::env::set_var(JMAP_PASS_KEY, "s3cr3t");
        std::env::set_var(JMAP_URL_KEY, "http://mail.pokoin.com");
        let err = send("s", "b").unwrap_err().to_string();
        assert!(err.contains("https"), "{err}");

        // With no JMAP base URL the old Resend path is what answers.
        std::env::remove_var(JMAP_URL_KEY);
        let err = send("s", "b").unwrap_err().to_string();
        assert!(err.contains("RESEND_API_KEY"), "{err}");

        for key in [JMAP_URL_KEY, JMAP_USER_KEY, JMAP_PASS_KEY, FROM_KEY, TO_KEY] {
            std::env::remove_var(key);
        }
    }

    // One test owns every mail key: tests share the process environment.
    #[test]
    fn recipient_and_sender_come_only_from_configuration() {
        let _g = mail_env();
        for k in [
            TO_KEY,
            TO_FALLBACK_KEY,
            FROM_KEY,
            "POKOIN_OPS_DRY_RUN",
            JMAP_URL_KEY,
            JMAP_USER_KEY,
            JMAP_PASS_KEY,
        ] {
            std::env::remove_var(k);
        }
        let err = recipient().unwrap_err().to_string();
        assert!(err.contains("not configured"), "{err}");
        assert!(err.contains(TO_KEY), "{err}");
        assert!(!err.contains('@'), "error must not name an address: {err}");
        let err = sender().unwrap_err().to_string();
        assert!(err.contains("not configured"), "{err}");
        assert!(err.contains(FROM_KEY), "{err}");
        assert!(!err.contains('@'), "error must not name an address: {err}");

        std::env::set_var(TO_FALLBACK_KEY, "alerts@example.invalid");
        assert_eq!(recipient().unwrap(), "alerts@example.invalid");
        std::env::remove_var(TO_FALLBACK_KEY);
        std::env::set_var(TO_KEY, "alerts@example.invalid");
        assert_eq!(recipient().unwrap(), "alerts@example.invalid");
        std::env::set_var(FROM_KEY, "Alerts <alerts@example.invalid>");
        assert_eq!(sender().unwrap(), "Alerts <alerts@example.invalid>");

        // The only send() call: dry-run returns before any network access.
        std::env::set_var("POKOIN_OPS_DRY_RUN", "1");
        assert!(send("s", "b").is_ok());

        for k in [TO_KEY, FROM_KEY, "POKOIN_OPS_DRY_RUN"] {
            std::env::remove_var(k);
        }
    }
}
