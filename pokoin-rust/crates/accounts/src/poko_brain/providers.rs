//! OpenAI-compatible chat providers, with in-process cooldowns.
//!
//! A missing key or model skips that provider. Transport failures, a short list
//! of HTTP statuses, and an unusable body fall through to the next provider.
//! 401, 402 (out of credit) and 403 also mark the provider down for ten minutes.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value as Json};

use crate::http::{HttpRequest, TransportError};

use super::memory::HonchoConfig;
use super::sanitize;
use super::tools::{openai_tools, ModelToolCall};
use super::BrainDeps;

const DEFAULT_ORDER: &str = "deepseek,qoder,gemini";
const DEFAULT_CALL_TIMEOUT_MS: u64 = 15_000;
const DEFAULT_BUDGET_MS: u64 = 40_000;
const DEFAULT_MAX_ROUNDS: u32 = 3;
const DOWN_FOR: Duration = Duration::from_secs(10 * 60);
const TEMPERATURE: f64 = 0.4;
const MAX_TOKENS: u32 = 700;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrainMode {
    Hermes,
    Canary,
    Rust,
}

pub fn parse_mode(raw: Option<&str>) -> BrainMode {
    match raw.unwrap_or("").trim().to_ascii_lowercase().as_str() {
        "rust" => BrainMode::Rust,
        "canary" => BrainMode::Canary,
        _ => BrainMode::Hermes,
    }
}

/// `canary_list` entries are uids or emails (emails match case-insensitively).
pub fn brain_enabled(mode: BrainMode, canary_list: &str, uid: &str, email: &str) -> bool {
    match mode {
        BrainMode::Hermes => false,
        BrainMode::Rust => true,
        BrainMode::Canary => {
            canary_uid_match(canary_list, uid) || canary_email_match(canary_list, email)
        }
    }
}

pub fn canary_email_match(list: &str, email: &str) -> bool {
    let email = email.trim();
    if email.is_empty() || !email.contains('@') {
        return false;
    }
    list.split(',')
        .map(str::trim)
        .any(|item| item.contains('@') && item.eq_ignore_ascii_case(email))
}

pub fn canary_uid_match(list: &str, uid: &str) -> bool {
    let uid = uid.trim();
    if uid.is_empty() {
        return false;
    }
    list.split(',')
        .map(str::trim)
        .any(|item| !item.is_empty() && item == uid)
}

#[derive(Debug, Clone)]
pub struct Provider {
    pub name: String,
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub extra: Option<Json>,
}

#[derive(Debug, Clone)]
pub struct BrainConfig {
    pub providers: Vec<Provider>,
    pub call_timeout: Duration,
    pub budget: Duration,
    pub max_tool_rounds: u32,
    pub guard_url: Option<String>,
    pub guard_model: Option<String>,
    /// What to answer when the turn has nothing to say. Replaces the two standing lines, in place.
    pub empty_reply: Option<String>,
    pub memory: HonchoConfig,
}

/// Longer than this and the value is treated as a misconfiguration rather than a line: the answer
/// that reaches a member is one sentence.
const EMPTY_REPLY_MAX_CHARS: usize = 300;

impl BrainConfig {
    pub fn from_env() -> Self {
        Self::from_lookup(&|key| std::env::var(key).ok())
    }

    pub fn from_lookup(lookup: &impl Fn(&str) -> Option<String>) -> Self {
        let guard_url = non_empty(lookup("POKO_GUARD_URL"));
        let guard_model = non_empty(lookup("POKO_GUARD_MODEL"));
        let (guard_url, guard_model) = match (guard_url, guard_model) {
            (Some(url), Some(model)) => (Some(url), Some(model)),
            _ => (None, None),
        };
        Self {
            providers: providers_from(lookup),
            call_timeout: Duration::from_millis(positive_u64(
                lookup("POKO_BRAIN_CALL_TIMEOUT_MS"),
                DEFAULT_CALL_TIMEOUT_MS,
            )),
            budget: Duration::from_millis(positive_u64(
                lookup("POKO_BRAIN_BUDGET_MS"),
                DEFAULT_BUDGET_MS,
            )),
            max_tool_rounds: lookup("POKO_BRAIN_MAX_TOOL_ROUNDS")
                .and_then(|value| value.trim().parse::<u32>().ok())
                .unwrap_or(DEFAULT_MAX_ROUNDS),
            guard_url,
            guard_model,
            empty_reply: empty_reply_line(lookup("POKO_BRAIN_EMPTY_REPLY_MESSAGE")),
            memory: HonchoConfig::from_lookup(lookup),
        }
    }
}

/// The operator's line for a turn that has nothing to say. A blank is no line, and a value longer
/// than a sentence is treated as a misconfiguration: the standing lines of `sanitize` answer those
/// turns instead. The setting is never logged, and never joined to a line.
fn empty_reply_line(raw: Option<String>) -> Option<String> {
    let value = raw?.trim().to_string();
    if value.is_empty() || value.chars().count() > EMPTY_REPLY_MAX_CHARS {
        return None;
    }
    Some(value)
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn positive_u64(value: Option<String>, default: u64) -> u64 {
    value
        .and_then(|text| text.trim().parse::<u64>().ok())
        .filter(|parsed| *parsed > 0)
        .unwrap_or(default)
}

struct Preset {
    name: &'static str,
    base: Option<&'static str>,
    base_env: Option<&'static str>,
    key_env: &'static str,
    key_optional: bool,
    model_env: &'static str,
    default_model: Option<&'static str>,
}

fn presets() -> &'static [Preset] {
    &[
        Preset {
            name: "gemini",
            base: Some("https://generativelanguage.googleapis.com/v1beta/openai"),
            base_env: None,
            key_env: "GEMINI_API_KEY",
            key_optional: false,
            model_env: "POKO_BRAIN_GEMINI_MODEL",
            default_model: Some("gemini-2.5-flash-lite"),
        },
        Preset {
            name: "deepseek",
            base: Some("https://api.deepseek.com/v1"),
            base_env: None,
            key_env: "DEEPSEEK_API_KEY",
            key_optional: false,
            model_env: "POKO_BRAIN_DEEPSEEK_MODEL",
            default_model: Some("deepseek-flash"),
        },
        // The always-on qoder-free-gateway on surya; no key unless the gateway
        // is fronted with one. Unset POKO_BRAIN_QODER_URL skips the provider.
        Preset {
            name: "qoder",
            base: None,
            base_env: Some("POKO_BRAIN_QODER_URL"),
            key_env: "POKO_BRAIN_QODER_KEY",
            key_optional: true,
            model_env: "POKO_BRAIN_QODER_MODEL",
            default_model: Some("efficient"),
        },
        Preset {
            name: "openrouter",
            base: Some("https://openrouter.ai/api/v1"),
            base_env: None,
            key_env: "OPENROUTER_API_KEY",
            key_optional: false,
            model_env: "POKO_BRAIN_OPENROUTER_MODEL",
            default_model: None,
        },
        Preset {
            name: "local",
            base: None,
            base_env: Some("POKO_BRAIN_LOCAL_URL"),
            key_env: "POKO_BRAIN_LOCAL_KEY",
            key_optional: true,
            model_env: "POKO_BRAIN_LOCAL_MODEL",
            default_model: None,
        },
    ]
}

/// Request-body defaults per provider when `POKO_BRAIN_<NAME>_EXTRA` is unset.
fn default_extra(name: &str) -> Option<Json> {
    match name {
        "deepseek" => Some(serde_json::json!({ "thinking": { "type": "disabled" } })),
        _ => None,
    }
}

fn providers_from(lookup: &impl Fn(&str) -> Option<String>) -> Vec<Provider> {
    let order =
        non_empty(lookup("POKO_BRAIN_PROVIDERS")).unwrap_or_else(|| DEFAULT_ORDER.to_string());
    let mut providers = Vec::new();
    for name in order.split(',') {
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty() {
            continue;
        }
        let Some(preset) = presets().iter().find(|preset| preset.name == name) else {
            continue;
        };
        let base = preset
            .base
            .map(str::to_string)
            .or_else(|| preset.base_env.and_then(|key| non_empty(lookup(key))));
        let Some(base_url) = base else {
            continue;
        };
        let model = non_empty(lookup(preset.model_env))
            .or_else(|| preset.default_model.map(str::to_string));
        let Some(model) = model else {
            continue;
        };
        let api_key = non_empty(lookup(preset.key_env));
        if api_key.is_none() && !preset.key_optional {
            continue;
        }
        // POKO_BRAIN_<NAME>_EXTRA (a JSON object) is merged into that provider's
        // request body. DeepSeek Flash thinks by default and can spend the whole
        // max_tokens on reasoning, returning an empty answer (2026-10-16), so its
        // default turns thinking off.
        let extra_env = format!("POKO_BRAIN_{}_EXTRA", name.to_ascii_uppercase());
        let extra = non_empty(lookup(&extra_env))
            .and_then(|raw| {
                serde_json::from_str::<Json>(&raw)
                    .ok()
                    .filter(|value| value.is_object())
            })
            .or_else(|| default_extra(&name));
        providers.push(Provider {
            name,
            base_url,
            api_key,
            model,
            extra,
        });
    }
    providers
}

/// Process-wide 401-403 cooldown. Tests pass their own instance.
#[derive(Debug, Default)]
pub struct ProviderHealth {
    down_until: Mutex<HashMap<String, Instant>>,
}

impl ProviderHealth {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn process_wide() -> std::sync::Arc<Self> {
        static CELL: OnceLock<std::sync::Arc<ProviderHealth>> = OnceLock::new();
        CELL.get_or_init(|| std::sync::Arc::new(ProviderHealth::new()))
            .clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Instant>> {
        self.down_until
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    pub fn mark_down(&self, name: &str) {
        self.lock()
            .insert(name.to_string(), Instant::now() + DOWN_FOR);
    }

    pub fn is_down(&self, name: &str) -> bool {
        let mut map = self.lock();
        let now = Instant::now();
        map.retain(|_, until| *until > now);
        map.contains_key(name)
    }

    #[cfg(test)]
    pub(crate) fn suppressed_for(&self, name: &str) -> Option<Duration> {
        let until = *self.lock().get(name)?;
        until.checked_duration_since(Instant::now())
    }
}

pub(crate) fn chat_completions_url(base: &str) -> String {
    let base = base.trim().trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{base}/chat/completions")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolChoice {
    Auto,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CompleteOptions {
    pub choice: ToolChoice,
    pub include_tools: bool,
}

impl CompleteOptions {
    pub(crate) fn with_tools(choice: ToolChoice) -> Self {
        Self {
            choice,
            include_tools: true,
        }
    }

    pub(crate) fn plain_text() -> Self {
        Self {
            choice: ToolChoice::None,
            include_tools: false,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Completion {
    pub content: String,
    pub tool_calls: Vec<ModelToolCall>,
    pub assistant_message: Json,
    pub provider: String,
    pub model: String,
    pub attempts: u32,
    /// The provider ran out of the requested output length before the answer ended.
    pub stopped_at_limit: bool,
}

#[derive(Debug)]
pub(crate) enum CompleteError {
    Budget,
    Failed,
}

pub(crate) struct TurnBudget {
    started: Instant,
    budget: Duration,
}

impl TurnBudget {
    pub(crate) fn new(started: Instant, budget: Duration) -> Self {
        Self { started, budget }
    }

    pub(crate) fn remaining(&self) -> Option<Duration> {
        self.budget
            .checked_sub(self.started.elapsed())
            .filter(|left| !left.is_zero())
    }
}

pub(crate) async fn complete(
    deps: &BrainDeps,
    budget: &TurnBudget,
    messages: &[Json],
    options: CompleteOptions,
) -> Result<Completion, CompleteError> {
    if deps.config.providers.is_empty() {
        return Err(CompleteError::Failed);
    }
    let mut attempts = 0u32;
    let mut saw_provider = false;
    for provider in &deps.config.providers {
        if deps.health.is_down(&provider.name) {
            continue;
        }
        saw_provider = true;
        let Some(timeout) = budget.remaining() else {
            return Err(CompleteError::Budget);
        };
        let timeout = deps.config.call_timeout.min(timeout);
        attempts += 1;
        match call_provider(deps, budget, provider, messages, options, timeout).await {
            CallOutcome::Ready(mut completion) => {
                completion.attempts = attempts;
                return Ok(completion);
            }
            CallOutcome::Budget => return Err(CompleteError::Budget),
            CallOutcome::Fallback => continue,
            CallOutcome::Hard => return Err(CompleteError::Failed),
        }
    }
    if !saw_provider && budget.remaining().is_none() {
        return Err(CompleteError::Budget);
    }
    Err(CompleteError::Failed)
}

/// One call to a named provider (for markup recovery retry on the same provider).
pub(crate) async fn complete_named(
    deps: &BrainDeps,
    budget: &TurnBudget,
    provider_name: &str,
    messages: &[Json],
    options: CompleteOptions,
) -> Result<Completion, CompleteError> {
    let provider = deps
        .config
        .providers
        .iter()
        .find(|provider| provider.name == provider_name);
    let Some(provider) = provider else {
        return Err(CompleteError::Failed);
    };
    if deps.health.is_down(&provider.name) {
        return Err(CompleteError::Failed);
    }
    let Some(timeout) = budget.remaining() else {
        return Err(CompleteError::Budget);
    };
    let timeout = deps.config.call_timeout.min(timeout);
    match call_provider(deps, budget, provider, messages, options, timeout).await {
        CallOutcome::Ready(mut completion) => {
            completion.attempts = 1;
            Ok(completion)
        }
        CallOutcome::Budget => Err(CompleteError::Budget),
        CallOutcome::Fallback | CallOutcome::Hard => Err(CompleteError::Failed),
    }
}

enum CallOutcome {
    Ready(Completion),
    Budget,
    Fallback,
    Hard,
}

async fn call_provider(
    deps: &BrainDeps,
    budget: &TurnBudget,
    provider: &Provider,
    messages: &[Json],
    options: CompleteOptions,
    timeout: Duration,
) -> CallOutcome {
    let started = Instant::now();
    let url = chat_completions_url(&provider.base_url);
    let payload = request_body(provider, messages, options);
    let mut request = match HttpRequest::new("POST", url)
        .timeout(timeout)
        .json(&payload)
    {
        Ok(request) => request,
        Err(error) => {
            tracing::warn!(provider = %provider.name, error = %error, "poko-brain request encode failed");
            return CallOutcome::Hard;
        }
    };
    if let Some(key) = provider.api_key.as_deref() {
        request = request.header("authorization", format!("Bearer {key}"));
    }
    let response = match deps.transport.execute(request).await {
        Ok(response) => response,
        Err(error) => {
            let ms = elapsed_ms(started);
            log_call(&provider.name, &provider.model, ms, 0, 0);
            if matches!(error, TransportError::Timeout) && budget.remaining().is_none() {
                return CallOutcome::Budget;
            }
            return CallOutcome::Fallback;
        }
    };
    let ms = elapsed_ms(started);
    if matches!(response.status, 401..=403) {
        deps.health.mark_down(&provider.name);
        log_call(
            &provider.name,
            &provider.model,
            ms,
            i64::from(response.status),
            0,
        );
        return CallOutcome::Fallback;
    }
    if !response.is_success() {
        log_call(
            &provider.name,
            &provider.model,
            ms,
            i64::from(response.status),
            0,
        );
        return match response.status {
            408 | 409 | 425 | 429 | 500..=599 => CallOutcome::Fallback,
            _ => CallOutcome::Hard,
        };
    }
    let body = response.json_value().unwrap_or(Json::Null);
    let completion = match parse_completion(&body, provider) {
        Some(completion) if usable(options, &completion) => completion,
        _ => {
            log_call(
                &provider.name,
                &provider.model,
                ms,
                i64::from(response.status),
                0,
            );
            return CallOutcome::Fallback;
        }
    };
    log_call(
        &provider.name,
        &provider.model,
        ms,
        i64::from(response.status),
        completion.tool_calls.len(),
    );
    CallOutcome::Ready(completion)
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn log_call(provider: &str, model: &str, ms: u64, status: i64, tool_calls: usize) {
    tracing::info!(
        provider,
        model,
        ms,
        status,
        tool_calls,
        "poko-brain llm call"
    );
}

fn request_body(provider: &Provider, messages: &[Json], options: CompleteOptions) -> Json {
    let mut payload = Map::new();
    payload.insert("model".into(), json!(provider.model));
    payload.insert("temperature".into(), json!(TEMPERATURE));
    payload.insert("max_tokens".into(), json!(MAX_TOKENS));
    payload.insert("stream".into(), json!(false));
    payload.insert("messages".into(), Json::Array(messages.to_vec()));
    if options.include_tools {
        payload.insert("tools".into(), openai_tools());
        payload.insert(
            "tool_choice".into(),
            json!(match options.choice {
                ToolChoice::Auto => "auto",
                ToolChoice::None => "none",
            }),
        );
    }
    if let Some(extra) = provider.extra.as_ref().and_then(Json::as_object) {
        for (key, value) in extra {
            payload.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    Json::Object(payload)
}

fn usable(options: CompleteOptions, completion: &Completion) -> bool {
    let has_text = !completion.content.trim().is_empty();
    let has_tools = !completion.tool_calls.is_empty();
    let markup_leak =
        sanitize::contains_tool_markup(&completion.content) && completion.tool_calls.is_empty();
    if markup_leak && !options.include_tools {
        return false;
    }
    match options.choice {
        ToolChoice::Auto => has_text || has_tools,
        ToolChoice::None => has_text,
    }
}

fn parse_completion(body: &Json, provider: &Provider) -> Option<Completion> {
    let message = body.pointer("/choices/0/message")?;
    let content = match message.get("content") {
        Some(Json::String(text)) => text.clone(),
        _ => String::new(),
    };
    let mut tool_calls = Vec::new();
    if let Some(list) = message.get("tool_calls").and_then(Json::as_array) {
        for (index, call) in list.iter().enumerate() {
            let function = call.get("function").unwrap_or(call);
            let name = function
                .get("name")
                .and_then(Json::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if name.is_empty() {
                return None;
            }
            let arguments = match function.get("arguments") {
                Some(Json::String(text)) => parse_arguments(text)?,
                Some(object @ Json::Object(_)) => object.clone(),
                None | Some(Json::Null) => json!({}),
                Some(_) => return None,
            };
            let id = call
                .get("id")
                .and_then(Json::as_str)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("call_{index}"));
            tool_calls.push(ModelToolCall {
                id,
                name,
                arguments,
            });
        }
    }
    let assistant_message = assistant_message(&content, &tool_calls);
    let stopped_at_limit = body
        .pointer("/choices/0/finish_reason")
        .and_then(Json::as_str)
        .is_some_and(|reason| reason.eq_ignore_ascii_case("length"));
    Some(Completion {
        content,
        tool_calls,
        assistant_message,
        provider: provider.name.clone(),
        model: provider.model.clone(),
        attempts: 0,
        stopped_at_limit,
    })
}

fn assistant_message(content: &str, calls: &[ModelToolCall]) -> Json {
    if calls.is_empty() {
        return json!({ "role": "assistant", "content": content });
    }
    let tool_calls: Vec<Json> = calls
        .iter()
        .map(|call| {
            json!({
                "id": call.id,
                "type": "function",
                "function": {
                    "name": call.name,
                    "arguments": serde_json::to_string(&call.arguments).unwrap_or_else(|_| "{}".to_string()),
                }
            })
        })
        .collect();
    json!({
        "role": "assistant",
        "content": if content.is_empty() { Json::Null } else { json!(content) },
        "tool_calls": tool_calls,
    })
}

pub(crate) fn parse_arguments(raw: &str) -> Option<Json> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(json!({}));
    }
    if let Ok(value) = serde_json::from_str::<Json>(trimmed) {
        return value.as_object().cloned().map(Json::Object);
    }
    let repaired = repair_arguments(trimmed);
    serde_json::from_str::<Json>(&repaired)
        .ok()
        .and_then(|value| value.as_object().cloned().map(Json::Object))
}

fn repair_arguments(raw: &str) -> String {
    let mut text = raw.trim().to_string();
    if let Some(rest) = text.strip_prefix("```") {
        text = rest.trim_start().to_string();
        if let Some(rest) = text.strip_prefix("json") {
            text = rest.trim_start().to_string();
        }
        if let Some(rest) = text.strip_suffix("```") {
            text = rest.trim().to_string();
        }
    }
    static COMMAS: OnceLock<regex::Regex> = OnceLock::new();
    let commas = COMMAS.get_or_init(|| regex::Regex::new(r",(\s*[}\]])").expect("trailing comma"));
    commas.replace_all(&text, "$1").to_string()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use async_trait::async_trait;

    use crate::http::{HttpResponse, HttpTransport, SharedTransport};
    use crate::poko_brain::ToolRunner;

    use super::*;

    const QODER_URL: &str = "http://qoder-gateway.test/v1";
    const QODER_REPLY: &str = "Pikachu is an Electric-type Pokemon.";

    fn lookup<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |key: &str| {
            pairs
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.to_string())
        }
    }

    fn names(providers: &[Provider]) -> Vec<&str> {
        providers.iter().map(|p| p.name.as_str()).collect()
    }

    /// The line for a turn with nothing to say is one sentence or it is no line: blank, absent, and
    /// over-long all leave the standing rules in place.
    #[test]
    fn the_operator_line_has_to_be_a_line() {
        assert_eq!(empty_reply_line(None), None);
        assert_eq!(empty_reply_line(Some("   \n ".to_string())), None);
        assert_eq!(
            empty_reply_line(Some("  Come back in a moment.  ".to_string())),
            Some("Come back in a moment.".to_string())
        );
        let one_over = "a".repeat(EMPTY_REPLY_MAX_CHARS + 1);
        assert_eq!(
            empty_reply_line(Some(one_over)),
            None,
            "a paragraph is not a line"
        );
        let exact = "a".repeat(EMPTY_REPLY_MAX_CHARS);
        assert_eq!(
            empty_reply_line(Some(exact.clone())),
            Some(exact),
            "the bound itself is allowed"
        );
    }

    #[test]
    fn the_empty_reply_message_is_read_by_its_own_name() {
        let configured = BrainConfig::from_lookup(&lookup(&[
            ("DEEPSEEK_API_KEY", "sk-deepseek"),
            ("POKO_BRAIN_EMPTY_REPLY_MESSAGE", " Ask again in a moment. "),
        ]));
        assert_eq!(
            configured.empty_reply.as_deref(),
            Some("Ask again in a moment.")
        );
        let unset = BrainConfig::from_lookup(&lookup(&[("DEEPSEEK_API_KEY", "sk-deepseek")]));
        assert_eq!(unset.empty_reply, None);
        let too_long = format!("x{}", "y".repeat(EMPTY_REPLY_MAX_CHARS));
        let over = BrainConfig::from_lookup(&lookup(&[
            ("DEEPSEEK_API_KEY", "sk-deepseek"),
            ("POKO_BRAIN_EMPTY_REPLY_MESSAGE", &too_long),
        ]));
        assert_eq!(over.empty_reply, None);
    }

    /// DeepSeek answers `deepseek_status`; Qoder always answers with [`QODER_REPLY`].
    struct FailoverTransport {
        deepseek_status: u16,
        deepseek_hits: AtomicUsize,
        qoder_hits: AtomicUsize,
    }

    impl FailoverTransport {
        fn new(deepseek_status: u16) -> Self {
            Self {
                deepseek_status,
                deepseek_hits: AtomicUsize::new(0),
                qoder_hits: AtomicUsize::new(0),
            }
        }

        fn reset(&self) {
            self.deepseek_hits.store(0, Ordering::SeqCst);
            self.qoder_hits.store(0, Ordering::SeqCst);
        }

        fn deepseek_calls(&self) -> usize {
            self.deepseek_hits.load(Ordering::SeqCst)
        }

        fn qoder_calls(&self) -> usize {
            self.qoder_hits.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl HttpTransport for FailoverTransport {
        async fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
            if request.url.contains("deepseek") {
                self.deepseek_hits.fetch_add(1, Ordering::SeqCst);
                let body = json!({ "error": { "message": "Insufficient Balance" } });
                return Ok(HttpResponse::json(self.deepseek_status, body));
            }
            self.qoder_hits.fetch_add(1, Ordering::SeqCst);
            let body = json!({ "choices": [ { "message": { "content": QODER_REPLY } } ] });
            Ok(HttpResponse::json(200, body))
        }
    }

    struct NoTools;

    #[async_trait]
    impl ToolRunner for NoTools {
        async fn run(&self, _tool: &str, _params: &Json, _game: &str) -> Json {
            json!({ "ok": false, "error": "no tools in these tests" })
        }
    }

    fn brain_deps(
        providers: Vec<Provider>,
        transport: SharedTransport,
        health: Arc<ProviderHealth>,
    ) -> BrainDeps {
        BrainDeps {
            transport,
            tools: Arc::new(NoTools),
            config: BrainConfig {
                providers,
                call_timeout: Duration::from_secs(5),
                budget: Duration::from_secs(30),
                max_tool_rounds: 1,
                guard_url: None,
                guard_model: None,
                empty_reply: None,
                memory: HonchoConfig::disabled(),
            },
            health,
        }
    }

    #[test]
    fn default_order_skips_qoder_without_its_url() {
        let providers = providers_from(&lookup(&[
            ("DEEPSEEK_API_KEY", "sk-deepseek"),
            ("GEMINI_API_KEY", "sk-gemini"),
        ]));
        assert_eq!(names(&providers), ["deepseek", "gemini"]);
    }

    #[test]
    fn default_order_adds_qoder_when_its_url_is_set() {
        let providers = providers_from(&lookup(&[
            ("DEEPSEEK_API_KEY", "sk-deepseek"),
            ("GEMINI_API_KEY", "sk-gemini"),
            ("POKO_BRAIN_QODER_URL", QODER_URL),
        ]));
        assert_eq!(names(&providers), ["deepseek", "qoder", "gemini"]);
        assert_eq!(providers[1].base_url, QODER_URL);
        assert_eq!(providers[1].model, "efficient");
        assert!(providers[1].api_key.is_none());
    }

    #[test]
    fn qoder_key_is_optional_and_used_when_set() {
        let providers = providers_from(&lookup(&[
            ("DEEPSEEK_API_KEY", "sk-deepseek"),
            ("POKO_BRAIN_QODER_URL", QODER_URL),
            ("POKO_BRAIN_QODER_KEY", "sk-qoder"),
        ]));
        assert_eq!(names(&providers), ["deepseek", "qoder"]);
        assert_eq!(providers[1].api_key.as_deref(), Some("sk-qoder"));
    }

    #[tokio::test]
    async fn http_402_cools_down_deepseek_and_falls_back_to_qoder() {
        let providers = providers_from(&lookup(&[
            ("DEEPSEEK_API_KEY", "sk-deepseek"),
            ("POKO_BRAIN_QODER_URL", QODER_URL),
        ]));
        let stub = Arc::new(FailoverTransport::new(402));
        let transport: SharedTransport = stub.clone();
        let health = Arc::new(ProviderHealth::new());
        let deps = brain_deps(providers, transport, health.clone());
        let budget = TurnBudget::new(Instant::now(), Duration::from_secs(30));
        let messages = vec![json!({ "role": "user", "content": "Who is Pikachu?" })];
        let options = CompleteOptions::plain_text();

        let first = complete(&deps, &budget, &messages, options)
            .await
            .expect("402 falls back instead of failing the turn");
        assert_eq!(first.provider, "qoder");
        assert_eq!(first.attempts, 2);
        assert_eq!(stub.deepseek_calls(), 1);
        assert!(health.is_down("deepseek"));
        assert!(!health.is_down("qoder"));
        let suppressed = health.suppressed_for("deepseek").expect("cooldown");
        assert!(suppressed.as_millis() > 0 && suppressed <= DOWN_FOR);

        stub.reset();
        let second = complete(&deps, &budget, &messages, options)
            .await
            .expect("qoder answers while deepseek cools down");
        assert_eq!(second.provider, "qoder");
        assert_eq!(second.attempts, 1);
        assert_eq!(stub.deepseek_calls(), 0);
        assert_eq!(stub.qoder_calls(), 1);
    }

    fn scripted() -> Provider {
        Provider {
            name: "scripted".to_string(),
            base_url: "http://scripted.test/v1".to_string(),
            api_key: None,
            model: "scripted-model".to_string(),
            extra: None,
        }
    }

    #[test]
    fn a_reply_cut_by_the_provider_length_limit_is_recorded() {
        let provider = scripted();
        let cut = json!({
            "choices": [{ "message": { "content": "The list goes on and" }, "finish_reason": "length" }]
        });
        let whole = json!({
            "choices": [{ "message": { "content": "The list is here." }, "finish_reason": "stop" }]
        });
        let cut = parse_completion(&cut, &provider).expect("an answer");
        let whole = parse_completion(&whole, &provider).expect("an answer");
        assert!(
            cut.stopped_at_limit,
            "the provider said it ran out of length"
        );
        assert!(!whole.stopped_at_limit);
    }
}
