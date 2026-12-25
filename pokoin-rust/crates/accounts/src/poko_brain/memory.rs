//! Honcho v3 memory for one Poko turn.
//!
//! The read is one session-context GET (summary, the user's representation from
//! Poko's perspective, and the peer card). Semantic search is appended only when
//! the config enables it. The write, after a real answer, get-or-creates the
//! peers and the session and posts the two messages. It does not call
//! `peer.chat`. Memory is off when the URL is unset.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value as Json};

use crate::http::{HttpRequest, HttpResponse, SharedTransport};

/// Hermes `safeId`: `` `${prefix}_${String(value || "anonymous").replace(/[^a-zA-Z0-9_-]/g, "_")}` ``.
pub(crate) fn safe_id(prefix: &str, value: &str) -> String {
    let raw = if value.is_empty() { "anonymous" } else { value };
    let mut out = String::with_capacity(prefix.len() + 1 + raw.len());
    out.push_str(prefix);
    out.push('_');
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    out
}

pub(crate) fn user_peer_id(user_id: &str) -> String {
    safe_id("poko_user", user_id)
}

pub(crate) fn honcho_session_id(session_id: &str) -> String {
    safe_id("poko_session", session_id)
}

/// The pair of Honcho ids one turn reads and writes, and where each came from. `None` means the
/// turn carries no member at all.
///
/// The block a read renders is headed "What Poko remembers about this user". That is Poko's own
/// claim only when this file derived the peer from the member id; a caller that hands in an override
/// has decided who the peer is. So the ids go to the log with their source, and the header is not
/// repeated anywhere as if it had been checked here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemoryIds {
    pub peer_id: String,
    pub session_id: String,
    /// A caller named this peer, instead of it coming from the member id.
    pub peer_from_caller: bool,
    /// A caller named this session, instead of it coming from the turn.
    pub session_from_caller: bool,
}

impl MemoryIds {
    /// What the read addressed, in the words the turn log uses for it.
    pub(crate) fn read_scope(&self) -> String {
        let peer = if self.peer_from_caller {
            "caller"
        } else {
            "member id"
        };
        let session = if self.session_from_caller {
            "caller"
        } else {
            "turn"
        };
        format!(
            "peer {} from {peer}, session {} from {session}",
            self.peer_id, self.session_id
        )
    }
}

/// One pair of Honcho ids for the turn, or `None` when the turn carries no member at all. An
/// override is used as-is after a defensive sanitize (no prefix). An empty override is ignored.
///
/// `safe_id` on an empty input gives `poko_user_anonymous`, which is a peer rather than a member:
/// several strangers' turns would gather in one place. A caller with no member id and no override
/// gets nothing, and so neither reads nor writes memory.
pub(crate) fn resolve_memory_ids(
    user_id: &str,
    session_id: &str,
    peer_override: Option<&str>,
    session_override: Option<&str>,
) -> Option<MemoryIds> {
    let (peer_id, peer_from_caller) = match honcho_override(peer_override) {
        Some(peer) => (peer, true),
        None if user_id.trim().is_empty() => return None,
        None => (user_peer_id(user_id), false),
    };
    let (session_id, session_from_caller) = match honcho_override(session_override) {
        Some(session) => (session, true),
        None => (
            honcho_session_id(if session_id.is_empty() {
                user_id
            } else {
                session_id
            }),
            false,
        ),
    };
    Some(MemoryIds {
        peer_id,
        session_id,
        peer_from_caller,
        session_from_caller,
    })
}

fn honcho_override(value: Option<&str>) -> Option<String> {
    let raw = value?.trim();
    if raw.is_empty() {
        return None;
    }
    Some(sanitize_honcho_id(raw))
}

fn sanitize_honcho_id(value: &str) -> String {
    value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

const DEFAULT_WORKSPACE: &str = "poko-peer1";
const DEFAULT_AGENT_PEER: &str = "poko";
const DEFAULT_TIMEOUT_MS: u64 = 1_500;
const MIN_TIMEOUT_MS: u64 = 200;
const MAX_TIMEOUT_MS: u64 = 5_000;
const CONTEXT_TOKENS: u32 = 4_000;
const SEARCH_TOP_K: u32 = 5;
const MAX_CONCLUSIONS: u32 = 20;
const MEMORY_CHAR_CAP: usize = 3_000;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const MEMORY_HEADER: &str =
    "What Poko remembers about this user (from earlier chats; prefer today's tool data):";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HonchoConfig {
    pub base_url: Option<String>,
    /// Every address from `POKO_BRAIN_HONCHO_URL` (comma-separated), in order. The Pi uses its
    /// localhost tunnel, k3s pods the overflow bridge; a connection failure tries the next one.
    pub base_urls: Vec<String>,
    pub api_key: Option<String>,
    pub workspace: String,
    pub agent_peer: String,
    pub timeout: Duration,
    /// When set, the context GET also sends `search_query`, `search_top_k`, and `max_conclusions`.
    pub search: bool,
}

impl HonchoConfig {
    pub(crate) fn disabled() -> Self {
        Self {
            base_url: None,
            base_urls: Vec::new(),
            api_key: None,
            workspace: DEFAULT_WORKSPACE.to_string(),
            agent_peer: DEFAULT_AGENT_PEER.to_string(),
            timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
            search: false,
        }
    }

    pub(crate) fn from_lookup(lookup: &impl Fn(&str) -> Option<String>) -> Self {
        let base_urls: Vec<String> = lookup("POKO_BRAIN_HONCHO_URL")
            .unwrap_or_default()
            .split(',')
            .map(|value| value.trim().trim_end_matches('/').to_string())
            .filter(|value| !value.is_empty())
            .collect();
        let Some(base_url) = base_urls.first().cloned().map(Some) else {
            return Self::disabled();
        };
        let api_key = lookup("POKO_BRAIN_HONCHO_API_KEY")
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        let workspace = lookup("POKO_BRAIN_HONCHO_WORKSPACE")
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_WORKSPACE.to_string());
        let agent_peer = lookup("POKO_BRAIN_HONCHO_AGENT_PEER")
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_AGENT_PEER.to_string());
        Self {
            base_url,
            base_urls,
            api_key,
            workspace,
            agent_peer,
            timeout: Duration::from_millis(timeout_ms(lookup("POKO_BRAIN_HONCHO_TIMEOUT_MS"))),
            search: search_enabled(lookup("POKO_BRAIN_HONCHO_SEARCH")),
        }
    }

    pub(crate) fn enabled(&self) -> bool {
        self.base_url.is_some()
    }

    fn bases(&self) -> Vec<String> {
        if self.base_urls.is_empty() {
            self.base_url.iter().cloned().collect()
        } else {
            self.base_urls.clone()
        }
    }

    /// The address that answered last, else the first one.
    fn active_base(&self) -> String {
        let bases = self.bases();
        let index = ACTIVE_BASE.load(Ordering::Relaxed);
        bases
            .get(index)
            .or_else(|| bases.first())
            .cloned()
            .unwrap_or_default()
    }
}

static ACTIVE_BASE: AtomicUsize = AtomicUsize::new(0);

fn search_enabled(raw: Option<String>) -> bool {
    let Some(value) = raw else {
        return false;
    };
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "true" | "1" | "yes"
    )
}

fn timeout_ms(raw: Option<String>) -> u64 {
    let Some(text) = raw
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    else {
        return DEFAULT_TIMEOUT_MS;
    };
    match text.parse::<u64>() {
        Ok(ms) => ms.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS),
        Err(_) => DEFAULT_TIMEOUT_MS,
    }
}

pub(crate) struct MemoryRead {
    pub block: String,
    pub elapsed_ms: u64,
    pub chars: u64,
}

impl MemoryRead {
    pub(crate) fn empty(elapsed_ms: u64) -> Self {
        Self {
            block: String::new(),
            elapsed_ms,
            chars: 0,
        }
    }
}

/// Session context for this user, bounded by [`HonchoConfig::timeout`].
pub(crate) async fn load(
    transport: &SharedTransport,
    config: &HonchoConfig,
    peer_id: &str,
    session_id: &str,
    user_message: &str,
) -> MemoryRead {
    if !config.enabled() {
        return MemoryRead::empty(0);
    }
    let started = Instant::now();
    let fetch = fetch_context(transport, config, peer_id, session_id, user_message);
    match tokio::time::timeout(config.timeout, fetch).await {
        Ok(Ok(block)) => {
            let chars = u64::try_from(block.chars().count()).unwrap_or(u64::MAX);
            MemoryRead {
                block,
                elapsed_ms: elapsed_ms(started),
                chars,
            }
        }
        Ok(Err(error)) => {
            tracing::warn!(error = %error, "poko-brain memory unavailable");
            MemoryRead::empty(elapsed_ms(started))
        }
        Err(_) => {
            tracing::warn!("poko-brain memory timed out");
            MemoryRead::empty(elapsed_ms(started))
        }
    }
}

pub(crate) struct RememberTurn {
    pub peer_id: String,
    pub session_id: String,
    pub user_text: String,
    pub assistant_text: String,
}

/// Saves the turn without blocking the reply. Logs `memory_saved` when it finishes.
pub(crate) fn spawn_remember(transport: SharedTransport, config: HonchoConfig, turn: RememberTurn) {
    if !config.enabled() {
        return;
    }
    tokio::spawn(async move {
        let saved =
            match tokio::time::timeout(WRITE_TIMEOUT, remember(&transport, &config, &turn)).await {
                Ok(Ok(())) => true,
                Ok(Err(error)) => {
                    tracing::warn!(error = %error, "poko-brain memory write failed");
                    false
                }
                Err(_) => {
                    tracing::warn!("poko-brain memory write timed out");
                    false
                }
            };
        tracing::info!(memory_saved = saved, "poko-brain memory write");
    });
}

async fn fetch_context(
    transport: &SharedTransport,
    config: &HonchoConfig,
    peer_id: &str,
    session_id: &str,
    user_message: &str,
) -> Result<String, MemoryError> {
    let url = context_url(config, peer_id, session_id, user_message);
    let response = execute(transport, config, "GET", url, None, config.timeout).await?;
    let body = response.json_value().ok_or(MemoryError::Body)?;
    Ok(render_context(&body))
}

fn context_url(
    config: &HonchoConfig,
    peer_id: &str,
    session_id: &str,
    user_message: &str,
) -> String {
    let base = config.active_base();
    let workspace = encode_component(&config.workspace);
    let session = encode_component(session_id);
    let mut query = format!(
        "summary=true&tokens={CONTEXT_TOKENS}&peer_target={}&peer_perspective={}",
        encode_component(peer_id),
        encode_component(&config.agent_peer),
    );
    let message = user_message.trim();
    if config.search && !message.is_empty() {
        query.push_str("&search_query=");
        query.push_str(&encode_component(message));
        query.push_str(&format!(
            "&search_top_k={SEARCH_TOP_K}&max_conclusions={MAX_CONCLUSIONS}"
        ));
    }
    format!("{base}/v3/workspaces/{workspace}/sessions/{session}/context?{query}")
}

async fn remember(
    transport: &SharedTransport,
    config: &HonchoConfig,
    turn: &RememberTurn,
) -> Result<(), MemoryError> {
    let user_peer = turn.peer_id.clone();
    let agent_peer = config.agent_peer.clone();
    let session = turn.session_id.clone();
    let workspace = encode_component(&config.workspace);
    let base = config.active_base();
    let root = format!("{base}/v3/workspaces/{workspace}");

    execute(
        transport,
        config,
        "POST",
        format!("{root}/peers"),
        Some(&json!({ "id": user_peer })),
        WRITE_TIMEOUT,
    )
    .await?;
    execute(
        transport,
        config,
        "POST",
        format!("{root}/peers"),
        Some(&json!({ "id": agent_peer })),
        WRITE_TIMEOUT,
    )
    .await?;
    execute(
        transport,
        config,
        "POST",
        format!("{root}/sessions"),
        Some(&json!({ "id": session })),
        WRITE_TIMEOUT,
    )
    .await?;

    let mut peers = Map::new();
    peers.insert(user_peer.clone(), json!({}));
    peers.insert(agent_peer.clone(), json!({}));
    let session_path = encode_component(&session);
    execute(
        transport,
        config,
        "POST",
        format!("{root}/sessions/{session_path}/peers"),
        Some(&Json::Object(peers)),
        WRITE_TIMEOUT,
    )
    .await?;
    execute(
        transport,
        config,
        "POST",
        format!("{root}/sessions/{session_path}/messages"),
        Some(&json!({
            "messages": [
                message_body(&user_peer, &turn.user_text, "user"),
                message_body(&agent_peer, &turn.assistant_text, "assistant"),
            ]
        })),
        WRITE_TIMEOUT,
    )
    .await?;
    Ok(())
}

fn message_body(peer_id: &str, content: &str, role: &str) -> Json {
    json!({
        "content": content,
        "peer_id": peer_id,
        "metadata": {
            "channel": "pokoin-web",
            "role": role,
            "source": "poko-brain",
        }
    })
}

async fn execute(
    transport: &SharedTransport,
    config: &HonchoConfig,
    method: &str,
    url: String,
    body: Option<&Json>,
    timeout: Duration,
) -> Result<HttpResponse, MemoryError> {
    let first = execute_once(transport, config, method, url.clone(), body, timeout).await;
    if !matches!(first, Err(MemoryError::Request)) {
        return first;
    }
    let bases = config.bases();
    let current = config.active_base();
    if bases.len() < 2 || !url.starts_with(&current) {
        return first;
    }
    for (index, base) in bases.iter().enumerate() {
        if *base == current {
            continue;
        }
        let retry_url = format!("{base}{}", &url[current.len()..]);
        let attempt = execute_once(transport, config, method, retry_url, body, timeout).await;
        if !matches!(attempt, Err(MemoryError::Request)) {
            ACTIVE_BASE.store(index, Ordering::Relaxed);
            return attempt;
        }
    }
    first
}

async fn execute_once(
    transport: &SharedTransport,
    config: &HonchoConfig,
    method: &str,
    url: String,
    body: Option<&Json>,
    timeout: Duration,
) -> Result<HttpResponse, MemoryError> {
    let mut request = HttpRequest::new(method, url).timeout(timeout);
    if let Some(key) = &config.api_key {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    if let Some(body) = body {
        request = request.json(body).map_err(|_| MemoryError::Body)?;
    }
    let response = transport
        .execute(request)
        .await
        .map_err(|_| MemoryError::Request)?;
    if !response.is_success() {
        return Err(MemoryError::Status(response.status));
    }
    Ok(response)
}

fn render_context(value: &Json) -> String {
    let mut parts = Vec::new();
    if let Some(summary) = summary_section(value.get("summary")) {
        parts.push(summary);
    }
    if let Some(text) = useful_text(value.get("peer_representation").and_then(Json::as_str)) {
        parts.push(format!("About this user:\n{text}"));
    }
    if let Some(card) = card_section(value.get("peer_card")) {
        parts.push(format!("Peer card:\n{card}"));
    }
    if parts.is_empty() {
        return String::new();
    }
    cap_chars(
        &format!("{MEMORY_HEADER}\n\n{}", parts.join("\n\n")),
        MEMORY_CHAR_CAP,
    )
}

fn summary_section(value: Option<&Json>) -> Option<String> {
    let value = value?;
    let (content, derived) = match value {
        Json::String(text) => (text.as_str(), ""),
        Json::Object(_) => (
            value.get("content").and_then(Json::as_str).unwrap_or(""),
            value.get("created_at").and_then(Json::as_str).unwrap_or(""),
        ),
        _ => return None,
    };
    let content = useful_text(Some(content))?;
    let head = if derived.is_empty() {
        "Session summary:".to_string()
    } else {
        format!("Session summary (derived {derived}):")
    };
    Some(format!("{head}\n{content}"))
}

fn card_section(value: Option<&Json>) -> Option<String> {
    let items = value?.as_array()?;
    let lines: Vec<&str> = items
        .iter()
        .filter_map(|item| useful_text(item.as_str()))
        .collect();
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

fn useful_text(text: Option<&str>) -> Option<&str> {
    let text = text?.trim();
    if text.is_empty() || text == "null" {
        None
    } else {
        Some(text)
    }
}

fn cap_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    text.chars().take(max_chars).collect()
}

fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 0x0f) as usize] as char);
            }
        }
    }
    out
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[derive(Debug)]
enum MemoryError {
    Request,
    Status(u16),
    Body,
}

impl std::fmt::Display for MemoryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Request => formatter.write_str("request failed"),
            Self::Status(status) => write!(formatter, "status {status}"),
            Self::Body => formatter.write_str("response was not json"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;

    use super::*;
    use crate::http::{HttpRequest, HttpResponse, HttpTransport, TransportError};

    /// Every request the memory path made, in the order it made them.
    struct Recorder {
        urls: Mutex<Vec<String>>,
    }

    impl Recorder {
        fn shared() -> Arc<Self> {
            Arc::new(Self {
                urls: Mutex::new(Vec::new()),
            })
        }

        fn urls(&self) -> Vec<String> {
            self.urls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        }
    }

    #[async_trait]
    impl HttpTransport for Recorder {
        async fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
            self.urls
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(format!("{} {}", request.method, request.url));
            Ok(HttpResponse::json(
                200,
                json!({ "workspace": {}, "session": {} }),
            ))
        }
    }

    fn honcho() -> HonchoConfig {
        HonchoConfig {
            base_url: Some("http://honcho.invalid".to_string()),
            base_urls: vec!["http://honcho.invalid".to_string()],
            api_key: None,
            workspace: DEFAULT_WORKSPACE.to_string(),
            agent_peer: DEFAULT_AGENT_PEER.to_string(),
            timeout: Duration::from_millis(200),
            search: false,
        }
    }

    fn envelope(ids: &MemoryIds) -> RememberTurn {
        RememberTurn {
            peer_id: ids.peer_id.clone(),
            session_id: ids.session_id.clone(),
            user_text: "Quanto costa Ampharos ex?".to_string(),
            assistant_text: "Il più basso è 240 PKN.".to_string(),
        }
    }

    /// The write goes to a peer this file named — the member's own id, or one a caller handed over.
    /// A turn with neither has no peer, and an id made up here would gather strangers in one place.
    #[tokio::test]
    async fn writes_an_envelope_only_for_an_id_it_built() {
        let recorder = Recorder::shared();
        let transport: SharedTransport = recorder.clone();
        let config = honcho();

        let nameless = resolve_memory_ids("", "", None, None);
        assert!(nameless.is_none(), "a turn with no member has no peer");
        if let Some(ids) = nameless {
            remember(&transport, &config, &envelope(&ids)).await.ok();
        }
        assert!(
            recorder.urls().is_empty(),
            "a turn with no ids wrote {:?}",
            recorder.urls()
        );

        let member = resolve_memory_ids("uid-7", "chat-7", None, None).expect("a member has ids");
        assert_eq!(member.peer_id, "poko_user_uid-7");
        assert_eq!(member.session_id, "poko_session_chat-7");
        remember(&transport, &config, &envelope(&member))
            .await
            .expect("the write goes through");
        let urls = recorder.urls();
        assert!(
            urls.iter()
                .any(|url| url.ends_with("/sessions/poko_session_chat-7/messages")),
            "{urls:?}"
        );
        assert!(
            urls.iter()
                .all(|url| url.contains("/workspaces/poko-peer1/")),
            "{urls:?}"
        );

        let overridden = resolve_memory_ids("", "", Some("agent-9"), Some("run-3"))
            .expect("a caller's id is enough on its own");
        assert_eq!(overridden.peer_id, "agent-9");
        assert_eq!(overridden.session_id, "run-3");
        let before = urls.len();
        remember(&transport, &config, &envelope(&overridden))
            .await
            .expect("the override is written to");
        assert!(
            recorder.urls()[before..]
                .iter()
                .any(|url| url.ends_with("/sessions/run-3/messages")),
            "{:?}",
            &recorder.urls()[before..]
        );
    }

    /// The block header says "about this user", which is Poko's own claim only when Poko picked the
    /// peer. The log line says what was addressed and who named it, so a caller-supplied peer is not
    /// read back as the member's.
    #[test]
    fn the_read_scope_and_the_override_are_logged() {
        let built = resolve_memory_ids("uid-7", "chat-7", None, None).expect("a member has ids");
        assert_eq!(
            built.read_scope(),
            "peer poko_user_uid-7 from member id, session poko_session_chat-7 from turn"
        );
        assert!(!built.peer_from_caller);
        assert!(!built.session_from_caller);

        let overridden =
            resolve_memory_ids("uid-7", "chat-7", Some("agent-9"), None).expect("a peer override");
        assert_eq!(overridden.peer_id, "agent-9");
        assert_eq!(overridden.session_id, "poko_session_chat-7");
        assert!(overridden.peer_from_caller);
        assert!(!overridden.session_from_caller);
        assert_eq!(
            overridden.read_scope(),
            "peer agent-9 from caller, session poko_session_chat-7 from turn"
        );

        // An override is sanitized before it is logged, so the line cannot carry a path separator.
        let messy = resolve_memory_ids("uid-7", "", Some("../secrets"), None).expect("a peer");
        assert_eq!(messy.peer_id, "___secrets", "{}", messy.peer_id);
        assert_eq!(messy.session_id, "poko_session_uid-7");
        assert!(
            messy.read_scope().contains("from caller"),
            "{}",
            messy.read_scope()
        );
    }

    /// A turn answered with memory switched off asks for nothing: the spawn returns before it has a
    /// task to hand to the runtime, so a disabled server costs no request and no wait.
    #[tokio::test]
    async fn a_disabled_memory_spawn_asks_for_nothing() {
        let recorder = Recorder::shared();
        let transport: SharedTransport = recorder.clone();
        let ids = resolve_memory_ids("uid-7", "chat-7", None, None).expect("a member has ids");
        spawn_remember(transport, HonchoConfig::disabled(), envelope(&ids));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(
            recorder.urls().is_empty(),
            "a turn with no memory server wrote {:?}",
            recorder.urls()
        );
    }
}
