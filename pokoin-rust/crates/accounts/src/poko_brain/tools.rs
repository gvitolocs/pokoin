//! OpenAI tool schemas for the nineteen market tools, and the in-process runner.
//!
//! Parameter names match what each Rust tool reads (`param_string`, `param_number`,
//! `bounded`, and the sold-facet flags). Descriptions stay to one or two sentences.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Map, Value as Json};
use tokio::task::JoinSet;

use crate::domain::poko_market_math::today_iso;
use crate::handlers::poko_market::{run_tool, tcg_pool, tool_list, MarketDeps};
use crate::state::DomainState;

use super::BrainDeps;

const TOOL_RESULT_CHARS: usize = 6_000;
/// The bound on the tool-result part of a turn: the message `cap_round` writes, brackets and commas
/// included. It is that part and not the prompt — the system text, the member's message and the
/// earlier turns sit in front of it — and it holds however many calls the model made, because a result
/// with no room left in it is written as a note of its own instead. A round at this bound costs a
/// quarter of it in tokens on the four-characters-to-a-token count the tests keep, and a turn runs
/// three of them by default (`POKO_BRAIN_MAX_TOOL_ROUNDS`).
const ROUND_RESULT_CHARS: usize = 16_000;
/// Per-tool limit. `top_sellers` takes 8-9 s on the Pi replica, so the default is 15 s.
const DEFAULT_TOOL_TIMEOUT_MS: u64 = 15_000;

/// `POKO_BRAIN_TOOL_TIMEOUT_MS`, 1000-30000; anything else uses the default.
pub(crate) fn parse_tool_timeout(raw: Option<&str>) -> Duration {
    raw.and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|ms| (1_000..=30_000).contains(ms))
        .map(Duration::from_millis)
        .unwrap_or(Duration::from_millis(DEFAULT_TOOL_TIMEOUT_MS))
}

fn tool_timeout() -> Duration {
    parse_tool_timeout(std::env::var("POKO_BRAIN_TOOL_TIMEOUT_MS").ok().as_deref())
}

/// One tool call the model asked for, after its arguments parsed as JSON.
#[derive(Debug, Clone)]
pub(crate) struct ModelToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Json,
}

#[derive(Debug, Clone)]
pub(crate) struct ExecutedTool {
    pub id: String,
    pub name: String,
    pub arguments: Json,
    pub body: Json,
    pub text: String,
    pub ms: u64,
    pub ok: bool,
}

#[async_trait]
pub trait ToolRunner: Send + Sync {
    async fn run(&self, tool: &str, params: &Json, game: &str) -> Json;
}

/// Production runner: the same `MarketDeps` and `run_tool` as `POST /api/poko-market`.
pub struct MarketToolRunner {
    state: DomainState,
}

impl MarketToolRunner {
    pub fn new(state: DomainState) -> Self {
        Self { state }
    }
}

#[async_trait]
impl ToolRunner for MarketToolRunner {
    async fn run(&self, tool: &str, params: &Json, game: &str) -> Json {
        if !tool_list().contains(&tool) {
            return json!({ "ok": false, "error": "unknown tool" });
        }
        let db = match self.state.marketplace_db() {
            Ok(db) => db,
            Err(error) => {
                tracing::warn!(
                    message = %error.message().chars().take(160).collect::<String>(),
                    "poko-brain market db unavailable"
                );
                return json!({ "ok": false, "tool": tool, "error": "market query failed" });
            }
        };
        let now_ms = self.state.clock().now().timestamp_millis();
        let game = {
            let trimmed = game.trim();
            if trimmed.is_empty() {
                "pokemon".to_string()
            } else {
                trimmed.to_string()
            }
        };
        let deps = MarketDeps {
            db,
            tcg: tcg_pool(),
            game,
            now_ms,
        };
        match run_tool(&deps, tool, params).await {
            Ok(result) => wrap_tool_ok(tool, now_ms, result),
            Err(error) => {
                tracing::warn!(
                    tool = %tool,
                    params = %params.to_string().chars().take(200).collect::<String>(),
                    message = %error.message().chars().take(200).collect::<String>(),
                    "poko-brain tool failed"
                );
                json!({ "ok": false, "tool": tool, "error": "market query failed" })
            }
        }
    }
}

fn wrap_tool_ok(tool: &str, now_ms: i64, result: Json) -> Json {
    let mut payload = Map::new();
    if let Some(fields) = result.as_object() {
        for (key, value) in fields {
            payload.insert(key.clone(), value.clone());
        }
    }
    payload.insert("ok".into(), json!(true));
    payload.insert("tool".into(), json!(tool));
    payload
        .entry("today".to_string())
        .or_insert_with(|| json!(today_iso(now_ms)));
    Json::Object(payload)
}

pub(crate) async fn run_round(
    deps: &BrainDeps,
    game: &str,
    calls: &[ModelToolCall],
) -> Vec<ExecutedTool> {
    let mut set = JoinSet::new();
    let timeout = tool_timeout();
    for (index, call) in calls.iter().cloned().enumerate() {
        let runner: Arc<dyn ToolRunner> = Arc::clone(&deps.tools);
        let game = game.to_string();
        set.spawn(async move {
            let started = std::time::Instant::now();
            let outcome =
                tokio::time::timeout(timeout, runner.run(&call.name, &call.arguments, &game)).await;
            let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            let (body, ok) = match outcome {
                Ok(body) => {
                    let ok = body.get("ok").and_then(Json::as_bool).unwrap_or(true);
                    (body, ok)
                }
                Err(_elapsed) => (json!({ "ok": false, "error": "tool timed out" }), false),
            };
            (index, call, body, ms, ok)
        });
    }
    let mut rows = Vec::new();
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(row) => rows.push(row),
            Err(_) => rows.push((
                usize::MAX,
                ModelToolCall {
                    id: "call_failed".into(),
                    name: "unknown".into(),
                    arguments: json!({}),
                },
                json!({ "ok": false, "error": "tool failed" }),
                0,
                false,
            )),
        }
    }
    rows.sort_by_key(|(index, _, _, _, _)| *index);
    let texts = cap_round(rows.iter().map(|(_, _, body, _, _)| body).collect());
    rows.into_iter()
        .zip(texts)
        .map(|((index, call, body, ms, ok), text)| {
            let _ = index;
            ExecutedTool {
                id: call.id,
                name: call.name,
                arguments: call.arguments,
                body,
                text,
                ms,
                ok,
            }
        })
        .collect()
}

/// What a result is turned into once the round has no room left for it. The shape says the call
/// did not answer, so it cannot be read as data, and it names no count. It is written as something to
/// ask for, never as how much of a result the assistant can read: what the model may not say about
/// its own limits, a result handed back to it may not say either.
const ROUND_FULL_NOTE: &str = r#"{"ok":false,"ask":"ask to narrow the question"}"#;

fn cap_round(bodies: Vec<&Json>) -> Vec<String> {
    // The results are written as one JSON array: two brackets around the entries and a comma between
    // each pair of them. A note is an entry too, and one is written for every call the round cannot
    // take, so the room is counted over the message as it is written. Counting the texts of the results
    // alone would let that message cross `ROUND_RESULT_CHARS` by a comma per entry and the brackets.
    let entry_shape = ROUND_FULL_NOTE.chars().count() + 1;
    let mut used = 2usize;
    let mut out = Vec::with_capacity(bodies.len());
    let mut full = false;
    for (index, body) in bodies.iter().enumerate() {
        if full {
            out.push(ROUND_FULL_NOTE.to_string());
            continue;
        }
        let room = ROUND_RESULT_CHARS.saturating_sub((bodies.len() - index) * entry_shape);
        let text = model_text(body, TOOL_RESULT_CHARS);
        if used + text.chars().count() + 1 > room {
            full = true;
            out.push(ROUND_FULL_NOTE.to_string());
            continue;
        }
        used += text.chars().count() + 1;
        out.push(text);
    }
    out
}

/// Keys that record how much of a result the tool could carry. They belong in the operator's
/// log, never in what the model reads.
const SHAPE_KEYS: &[&str] = &["truncated", "thinned"];

/// The result as the model may read it: without the shape keys, and short enough for the round.
/// It shrinks by losing whole rows, because JSON cut in the middle reads as a broken answer
/// rather than a shorter one, and rows go in the number needed to fit rather than one at a time.
/// When no row is left to drop the bound still holds: what is written is a JSON object made of the
/// fields that fit.
fn model_text(body: &Json, max_chars: usize) -> String {
    let mut value = without_shape_keys(body);
    let mut text = json_text(&value);
    while text.chars().count() > max_chars {
        let rows = longest_list(&value);
        if rows == 0 {
            return fit_by_fields(&value, max_chars);
        }
        let over = text.chars().count() - max_chars;
        let per_row = (text.chars().count() / rows).max(1);
        let gone = chunk_of_rows(&mut value, over.max(per_row), per_row);
        if gone == 0 {
            return fit_by_fields(&value, max_chars);
        }
        if longest_list(&value) == 0 {
            // Every row went. An empty list reads as a market with nothing in it, which is a wrong
            // fact rather than a short one, so the body is not sent in that shape at all.
            return only_note();
        }
        text = json_text(&value);
    }
    text
}

/// Drop up to `want` rows, as many as the overflow needs, and report how many went.
fn chunk_of_rows(value: &mut Json, want: usize, per_row: usize) -> usize {
    let target = (want + per_row - 1) / per_row.max(1);
    let mut gone = 0usize;
    while gone < target {
        let rows = longest_list(value);
        if rows == 0 || !trim_last_row(value, rows) {
            break;
        }
        gone += 1;
    }
    gone
}

/// The field `model_text` writes when nothing else fits: it says fields were left out, without naming a
/// count or describing how much of a result the assistant can read, and it says what to ask for instead.
/// The key is one no tool of this crate writes — a payload that already had it would otherwise carry the
/// field twice, and a reader keeps the last one, which is the note.
const FIT_NOTE: &str = r#""cut":"fields left out, ask for one card or a narrower question""#;

/// The shape on its own, for a body that has nothing left that can be carried.
fn only_note() -> String {
    format!("{{{FIT_NOTE}}}")
}

/// The JSON-boundary cut: the fields that fit are kept in order, the rest is not carried, and the
/// text is built up to the bound instead of sliced at it, so it stays valid JSON and never crosses
/// the limit.
fn fit_by_fields(value: &Json, max_chars: usize) -> String {
    let only = only_note();
    let Some(fields) = value.as_object() else {
        return only;
    };
    let mut used = 2 + FIT_NOTE.chars().count() + 1;
    let mut parts: Vec<String> = Vec::new();
    for (key, item) in fields {
        // A result cut down to the fields that fit no longer carries the data the tool's own success
        // flag spoke about. Keeping `ok:true` here would send the one fact the cut cannot vouch for:
        // the model reads a call that answered, with nothing in it.
        if key == "ok" || key == "status" {
            continue;
        }
        let mut one = Map::new();
        one.insert(key.clone(), item.clone());
        let entry = json_text(&Json::Object(one));
        let body = &entry[1..entry.len() - 1];
        let extra = body.chars().count() + if parts.is_empty() { 0 } else { 1 };
        if used + extra > max_chars {
            break;
        }
        used += extra;
        parts.push(body.to_string());
    }
    if parts.is_empty() {
        return only;
    }
    format!("{{{},{FIT_NOTE}}}", parts.join(","))
}

fn json_text(value: &Json) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| r#"{"ok":true}"#.to_string())
}

fn without_shape_keys(value: &Json) -> Json {
    match value {
        Json::Array(items) => Json::Array(items.iter().map(without_shape_keys).collect()),
        Json::Object(fields) => {
            let mut kept = Map::new();
            for (key, item) in fields {
                if SHAPE_KEYS.contains(&key.as_str()) {
                    continue;
                }
                kept.insert(key.clone(), without_shape_keys(item));
            }
            Json::Object(kept)
        }
        other => other.clone(),
    }
}

/// How many rows the largest list at or below this value has.
fn longest_list(value: &Json) -> usize {
    match value {
        Json::Array(items) => items
            .len()
            .max(items.iter().map(longest_list).max().unwrap_or(0)),
        Json::Object(fields) => fields.values().map(longest_list).max().unwrap_or(0),
        _ => 0,
    }
}

/// Drop the last row of a list this long, anywhere in `value`. True when a row went.
fn trim_last_row(value: &mut Json, longest: usize) -> bool {
    match value {
        Json::Array(items) => {
            if items.len() == longest {
                items.pop();
                return true;
            }
            items.iter_mut().any(|item| trim_last_row(item, longest))
        }
        Json::Object(fields) => fields.values_mut().any(|item| trim_last_row(item, longest)),
        _ => false,
    }
}

pub(crate) fn openai_tools() -> Json {
    Json::Array(tool_schemas())
}

pub(crate) fn tool_schemas() -> Vec<Json> {
    let card = [
        ("cardId", "string", "Pokoin card id when the desk, a photo, or an earlier tool already has one."),
        ("query", "string", "Card name plus set or collector number when cardId is unknown. Do not put time words here."),
        ("artist", "string", "Illustrator name when the user names one."),
    ];
    let variant = [
        ("condition", "string", "NM, SP, MP, PL, or Poor when the user states one. Omit to include every copy of the variant."),
        ("language", "string", "Print language such as EN, IT, or JP when the user states one."),
        ("firstEdition", "string", "\"true\" for a 1st Edition copy, \"false\" for unlimited."),
        ("reverse", "string", "\"true\" for reverse holo, \"false\" for the standard finish."),
        ("graded", "string", "\"true\" for a graded slab, \"false\" for a raw copy."),
    ];
    vec![
        tool(
            "resolve_card",
            "Find catalog printings by name, set, collector number, or artist. One match is ok; several matches are ambiguous and should be asked about.",
            &card,
        ),
        tool(
            "card_quote",
            "Quote one printing: inferred sold median for that variant, live asking price, pro vs private market offer floors, and dated market series. Pass cardId when it is known.",
            &join(&card, &variant, &[("priceDays", "number", "How many recent days of price history to include. Defaults to 14.")]),
        ),
        tool(
            "card_market_offers",
            "Inspect live market offer floors for one printing broken down by seller type (pro vs private), condition, language, finish (standard vs reverse/foil), and 1st Edition, with offer counts and freshness date.",
            &join(&card, &variant, &[("sellerType", "string", "\"pro\" for professional sellers, \"private\" for private sellers, or omit for both.")]),
        ),
        tool(
            "card_ocr",
            "Read scanned attacks, abilities, and HP for one printing. If status is not_found, scanned text is missing; do not invent it.",
            &card,
        ),
        tool(
            "card_liquidity",
            "Estimate how quickly one printing sells, from recent demand and days of supply.",
            &card,
        ),
        tool(
            "collection_quote",
            "Estimate the value of one illustrator's cards at a condition and language. The artist name is required.",
            &[
                ("artist", "string", "Illustrator name to value."),
                ("condition", "string", "Condition for the estimate. Defaults to NM."),
                ("language", "string", "Language for the estimate. Defaults to EN."),
            ],
        ),
        tool(
            "suggest_cards",
            "Suggest similar real catalog cards for a Pokémon, theme, or other subject. excludeCardId skips the card already on screen.",
            &[
                ("subject", "string", "What to suggest, such as a Pokémon name or a theme. Do not put time words here."),
                ("excludeCardId", "string", "Card id to leave out, usually the one already open."),
                ("limit", "number", "How many cards to return, from 1 to 12. Defaults to 6."),
            ],
        ),
        tool(
            "market_snapshot",
            "Show the busiest cards by units sold over the last 7 days.",
            &[("limit", "number", "How many cards to return, from 1 to 50. Defaults to 10.")],
        ),
        tool(
            "top_movers",
            "Rank cards whose asking price moved up or down over a window. These are asks, not confirmed sales.",
            &[
                ("subject", "string", "Optional name or set to limit the ranking. Do not put time words here."),
                ("query", "string", "Same as subject, used when subject is empty."),
                ("days", "number", "Window length in days, from 7 to 90. Defaults to 30."),
                ("limit", "number", "How many movers to return, from 1 to 10. Defaults to 5."),
                ("direction", "string", "\"up\" for gainers or \"down\" for losers. Defaults to up."),
            ],
        ),
        tool(
            "top_sellers",
            "Rank the most-sold ungraded cards, with optional language, rarity, and price filters.",
            &[
                ("subject", "string", "Optional name or set to limit the ranking."),
                ("query", "string", "Same as subject, used when subject is empty."),
                ("days", "number", "Window length in days, from 1 to 30. Defaults to 7."),
                ("limit", "number", "How many cards to return, from 1 to 20. Defaults to 10."),
                ("language", "string", "Limit to one print language, such as EN or JP."),
                ("rarity", "string", "Rarity label or short form such as SIR, IR, or UR."),
                ("minPriceEur", "number", "Minimum price in EUR. Converted to PKN inside the tool."),
                ("maxPriceEur", "number", "Maximum price in EUR. Converted to PKN inside the tool."),
                ("minPricePkn", "number", "Minimum price in PKN. Wins over minPriceEur when set."),
                ("maxPricePkn", "number", "Maximum price in PKN. Wins over maxPriceEur when set."),
            ],
        ),
        tool(
            "card_sales",
            "List one printing's inferred sales by day, condition, and language, plus 7, 30, and 90 day totals.",
            &join(&card, &variant, &[
                ("days", "number", "How many recent days to list, from 1 to 90. Defaults to 30."),
                ("limit", "number", "How many day rows to return, from 1 to 60. Defaults to 25."),
            ]),
        ),
        tool(
            "card_price_history",
            "Price history of one printing across Pokoin market series (inferred sales, lowest ask history, European market trend in EUR, and US market quote in USD) for a range up to years, bucketed by day, week, month or quarter. Use it for 'older prices', 'a year ago', 'since release' and trend-over-months questions.",
            &join(&card, &variant, &[
                ("range", "string", "\"1m\", \"3m\", \"6m\", \"1y\", \"2y\" or \"all\". Defaults to 1y and is ignored when from or to is a date."),
                ("from", "string", "First day as YYYY-MM-DD. Alone it runs to today."),
                ("to", "string", "Last day as YYYY-MM-DD. Defaults to today."),
                ("sources", "string", "Optional comma list of series keys to include. Defaults to all available series."),
            ]),
        ),
        tool(
            "deal_check",
            "Compare the cheapest live asks with the sold median of the same slice. Give the verdict and the numbers, not buy-or-sell advice.",
            &join(&card, &variant, &[]),
        ),
        tool(
            "set_sales",
            "Summarize how a whole expansion sells: units, sold value, and its top cards. Ask which set when several match.",
            &[
                ("setName", "string", "Expansion name or code. Preferred over set, query, and subject."),
                ("set", "string", "Expansion name when setName is empty."),
                ("query", "string", "Expansion name when setName and set are empty."),
                ("subject", "string", "Expansion name when the other name fields are empty."),
                ("days", "number", "Window length in days, from 1 to 90. Defaults to 30."),
                ("limit", "number", "How many top cards to return, from 1 to 20. Defaults to 10."),
                ("language", "string", "Limit to one print language."),
            ],
        ),
        tool(
            "recent_sales",
            "List the latest or biggest market-wide sales. Caveat any row marked unverified.",
            &[
                ("subject", "string", "Optional name or set filter."),
                ("query", "string", "Same as subject, used when subject is empty."),
                ("days", "number", "Window length in days, from 1 to 30. Defaults to 3."),
                ("limit", "number", "How many rows to return, from 1 to 25. Defaults to 10."),
                ("sort", "string", "\"price\" for the biggest sales, or \"recent\" for the latest."),
                ("language", "string", "Limit to one print language."),
                ("minPriceEur", "number", "Minimum price in EUR."),
                ("minPricePkn", "number", "Minimum price in PKN. Wins over minPriceEur when set."),
                ("graded", "string", "\"true\" to keep graded slabs only."),
            ],
        ),
        tool(
            "artist_cards",
            "List an illustrator's cards, or say who drew the open card when cardId is passed. Never ask the user for an artist the catalog already has.",
            &[
                ("artist", "string", "Illustrator name. Omit when cardId should supply it."),
                ("cardId", "string", "Open card id, used to answer who drew this card."),
                ("sort", "string", "\"expensive\", \"cheapest\", or \"sold\"."),
                ("limit", "number", "How many cards to return, from 1 to 20. Defaults to 10."),
                ("language", "string", "Limit to one print language."),
            ],
        ),
        tool(
            "market_prices",
            "Read Cardmarket EUR prices (guide, language and condition floors) and TCGplayer USD prices together for one printing, or a page of printings when no card is named. Returns prices and the FX rate only.",
            &join(&card, &variant, &[
                ("limit", "number", "When no card is named, how many priced printings to return, from 1 to 50. Defaults to 10."),
            ]),
        ),
        tool(
            "compute_arbitrage",
            "After market_prices, compute Cardmarket vs TCGplayer spreads in Rust: convert USD with the stored FX rate, drop stale or thin listings, and rank by spread. Defaults to English NM and the top 10.",
            &[
                ("language", "string", "Print language for the Cardmarket floor. Defaults to EN."),
                ("condition", "string", "NM, SP, MP, PL, or Poor. Defaults to NM."),
                ("buyMarket", "string", "cardmarket or tcgplayer. Omit to keep the wider direction."),
                ("sellMarket", "string", "cardmarket or tcgplayer. Omit to keep the wider direction."),
                ("minPriceEur", "number", "Minimum EUR price on both sides. Defaults to 2."),
                ("minOffers", "number", "Minimum Cardmarket offers on the language floor. Defaults to 2."),
                ("sort", "string", "spreadPct, spreadEur, or roi. Defaults to spreadPct."),
                ("limit", "number", "How many cards to return, from 1 to 50. Defaults to 10."),
                ("reverse", "string", "\"true\" for reverse holo."),
                ("firstEdition", "string", "\"true\" for 1st Edition."),
            ],
        ),
        tool(
            "set_info",
            "Catalog facts for an expansion: era, nationality, release languages, localized name, and card count. Do not invent a year the result lacks.",
            &[
                ("setName", "string", "Expansion name or code. Preferred over set, query, and subject."),
                ("set", "string", "Expansion name when setName is empty."),
                ("query", "string", "Expansion name when setName and set are empty."),
                ("subject", "string", "Expansion name when the other name fields are empty."),
                ("era", "string", "Era block such as Sword & Shield or Scarlet & Violet."),
                ("language", "string", "Language used to prefer a nationality or a localized name."),
                ("nationality", "string", "japanese, western, chinese, or korean."),
                ("limit", "number", "How many sets to return, from 1 to 40."),
            ],
        ),
    ]
}

fn join<'a>(
    left: &'a [(&str, &str, &str)],
    mid: &'a [(&str, &str, &str)],
    right: &'a [(&str, &str, &str)],
) -> Vec<(&'a str, &'a str, &'a str)> {
    left.iter()
        .chain(mid.iter())
        .chain(right.iter())
        .copied()
        .collect()
}

fn tool(name: &str, description: &str, fields: &[(&str, &str, &str)]) -> Json {
    let mut properties = Map::new();
    for (field, kind, detail) in fields {
        properties.insert(
            (*field).to_string(),
            json!({ "type": kind, "description": detail }),
        );
    }
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": {
                "type": "object",
                "properties": Json::Object(properties),
                "additionalProperties": false,
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{cap_round, model_text, without_shape_keys, ROUND_FULL_NOTE, ROUND_RESULT_CHARS};
    use serde_json::{json, Value as Json};

    fn rows(count: usize) -> Json {
        let items = (0..count)
            .map(|index| {
                json!({
                    "id": format!("card-{index:04}"),
                    "name": format!("Ampharos ex {index}"),
                    "lowPkn": 100 + index as i64,
                })
            })
            .collect::<Vec<Json>>();
        json!({ "ok": true, "cards": items })
    }

    fn talks_about_shape(text: &str) -> Vec<&'static str> {
        let lower = text.to_lowercase();
        [
            "truncat",
            "thinned",
            "omitted",
            "cut short",
            "round size cap",
            "rows",
            "fewer",
            // The two shapes the cutter writes are allowed to say which fields are missing and what to
            // ask for. They are not allowed to describe the assistant reading the result, or to use the
            // word the operator has for the person asking.
            "too long",
            "read here",
            "the member",
        ]
        .into_iter()
        .filter(|word| lower.contains(word))
        .collect()
    }

    #[test]
    fn a_capped_round_never_describes_itself() {
        let bodies = (0..8).map(|_| rows(300)).collect::<Vec<Json>>();
        let refs = bodies.iter().collect::<Vec<&Json>>();
        let texts = cap_round(refs);

        assert_eq!(texts.len(), bodies.len(), "one entry per call");
        let placeholders = texts.iter().filter(|text| *text == ROUND_FULL_NOTE).count();
        let mut total = 0usize;
        for text in &texts {
            assert!(talks_about_shape(text).is_empty(), "text says {text}");
            let parsed: Json = serde_json::from_str(text).expect("a result stays readable");
            if *text == ROUND_FULL_NOTE {
                // The cap is not a result: nothing was read, and the model is pointed at the member.
                assert_eq!(parsed["ok"], json!(false), "{parsed}");
                assert!(parsed.get("data").is_none(), "{parsed}");
                assert_eq!(parsed["ask"], json!("ask to narrow the question"));
                assert!(parsed.get("retry").is_none(), "{parsed}");
                continue;
            }
            assert_eq!(parsed["ok"], json!(true), "{parsed}");
            total += text.chars().count();
        }
        // The count the rule is about: notes included, because they are sent with the results. The
        // floor is the shape a round of nothing but notes has, where every call still needs one.
        total += placeholders * ROUND_FULL_NOTE.chars().count();
        assert!(
            total <= ROUND_RESULT_CHARS.max(texts.len() * ROUND_FULL_NOTE.chars().count()),
            "{total} chars in a round capped at {ROUND_RESULT_CHARS}"
        );
        assert!(
            placeholders < texts.len(),
            "the round still carries results"
        );
        assert!(placeholders > 0, "eight such results cannot fit one round");
    }

    /// The bound is on the whole message the round writes, and a note is part of it. Forty results of a
    /// few hundred characters each: a round that counted only the text of the ones it accepted would
    /// fill to the bound and then add a note for every call it dropped, a comma between every pair of
    /// entries, and the brackets around the lot — which is the overrun this reservation prevents.
    #[test]
    fn the_round_pays_for_the_notes_it_writes() {
        let bodies = (0..40).map(|_| rows(9)).collect::<Vec<Json>>();
        let refs = bodies.iter().collect::<Vec<&Json>>();
        let texts = cap_round(refs);

        let placeholders = texts.iter().filter(|text| *text == ROUND_FULL_NOTE).count();
        let total = texts.iter().map(|text| text.chars().count()).sum::<usize>();
        assert!(placeholders > 0, "forty such results cannot fit one round");
        assert!(
            placeholders < texts.len(),
            "the round still carries results"
        );
        // The message as the round writes it: the entries, a comma between each pair of them, and the
        // two brackets round the lot.
        let written = total + texts.len() + 1;
        assert!(
            written <= ROUND_RESULT_CHARS,
            "{written} chars in a round message capped at {ROUND_RESULT_CHARS}"
        );
    }

    /// A body with one oversized row in its only list is not sent as an empty market: an empty list is
    /// a fact the tool never said. The note shape goes out instead.
    #[test]
    fn a_cut_that_would_empty_the_list_sends_no_list() {
        let body = json!({
            "ok": true,
            "cards": [{ "id": "card-1", "blob": "x".repeat(5_000) }],
        });
        let text = model_text(&body, 900);

        assert_eq!(
            text,
            r#"{"cut":"fields left out, ask for one card or a narrower question"}"#
        );
        assert!(!text.contains("\"cards\""), "{text}");
        assert!(serde_json::from_str::<Json>(&text).is_ok(), "{text}");
    }

    /// A body with no rows to drop — one long field — still ends inside the bound and records the cut
    /// under a key no tool uses: a payload with its own `note` field keeps that field, because the note
    /// the cut adds is not named `note`. What it does not keep is the tool's own success flag: the cut
    /// dropped the data that flag was about, and `ok:true` beside no data is the one wrong fact this
    /// shape could send.
    #[test]
    fn a_result_without_rows_is_cut_at_a_json_boundary() {
        let body = json!({
            "ok": true,
            "note": "Sold median rose",
            "detail": "x".repeat(4_000),
        });
        let text = model_text(&body, 900);

        assert!(
            text.chars().count() <= 900,
            "{} chars over the bound",
            text.chars().count()
        );
        let parsed: Json = serde_json::from_str(&text).expect("the cut payload reads");
        assert!(parsed.is_object(), "{parsed}");
        assert_eq!(parsed["note"], json!("Sold median rose"), "{parsed}");
        assert!(
            parsed.get("ok").is_none(),
            "a cut that dropped the data does not claim the call answered: {parsed}"
        );
        assert!(parsed.get("cut").is_some(), "the cut is recorded: {parsed}");
        assert!(!text.contains("xxxx"), "the oversized field went: {text}");

        let object_only = json!({ "text": "y".repeat(4_000) });
        let text = model_text(&object_only, 900);
        let parsed: Json = serde_json::from_str(&text).expect("the fieldless cut still reads");
        assert!(parsed.is_object(), "{parsed}");
        assert!(text.chars().count() <= 900, "{text}");

        // The same rule on the other field that reports a call rather than its content.
        let body = json!({
            "ok": true,
            "status": "ok",
            "text": "z".repeat(6_000),
        });
        let text = model_text(&body, 6_000);
        let parsed: Json = serde_json::from_str(&text).expect("the cut reads");
        assert!(parsed.get("status").is_none(), "{parsed}");
        assert!(parsed.get("ok").is_none(), "{parsed}");
        assert!(parsed.get("cut").is_some(), "{parsed}");
        assert!(text.chars().count() <= 6_000, "{text}");
    }

    #[test]
    fn a_cut_result_ends_on_a_whole_row() {
        let original = rows(200);
        let text = model_text(&original, 900);

        assert!(
            text.chars().count() <= 900,
            "{} chars",
            text.chars().count()
        );
        assert!(!text.contains('…'), "{text}");
        let given: Json = serde_json::from_str(&text).expect("the cut payload reads");
        let given_rows = given["cards"].as_array().expect("a cards list");
        let full_rows = original["cards"].as_array().expect("the original cards");
        assert!(
            !given_rows.is_empty() && given_rows.len() < full_rows.len(),
            "{} rows kept",
            given_rows.len()
        );
        for (index, row) in given_rows.iter().enumerate() {
            assert_eq!(row, &full_rows[index], "row {index} changed");
        }
    }

    #[test]
    fn shape_keys_stay_out_of_what_the_model_reads() {
        let body = json!({
            "ok": true,
            "truncated": true,
            "data": { "thinned": true, "rows": [{ "name": "Lumineon", "truncated": "low" }] },
        });
        let text = model_text(&body, 900);

        assert!(!text.contains("truncated"), "{text}");
        assert!(!text.contains("thinned"), "{text}");
        assert_eq!(body["truncated"], json!(true), "the payload keeps its key");
        assert_eq!(body["data"]["thinned"], json!(true));
        let stripped = without_shape_keys(&body);
        assert_eq!(stripped["data"]["rows"][0]["name"], json!("Lumineon"));
    }
}
