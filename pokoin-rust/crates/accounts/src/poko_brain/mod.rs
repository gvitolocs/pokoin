//! In-process Poko chat brain.
//!
//! One OpenAI-compatible call with native tool calling. Market tools run here,
//! in parallel. A second call happens only when tools ran. `POKO_BRAIN_MODE`
//! decides whether the website chat uses this path; any error falls back to Hermes.

mod cards;
mod lang;
mod memory;
mod prompt;
mod providers;
mod safety;
mod sanitize;
mod tools;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value as Json};

pub use memory::HonchoConfig;
pub use providers::{brain_enabled, parse_mode, BrainConfig, BrainMode, Provider, ProviderHealth};
pub use tools::{MarketToolRunner, ToolRunner};

use lang::Lang;
use providers::{
    complete, complete_named, CompleteError, CompleteOptions, Completion, ToolChoice, TurnBudget,
};
use tools::ExecutedTool;

#[derive(Debug, Clone)]
pub struct Turn {
    pub role: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct BrainInput {
    pub user_message: String,
    pub context_blocks: Vec<String>,
    pub history: Vec<Turn>,
    pub game: String,
    pub display_name: String,
    pub user_id: String,
    pub session_id: String,
    /// Already-safe Honcho peer id. `None` or empty uses `safe_id("poko_user", user_id)`.
    pub memory_peer_id: Option<String>,
    /// Already-safe Honcho session id. `None` or empty uses `safe_id("poko_session", session_id or user_id)`.
    pub memory_session_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ToolCallLog {
    pub name: String,
    pub params: Json,
    pub ms: u64,
    pub ok: bool,
}

#[derive(Debug, Clone)]
pub struct BrainReply {
    pub reply: String,
    pub cards: Vec<Json>,
    pub provider: String,
    pub model: String,
    pub llm_calls: u32,
    pub tool_calls: Vec<ToolCallLog>,
    pub elapsed_ms: u64,
    pub blocked: bool,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BrainError {
    #[error("poko-brain budget exhausted")]
    Budget,
    #[error("poko-brain providers failed")]
    ProvidersFailed,
}

pub struct BrainDeps {
    pub transport: crate::http::SharedTransport,
    pub tools: Arc<dyn ToolRunner>,
    pub config: BrainConfig,
    pub health: Arc<ProviderHealth>,
}

impl BrainDeps {
    /// Production wiring: the shared HTTP client, live market tools, env config.
    pub fn production(state: &crate::state::DomainState) -> Self {
        Self {
            transport: state.transport().clone(),
            tools: Arc::new(MarketToolRunner::new(state.clone())),
            config: BrainConfig::from_env(),
            health: ProviderHealth::process_wide(),
        }
    }
}

const HISTORY_TURNS: usize = 10;
const HISTORY_CHARS: usize = 6_000;
const NO_TOOLS_RETRY_SYSTEM: &str =
    "Tools are not available now. Answer the user in plain text using only the tool results above. If they are not enough, ask one short question.";

pub async fn reply(deps: &BrainDeps, input: BrainInput) -> Result<BrainReply, BrainError> {
    let started = Instant::now();
    if safety::chat_blocked(&input.user_id, &input.user_message) {
        log_memory(0, 0);
        return Ok(finished(
            started,
            safety::ABUSE_REPLY,
            Vec::new(),
            String::new(),
            String::new(),
            0,
            Vec::new(),
            true,
        ));
    }
    if safety::input_unsafe(deps, &input.user_message).await {
        log_memory(0, 0);
        return Ok(finished(
            started,
            safety::GUARD_INPUT_REPLY,
            Vec::new(),
            "guard".to_string(),
            deps.config.guard_model.clone().unwrap_or_default(),
            0,
            Vec::new(),
            false,
        ));
    }

    let (peer_id, honcho_session) = memory::resolve_memory_ids(
        &input.user_id,
        &input.session_id,
        input.memory_peer_id.as_deref(),
        input.memory_session_id.as_deref(),
    );
    let memory_read = memory::load(
        &deps.transport,
        &deps.config.memory,
        &peer_id,
        &honcho_session,
        &input.user_message,
    )
    .await;
    log_memory(memory_read.elapsed_ms, memory_read.chars);

    let want = lang::reply_lang(&input.user_message, &input.history);
    let own_words = lang::message_words(&input.user_message);
    let mut messages = base_messages(&input, &memory_read.block, want);
    let mut logs: Vec<ToolCallLog> = Vec::new();
    let mut payloads: Vec<Json> = Vec::new();
    let mut rounds = 0u32;
    let mut llm_calls = 0u32;
    let budget = TurnBudget::new(started, deps.config.budget);
    let max_rounds = deps.config.max_tool_rounds;
    let answer = loop {
        let choice = if rounds >= max_rounds {
            ToolChoice::None
        } else {
            ToolChoice::Auto
        };
        let step = match complete(
            deps,
            &budget,
            &messages,
            CompleteOptions::with_tools(choice),
        )
        .await
        {
            Ok(step) => step,
            Err(CompleteError::Budget) => return Err(BrainError::Budget),
            Err(CompleteError::Failed) => return Err(BrainError::ProvidersFailed),
        };
        llm_calls += step.attempts;
        let stop_for_answer = step.tool_calls.is_empty() || choice == ToolChoice::None;
        if stop_for_answer {
            let (fixed, extra_calls) =
                ensure_usable_answer(deps, &budget, &messages, step, rounds, max_rounds).await?;
            llm_calls += extra_calls;
            break fixed;
        }
        let ran = tools::run_round(deps, &input.game, &step.tool_calls).await;
        messages.push(step.assistant_message);
        for item in &ran {
            messages.push(tool_message(item));
            logs.push(ToolCallLog {
                name: item.name.clone(),
                params: item.arguments.clone(),
                ms: item.ms,
                ok: item.ok,
            });
            payloads.push(item.body.clone());
        }
        rounds += 1;
    };

    let mut text = sanitize::sanitize_poko_output(&answer.content);
    if sanitize::contains_tool_markup(&text) || text.trim().is_empty() {
        return Err(BrainError::ProvidersFailed);
    }
    if safety::output_unsafe(deps, &text).await {
        text = safety::GUARD_OUTPUT_REPLY.to_string();
        payloads.clear();
        log_lang(want, "skipped");
    } else {
        let (kept, extra_calls, outcome) =
            ensure_reply_language(deps, &budget, &messages, &answer, want, Some(&own_words)).await;
        llm_calls += extra_calls;
        text = sanitize::sanitize_poko_output(&kept);
        log_lang(want, outcome);
    }
    if answer.stopped_at_limit {
        text = sanitize::trim_incomplete_tail(&text);
    }
    let cards = if payloads.is_empty() {
        Vec::new()
    } else {
        cards::from_results(&payloads, &text)
    };
    memory::spawn_remember(
        deps.transport.clone(),
        deps.config.memory.clone(),
        memory::RememberTurn {
            peer_id,
            session_id: honcho_session,
            user_text: input.user_message.clone(),
            assistant_text: text.clone(),
        },
    );
    Ok(finished(
        started,
        &text,
        cards,
        answer.provider,
        answer.model,
        llm_calls,
        logs,
        false,
    ))
}

#[allow(clippy::too_many_arguments)]
fn finished(
    started: Instant,
    reply_text: &str,
    cards: Vec<Json>,
    provider: String,
    model: String,
    llm_calls: u32,
    tool_calls: Vec<ToolCallLog>,
    blocked: bool,
) -> BrainReply {
    BrainReply {
        reply: reply_text.to_string(),
        cards,
        provider,
        model,
        llm_calls,
        tool_calls,
        elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        blocked,
    }
}

fn log_memory(memory_ms: u64, memory_chars: u64) {
    tracing::info!(memory_ms, memory_chars, "poko-brain memory");
}

fn base_messages(input: &BrainInput, memory_block: &str, want: Lang) -> Vec<Json> {
    let mut messages = vec![json!({
        "role": "system",
        "content": prompt::system_prompt(&input.game),
    })];
    let mut blocks: Vec<String> = input
        .context_blocks
        .iter()
        .map(|block| block.trim().to_string())
        .filter(|block| !block.is_empty())
        .collect();
    if let Some(name) = public_display_name(&input.display_name) {
        blocks.push(format!("The signed-in display name is {name}."));
    }
    if !blocks.is_empty() {
        messages.push(json!({
            "role": "system",
            "content": blocks.join("\n\n"),
        }));
    }
    let memory_block = memory_block.trim();
    if !memory_block.is_empty() {
        messages.push(json!({
            "role": "system",
            "content": memory_block,
        }));
    }
    for turn in bound_history(&input.history) {
        messages.push(json!({ "role": turn.role, "content": turn.text }));
    }
    messages.push(json!({ "role": "system", "content": want.pin() }));
    messages.push(json!({ "role": "user", "content": input.user_message }));
    messages
}

fn public_display_name(name: &str) -> Option<&str> {
    let name = name.trim();
    if name.is_empty() || name.contains('@') {
        None
    } else {
        Some(name)
    }
}

fn bound_history(history: &[Turn]) -> Vec<Turn> {
    let mut kept: Vec<Turn> = history
        .iter()
        .filter(|turn| turn.role == "user" || turn.role == "assistant")
        .cloned()
        .collect();
    if kept.len() > HISTORY_TURNS {
        kept = kept.split_off(kept.len() - HISTORY_TURNS);
    }
    while text_chars(&kept) > HISTORY_CHARS && kept.len() > 1 {
        kept.remove(0);
    }
    if let Some(turn) = kept.first_mut() {
        if turn.text.chars().count() > HISTORY_CHARS {
            turn.text = turn.text.chars().take(HISTORY_CHARS).collect();
        }
    }
    kept
}

fn text_chars(turns: &[Turn]) -> usize {
    turns.iter().map(|turn| turn.text.chars().count()).sum()
}

fn tool_message(item: &ExecutedTool) -> Json {
    json!({
        "role": "tool",
        "tool_call_id": item.id,
        "content": item.text,
    })
}

fn answer_unusable(raw: &str) -> bool {
    sanitize::contains_tool_markup(raw) || sanitize::sanitize_poko_output(raw).trim().is_empty()
}

async fn ensure_usable_answer(
    deps: &BrainDeps,
    budget: &TurnBudget,
    messages: &[Json],
    answer: Completion,
    rounds: u32,
    max_rounds: u32,
) -> Result<(Completion, u32), BrainError> {
    if !answer_unusable(&answer.content) {
        return Ok((answer, 0));
    }
    if rounds < max_rounds && !answer.tool_calls.is_empty() {
        return Err(BrainError::ProvidersFailed);
    }

    tracing::info!(
        provider = %answer.provider,
        model = %answer.model,
        recovery = "no_tools_retry",
        "poko-brain caught tool markup in assistant text"
    );

    let mut retry_messages = messages.to_vec();
    retry_messages.push(json!({
        "role": "system",
        "content": NO_TOOLS_RETRY_SYSTEM,
    }));

    let mut extra_calls = 0u32;
    if let Ok(retry) = complete_named(
        deps,
        budget,
        &answer.provider,
        &retry_messages,
        CompleteOptions::plain_text(),
    )
    .await
    {
        extra_calls += retry.attempts;
        if !answer_unusable(&retry.content) {
            tracing::info!(
                provider = %retry.provider,
                model = %retry.model,
                recovery = "no_tools_retry_ok",
                "poko-brain recovered from tool markup"
            );
            return Ok((retry, extra_calls));
        }
    }

    tracing::info!(
        provider = %answer.provider,
        model = %answer.model,
        recovery = "provider_fallback",
        "poko-brain tool markup retry failed; trying next provider"
    );

    let fallback = complete(deps, budget, &retry_messages, CompleteOptions::plain_text()).await;
    match fallback {
        Ok(step) if !answer_unusable(&step.content) => {
            extra_calls += step.attempts;
            tracing::info!(
                provider = %step.provider,
                model = %step.model,
                recovery = "provider_fallback_ok",
                "poko-brain recovered from tool markup"
            );
            Ok((step, extra_calls))
        }
        Ok(_) => Err(BrainError::ProvidersFailed),
        Err(CompleteError::Budget) => Err(BrainError::Budget),
        Err(CompleteError::Failed) => Err(BrainError::ProvidersFailed),
    }
}

/// The language an answer reads as: as it stands, and again discounting the words the member
/// itself wrote, because an answer that quotes a card name is not written in that name's
/// language. `None` means the answer says nothing either way.
fn answer_lang(text: &str, ignore: Option<&HashSet<String>>) -> Option<Lang> {
    let direct = lang::detect(text);
    match ignore {
        Some(words) => direct.or_else(|| lang::detect_ignoring(text, words)),
        None => direct,
    }
}

/// A retry is worth taking only for an answer that reads as a language of its own. An answer too
/// short to read, or one in the pinned language, says what it says.
fn reads_as_other(text: &str, want: Lang, ignore: Option<&HashSet<String>>) -> bool {
    answer_lang(text, ignore).is_some_and(|found| found != want)
}

/// The one retry taken when the answer came back in another language than the member wrote in.
/// The retry replaces that answer only when it reads as the pinned language: a retry in a third
/// language, or too short to read, gives way to the first answer and is logged `retry-miss`. An
/// answer in the wrong language is still an answer, and is sent rather than an error. The third
/// value says which answer was sent.
async fn ensure_reply_language(
    deps: &BrainDeps,
    budget: &TurnBudget,
    messages: &[Json],
    answer: &Completion,
    want: Lang,
    ignore: Option<&HashSet<String>>,
) -> (String, u32, &'static str) {
    let shown = sanitize::sanitize_poko_output(&answer.content);
    if !reads_as_other(&shown, want, ignore) {
        return (answer.content.clone(), 0, "pinned");
    }
    let left = budget.remaining().unwrap_or(Duration::ZERO);
    if left < deps.config.call_timeout {
        return (answer.content.clone(), 0, "skipped");
    }
    let mut retry_messages = messages.to_vec();
    retry_messages.push(json!({ "role": "assistant", "content": &answer.content }));
    retry_messages.push(json!({ "role": "system", "content": want.retry_pin() }));
    let retry = complete_named(
        deps,
        budget,
        &answer.provider,
        &retry_messages,
        CompleteOptions::plain_text(),
    )
    .await;
    match retry {
        Ok(retry) => {
            let attempts = retry.attempts;
            let retried = sanitize::sanitize_poko_output(&retry.content);
            if answer_lang(&retried, ignore) == Some(want) {
                (retry.content, attempts, "retried")
            } else {
                (answer.content.clone(), attempts, "retry-miss")
            }
        }
        Err(_) => (answer.content.clone(), 0, "retry-failed"),
    }
}

fn log_lang(lang: Lang, outcome: &str) {
    tracing::info!(
        language = lang.code(),
        language_retry = outcome,
        "poko-brain answer language"
    );
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;
    use crate::http::{HttpRequest, HttpResponse, HttpTransport, TransportError};

    const QUESTION: &str = "Quanto costa Ampharos ex su Cardmarket in questo momento?";
    const ENGLISH_ANSWER: &str = "The lowest price is 240 PKN across three listings.";
    const ITALIAN_ANSWER: &str = "Il prezzo più basso è 240 PKN su tre inserzioni, costa poco.";

    fn answer_in(content: &str) -> Completion {
        Completion {
            content: content.to_string(),
            tool_calls: Vec::new(),
            assistant_message: json!({ "role": "assistant", "content": content }),
            provider: "scripted".to_string(),
            model: "scripted-model".to_string(),
            attempts: 1,
            stopped_at_limit: false,
        }
    }

    /// Answers handed back in order, with every request body recorded: the count is how many
    /// calls the turn cost, which is what the retry rule is about.
    struct RecordingTransport {
        calls: AtomicUsize,
        replies: Vec<String>,
        bodies: Mutex<Vec<Json>>,
    }

    impl RecordingTransport {
        fn new(replies: &[&str]) -> Self {
            Self {
                calls: AtomicUsize::new(0),
                replies: replies.iter().map(|text| text.to_string()).collect(),
                bodies: Mutex::new(Vec::new()),
            }
        }

        fn call_count(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }

        fn body_of(&self, index: usize) -> String {
            self.bodies
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .get(index)
                .map(Json::to_string)
                .unwrap_or_default()
        }
    }

    #[async_trait]
    impl HttpTransport for RecordingTransport {
        async fn execute(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
            let index = self.calls.fetch_add(1, Ordering::SeqCst);
            let body: Json = serde_json::from_slice(&request.body).unwrap_or(Json::Null);
            self.bodies
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(body);
            let content = self.replies.get(index).cloned().unwrap_or_default();
            Ok(HttpResponse::json(
                200,
                json!({ "choices": [{ "message": { "content": content } }] }),
            ))
        }
    }

    struct NoTools;

    #[async_trait]
    impl ToolRunner for NoTools {
        async fn run(&self, tool: &str, params: &Json, game: &str) -> Json {
            let _ = (tool, params, game);
            json!({ "ok": true })
        }
    }

    fn deps_with(transport: Arc<RecordingTransport>) -> BrainDeps {
        BrainDeps {
            transport,
            tools: Arc::new(NoTools),
            config: BrainConfig {
                providers: vec![Provider {
                    name: "scripted".to_string(),
                    base_url: "http://scripted.invalid/v1".to_string(),
                    api_key: Some("test-key".to_string()),
                    model: "scripted-model".to_string(),
                    extra: None,
                }],
                call_timeout: Duration::from_secs(5),
                budget: Duration::from_secs(30),
                max_tool_rounds: 1,
                guard_url: None,
                guard_model: None,
                memory: HonchoConfig {
                    base_url: None,
                    base_urls: Vec::new(),
                    api_key: None,
                    workspace: String::new(),
                    agent_peer: String::new(),
                    timeout: Duration::from_millis(50),
                    search: false,
                },
            },
            health: Arc::new(ProviderHealth::new()),
        }
    }

    fn input_in(text: &str) -> BrainInput {
        BrainInput {
            user_message: text.to_string(),
            context_blocks: Vec::new(),
            history: Vec::new(),
            game: "pokemon".to_string(),
            display_name: String::new(),
            user_id: "member-1".to_string(),
            session_id: "session-1".to_string(),
            memory_peer_id: None,
            memory_session_id: None,
        }
    }

    fn budget() -> TurnBudget {
        TurnBudget::new(Instant::now(), Duration::from_secs(30))
    }

    #[test]
    fn the_pinned_language_sits_directly_in_front_of_the_question() {
        let messages = base_messages(&input_in(QUESTION), "", Lang::It);
        let last = messages.len() - 1;
        assert_eq!(messages[last]["content"], json!(QUESTION));
        assert_eq!(messages[last - 1]["role"], json!("system"));
        assert_eq!(messages[last - 1]["content"], json!(Lang::It.pin()));
    }

    #[tokio::test]
    async fn an_english_answer_to_an_italian_question_buys_exactly_one_retry() {
        let transport = Arc::new(RecordingTransport::new(&[ITALIAN_ANSWER]));
        let deps = deps_with(transport.clone());
        let ignore = lang::message_words(QUESTION);
        let (kept, calls, outcome) = ensure_reply_language(
            &deps,
            &budget(),
            &[json!({ "role": "user", "content": QUESTION })],
            &answer_in(ENGLISH_ANSWER),
            Lang::It,
            Some(&ignore),
        )
        .await;

        assert_eq!(calls, 1, "one retry, never a second");
        assert_eq!(outcome, "retried");
        assert_eq!(lang::detect(&kept), Some(Lang::It), "kept: {kept}");
        let body = transport.body_of(0);
        assert!(body.contains("Rewrite the answer above"), "{body}");
        assert!(body.contains("Italian"), "{body}");
        assert!(body.contains(ENGLISH_ANSWER), "{body}");
    }

    #[tokio::test]
    async fn a_retry_still_in_another_language_is_sent_as_it_was_answered() {
        let transport = Arc::new(RecordingTransport::new(&[
            "It is 240 PKN, quite cheap here.",
        ]));
        let deps = deps_with(transport.clone());
        let (kept, calls, outcome) = ensure_reply_language(
            &deps,
            &budget(),
            &[],
            &answer_in(ENGLISH_ANSWER),
            Lang::It,
            None,
        )
        .await;

        assert_eq!(calls, 1);
        assert_eq!(outcome, "retry-miss");
        assert_eq!(transport.call_count(), 1, "a second retry is not taken");
        assert_eq!(kept, ENGLISH_ANSWER, "the first answer is still an answer");
    }

    #[tokio::test]
    async fn an_answer_that_already_says_its_language_buys_no_retry() {
        let deps = deps_with(Arc::new(RecordingTransport::new(&[])));
        let (kept, calls, outcome) = ensure_reply_language(
            &deps,
            &budget(),
            &[],
            &answer_in(ITALIAN_ANSWER),
            Lang::It,
            None,
        )
        .await;

        assert_eq!(calls, 0);
        assert_eq!(outcome, "pinned");
        assert_eq!(kept, ITALIAN_ANSWER);
    }

    #[tokio::test]
    async fn an_answer_too_short_to_read_buys_no_retry() {
        let deps = deps_with(Arc::new(RecordingTransport::new(&[])));
        let (kept, calls, outcome) = ensure_reply_language(
            &deps,
            &budget(),
            &[],
            &answer_in("240 PKN."),
            Lang::It,
            None,
        )
        .await;

        assert_eq!(calls, 0);
        assert_eq!(outcome, "pinned");
        assert_eq!(kept, "240 PKN.");
    }

    #[tokio::test]
    async fn the_turn_sends_the_pinned_answer_and_counts_the_retry() {
        let transport = Arc::new(RecordingTransport::new(&[ENGLISH_ANSWER, ITALIAN_ANSWER]));
        let deps = deps_with(transport.clone());
        let answered = reply(&deps, input_in(QUESTION))
            .await
            .expect("an answer is sent, never an error");

        assert_eq!(transport.call_count(), 2, "the answer and one retry");
        assert_eq!(answered.llm_calls, 2);
        assert_eq!(
            lang::detect(&answered.reply),
            Some(Lang::It),
            "{}",
            answered.reply
        );
        assert!(
            transport.body_of(0).contains("Answer in Italian"),
            "the first call carries the pinned line"
        );
        assert!(
            transport.body_of(1).contains("Rewrite the answer above"),
            "the retry says what to rewrite"
        );
    }
}
