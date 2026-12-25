//! Final-text cleanup, matching Hermes `sanitizePokoOutput` / `sanitizePokoReply`.
//!
//! Tool-call markup, raw tool names, markdown emphasis, and markdown headings
//! never reach the website. A reply that still talks about private operator
//! tools is replaced with the refusal this file is given for the turn's language.
//! A reply that talks about the assistant's own limits loses that sentence and keeps the rest.
//!
//! Every sentence this file writes on its own — the refusal, the line for a reply that was only
//! markup, the line for a reply that was only a limit sentence — is written in the language the
//! turn was pinned to, which the caller passes in. Nothing here guesses a language from the words
//! that survived: an answer stripped of a sentence is rarely the best evidence of the language it
//! is written in. Six of the eleven `Lang` variants have a standing line; any other keeps the
//! English pair. An answer that arrived with nothing readable in it stays empty, so the caller can
//! answer a silence its own way.
//!
//! Two bounds belong to the limit rule. Every limit rule names the assistant, or the answer it
//! gave, in its own wording: a sentence that merely shares a word with them — a seller cutting a
//! price, a print with trimmed edges, an edition limit, a token ceiling on a transfer — is a fact
//! about the market and stays. And the rules are written for English and Italian, the two languages
//! whose limit phrasing is known here; a limit sentence in another language is kept, and the pinned
//! line plus the single retry are what hold that answer to the member's language.

use std::collections::HashSet;
use std::sync::OnceLock;

use regex::Regex;

use super::{lang, prompt};

/// The two standing lines of one language: what to answer when the reply was tool markup with
/// nothing readable behind it, and what to answer when every sentence of it was about the
/// assistant's own limits.
#[derive(Debug)]
struct Standing {
    markup: &'static str,
    neutral: &'static str,
}

const STANDING_EN: Standing = Standing {
    markup: "Ask me that again in a moment ✨",
    neutral: "Ask me another question about your cards ✨",
};
const STANDING_IT: Standing = Standing {
    markup: "Chiedimelo di nuovo tra un momento ✨",
    neutral: "Chiedimi un'altra domanda sulle tue carte ✨",
};
const STANDING_PT: Standing = Standing {
    markup: "Pergunta-me outra vez daqui a um instante ✨",
    neutral: "Faz-me outra pergunta sobre as tuas cartas ✨",
};
const STANDING_ES: Standing = Standing {
    markup: "Vuelve a preguntármelo en un momento ✨",
    neutral: "Hazme otra pregunta sobre tus cartas ✨",
};
const STANDING_FR: Standing = Standing {
    markup: "Redemande-moi dans un instant ✨",
    neutral: "Pose-moi une autre question sur tes cartes ✨",
};
const STANDING_DE: Standing = Standing {
    markup: "Frag mich das gleich noch einmal ✨",
    neutral: "Frag mich noch etwas zu deinen Karten ✨",
};

/// The standing lines of the language the answer was asked for. Six of the eleven `Lang` variants
/// have a pair; any other keeps the English pair, which is the one this module's doc names.
fn standing(want: lang::Lang) -> &'static Standing {
    match want {
        lang::Lang::It => &STANDING_IT,
        lang::Lang::Pt => &STANDING_PT,
        lang::Lang::Es => &STANDING_ES,
        lang::Lang::Fr => &STANDING_FR,
        lang::Lang::De => &STANDING_DE,
        _ => &STANDING_EN,
    }
}

/// The refusal for a reply that reached for something private, in the language the member wrote
/// in: a French answer that has to refuse does not switch to English to do it.
fn private_refusal_for(want: lang::Lang) -> &'static str {
    match want {
        lang::Lang::Fr => prompt::PRIVATE_REFUSAL_FR,
        _ => prompt::PRIVATE_REFUSAL_EN,
    }
}

fn markup_detector() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)</?\s*[\w-]*function_calls?\b|</?\s*(?:poko_tool_calls|invoke|tool_call|tool_use|function)\b|<parameter\s+name=|<\|(?:tool|function|python|redacted_tool)[\w_]*\|>|\binvoke="[a-z_]+"\s*>|\{\s*"(?:tool|function|name|action)"\s*:\s*"[a-z_]+"\s*,\s*"(?:arguments|params|parameters|input)"\s*:|DSML|[｜\|]{1,2}DSML[｜\|]{1,2}"#,
        )
        .expect("markup detector")
    })
}

fn dsml_blocks() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r"(?is)<[｜\|]+[^>]*DSML[^>]*>.*?</[｜\|]+[^>]*DSML[^>]*>|<[｜\|]+[^>]*DSML[^>]*>",
        )
        .expect("dsml blocks")
    })
}

fn paired_markup() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r"(?is)<(?:[\w-]*function_calls?|tool_call|tool_use)\b[^>]*>.*?</(?:[\w-]*function_calls?|tool_call|tool_use)\s*>",
        )
        .expect("paired markup")
    })
}

fn special_tokens() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"<\|[^|]*\|>").expect("special tokens"))
}

fn json_tool_blob() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r#"(?i)\{\s*"(?:tool|function|name|action)"\s*:\s*"[a-z_]+"\s*,\s*"(?:arguments|params|parameters|input)"\s*:\s*\{[^{}]*\}\s*\}?"#,
        )
        .expect("json tool blob")
    })
}

fn leftover_tags() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r#"(?i)</?[\w-]+(?:\s[^>]*)?>|\binvoke="[a-z_]+"\s*>"#).expect("leftover tags")
    })
}

fn paren_tool_list() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r"(?i)\s*\((?:\s*(?:card_quote|card_market_offers|card_ocr|card_liquidity|card_sales|card_price_history|deal_check|set_sales|recent_sales|top_sellers|top_movers|artist_cards|set_info|market_query|market_snapshot|suggest_cards|resolve_card|collection_quote|ecc\.?|etc\.?|e|and|,)\s*)+\)",
        )
        .expect("paren tool list")
    })
}

fn tool_names() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(
            r"\b(?:card_quote|card_market_offers|card_ocr|card_liquidity|card_sales|card_price_history|deal_check|set_sales|recent_sales|top_sellers|top_movers|artist_cards|set_info|market_query|market_snapshot|suggest_cards|resolve_card|collection_quote)\b",
        )
        .expect("tool names")
    })
}

fn markdown_link() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)\[([^\]]*)\]\((https?://[^)\s]+)\)").expect("markdown link")
    })
}

fn bold() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"\*\*([^*]+)\*\*").expect("bold"))
}

fn italic() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"\*([^*\n]+)\*").expect("italic"))
}

fn code() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"`([^`]+)`").expect("code"))
}

fn leading_rate() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)^\s*\(?\s*1\s*PKN\s*=\s*€?\s*0[.,]005\s*\)?\s*[:.\-–—]?\s*")
            .expect("leading rate")
    })
}

fn paren_rate() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)\(\s*1\s*PKN\s*=\s*€?\s*0[.,]005\s*\)").expect("paren rate")
    })
}

fn headings() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"(?m)^#{1,6}[ \t]+").expect("headings"))
}

fn spaces() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"[ \t]{2,}").expect("spaces"))
}

/// True when the model leaked provider tool-call syntax into assistant text.
pub(crate) fn contains_tool_markup(text: &str) -> bool {
    markup_detector().is_match(text)
}

fn strip_dsml_lines(text: &str) -> String {
    text.lines()
        .filter(|line| !(line.contains("DSML") && (line.contains('｜') || line.contains("<｜"))))
        .collect::<Vec<_>>()
        .join("\n")
}

fn strip_markup(text: &str) -> String {
    let mut step = dsml_blocks().replace_all(text, " ").to_string();
    while dsml_blocks().is_match(&step) {
        step = dsml_blocks().replace_all(&step, " ").to_string();
    }
    step = strip_dsml_lines(&step);
    let step = paired_markup().replace_all(&step, " ");
    let step = special_tokens().replace_all(&step, " ");
    let step = json_tool_blob().replace_all(&step, " ");
    let step = leftover_tags().replace_all(&step, " ");
    spaces().replace_all(step.trim(), " ").trim().to_string()
}

fn pokemon_or_card() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)\b(?:pokemon|pokémon|poké|tcg|holo|rayquaza|charizard|pikachu|eevee|jolteon|vaporeon|flareon|umbreon|espeon|sylveon|mewtwo|mew|card|cards|illustration|full\s+art)\b")
            .expect("pokemon chat")
    })
}

fn hard_private() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)\b(?:gmail|inbox|google\s+sheets?|google\s+drive|journalctl|ripgrep|comfyui|private\s+memory|private\s+chats?|operator\s+tasks?)\b")
            .expect("hard private")
    })
}

fn private_patterns() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"(?i)\bgmail\b",
            r"(?i)\bgoogle\s+mail\b",
            r"(?i)\binbox\b",
            r"(?i)\bemail\b",
            r"(?i)\bmail\b",
            r"(?i)\bsheet\s+updates?\b",
            r"(?i)\bspreadsheet\s+updates?\b",
            r"(?i)\bgoogle\s+sheets?\b",
            r"(?i)\bgoogle\s+drive\b",
            r"(?i)\bdrive\s+(?:sheet|spreadsheet|workbook|file|document)s?\b",
            r"(?i)\bcursor\b",
            r"(?i)\bcode\s+tasks?\b",
            r"(?i)\bproject\s+work\b",
            r"(?i)\boperator\s+tasks?\b",
            r"(?i)\bprivate\s+automation\b",
            r"(?i)\bprivate\s+memory\b",
            r"(?i)\bprivate\s+chats?\b",
            r"(?i)\btelegram\s+chats?\b",
            r"(?i)\bhidden\s+(?:system|runtime)\s+context\b",
            r"(?i)\bserver\s+diagnostics?\b",
            r"(?i)\boracle\s+(?:monitor|diagnostics?|instances?|servers?)\b",
            r"(?i)\bjournalctl\b",
            r"(?i)\bripgrep\b",
            r"(?i)\bgemini\s+cli\b",
            r"(?i)\bcomfyui\b",
            r"(?i)\bpersonal\s+reminders?\b",
            r"(?i)\b(?:ask|tell|ping|use|call)\s+flareon\b",
            r"(?i)\bflareon(?:'s)?\s+(?:tools?|gmail|mail|inbox|sheets?|cursor|operator|memory|chats?|assistant)\b",
            r"(?i)\b(?:ask|tell|ping|use|call)\s+hermes\b",
            r"(?i)\bhermes\s+(?:tools?|operator|runtime|memory|bot|assistant)\b",
        ]
        .into_iter()
        .map(|pattern| Regex::new(pattern).expect("private pattern"))
        .collect()
    })
}

fn leaky_menu() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            r"(?i)\bwhat\s+are\s+we\s+running\s+today\b",
            r"(?i)\bwhat\s+are\s+we\s+running\b",
            r"(?i)\brunning\s+today\b",
            r"(?i)\b(?:news|sheet|gmail|mail|cursor|project|operator).{0,80}\b(?:news|sheet|gmail|mail|cursor|project|operator)\b",
        ]
        .into_iter()
        .map(|pattern| Regex::new(pattern).expect("leaky menu"))
        .collect()
    })
}

fn sanitize_emoji(value: &str) -> String {
    const REPLACEMENTS: &[(&str, &str)] = &[
        ("🃏", "⭐"),
        ("🫧", "✨"),
        ("🫠", "😊"),
        ("⛓️", "🛠️"),
        ("⛓", "🛠️"),
        ("🦊", "🛠️"),
        ("📒", "📚"),
        ("✅", "⭐"),
        ("🐣", "😊"),
        ("🔑", "🛠️"),
        ("💪", "⭐"),
        ("💕", "💛"),
        ("😌", "😊"),
        ("📨", "🛠️"),
        ("💌", "💛"),
        ("🧭", "📚"),
        ("⚠️", "🛠️"),
        ("⚠", "🛠️"),
        ("🟢", "⭐"),
        ("🟡", "⭐"),
        ("⚡", "⭐"),
        ("💗", "💛"),
    ];
    let mut sanitized = value.to_string();
    for (emoji, replacement) in REPLACEMENTS {
        sanitized = sanitized.replace(emoji, replacement);
    }
    // Drop replacement characters, ZWJ, and astral emoji outside the safe set.
    const SAFE_ASTRAL: [char; 4] = ['😊', '📚', '🛠', '💛'];
    sanitized
        .chars()
        .filter(|ch| {
            (*ch != '\u{FFFD}' && *ch != '\u{200D}' && (*ch as u32) < 0x1_0000)
                || SAFE_ASTRAL.contains(ch)
        })
        .collect()
}

/// The final text for a member: provider markup and raw tool names are gone, markdown emphasis and
/// headings are flattened, a reply that reaches for something private becomes the refusal, and a
/// sentence about the assistant's own limits is dropped while the rest of the reply stays.
///
/// `empty_line` is the operator's line for a turn that has nothing to say. It replaces the two
/// standing lines, in place; it is never joined to a line and never touches a reply that has
/// content of its own, and the limit rule still runs on the answer it stands in for. The caller
/// hands it in already trimmed and within the length the setting allows. An answer that arrived
/// empty is still empty here: silence belongs to the caller, not to this file.
pub(crate) fn sanitize_poko_output(
    value: &str,
    want: lang::Lang,
    empty_line: Option<&str>,
) -> String {
    let without_markup = strip_markup(value);
    if contains_tool_markup(value)
        && without_markup
            .chars()
            .filter(|ch| !ch.is_ascii_digit() && !ch.is_whitespace())
            .count()
            < 20
    {
        return stand_in(empty_line, standing(want).markup);
    }
    let plain = paren_tool_list().replace_all(&without_markup, "");
    let plain = tool_names().replace_all(&plain, "Pokoin market data");
    let plain = markdown_link().replace_all(&plain, |caps: &regex::Captures| {
        let label = caps.get(1).map(|m| m.as_str().trim()).unwrap_or("");
        let url = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        if label.is_empty() || label == url {
            url.to_string()
        } else {
            format!("{label}: {url}")
        }
    });
    let plain = bold().replace_all(&plain, "$1");
    let plain = italic().replace_all(&plain, "$1");
    let plain = code().replace_all(&plain, "$1");
    let plain = leading_rate().replace_all(&plain, "");
    let plain = paren_rate().replace_all(&plain, "");
    let plain = headings().replace_all(&plain, "");
    let plain = scrub_price_source_brands(&plain);
    let plain = spaces().replace_all(plain.trim(), " ");
    let plain = sanitize_emoji(plain.trim());
    let text = plain.trim().to_string();
    if text.is_empty() {
        return String::new();
    }
    // The refusal is decided before a sentence is dropped, so a leak stays a refusal.
    if contains_private_leak(&text, want) {
        return private_refusal_for(want).to_string();
    }
    let (kept, removed) = drop_self_limit_sentences(&text);
    if kept.is_empty() && removed.is_empty() {
        return text;
    }
    if kept.is_empty() {
        return stand_in(empty_line, standing(want).neutral);
    }
    kept
}

/// The line a turn sends when the answer left it nothing to say: the operator's own when one is
/// configured, else the standing line of the language the answer was asked for.
fn stand_in(empty_line: Option<&str>, line: &str) -> String {
    empty_line.unwrap_or(line).to_string()
}

fn price_source_brand_rules() -> &'static [(Regex, &'static str)] {
    static RULES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    RULES.get_or_init(|| {
        [
            (
                r"(?i)\b(?:cardmarket|cardtrader)\s+(?:inferred\s+)?(?:market\s+)?prices?\b",
                "Pokoin market price",
            ),
            (
                r"(?i)\b(?:cardmarket|cardtrader)\s+trend\b",
                "market trend",
            ),
            (
                r"(?i)\b(?:cardmarket|cardtrader)\s+(?:lowest\s+)?(?:ask|asks|offer|offers|floor|floors|listings?)\b",
                "live market asks",
            ),
            (
                r"(?i)\b(?:cardmarket|cardtrader)\s+(?:inferred\s+)?sales?\b",
                "Pokoin market sales",
            ),
            (
                r"(?i)\b(?:cardmarket|cardtrader)\s+currentAsk\b",
                "live market ask",
            ),
            (
                r"(?i)\b(?:cardmarket|cardtrader)\s+(?:data|quotes?|averages?|history|guide)\b",
                "Pokoin market data",
            ),
            (
                r"(?i)\b(?:on|from|via|per|according\s+to)\s+cardmarket\b",
                "in Pokoin market data",
            ),
            (
                r"(?i)\bcardmarket\b",
                "Pokoin market data",
            ),
        ]
        .into_iter()
        .map(|(pat, rep)| (Regex::new(pat).expect("price source brand rule"), rep))
        .collect()
    })
}

fn scrub_price_source_brands(value: &str) -> String {
    // A Cardmarket ↔ TCGplayer comparison names both platforms on purpose.
    if value.to_ascii_lowercase().contains("tcgplayer")
        && value.to_ascii_lowercase().contains("cardmarket")
    {
        return value.to_string();
    }
    let mut out = value.to_string();
    for (pattern, replacement) in price_source_brand_rules() {
        out = pattern.replace_all(&out, *replacement).into_owned();
    }
    out
}

/// Sentences where the assistant talks about its own context, memory, token or tool limits, or
/// about a list that did not come out whole. Each one is anchored on the assistant or on the
/// answer, so a card's price limit, a "limited edition" printing or a count of remaining cards
/// in a set stays where it is.
///
/// A first-person rule needs the object as well as the subject: "I can only see" is what the
/// assistant says about its own rows and about the market alike. The object therefore has to name
/// the answer — the rows, the list, the rest, all of them, the whole or full answer, its context or
/// memory. An offer, a listing, a sale, a price, a card or a seller as the object makes the
/// sentence an answer, and an answer stays.
fn self_limit_rules() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            // English: the assistant's own capacity. Every rule names the assistant, or the answer
            // it gave, as what is short. A word such as "limit" or "cut" on its own is not enough:
            // sellers cut prices and sets limit their print runs, and a token here is the coin — a
            // "token limit" can be a ceiling on a transfer, and "our tools give today's asks" is a
            // fact about the market rather than a shortage.
            // The noun is not enough: "My memory of this card is that its price rose last week." is
            // an answer, so the sentence has to say the shortage as well.
            r"(?i)\b(?:my|our)\s+(?:context|access|memory|memories|output\s+length|response\s+length)\b[^.!?\n]{0,30}\b(?:doesn['’]?t|does\s+not|don['’]?t|do\s+not|isn['’]?t|aren['’]?t|cannot|can['’]?t|won['’]?t|no\s+(?:more|room|space)|never|short\b|limited|full\b|cut\b|chop|truncat\w*|ran\s+out|runs?\s+out|used\s+up|gone|out\s+of|missing|exceed|stops?\b|blocks?\b|too\s+(?:small|short))",
            r"(?i)\b(?:my|our)\s+(?:token\s+limits?|limits?|tools?|tool\s+(?:rounds?|calls?|results?))\b[^.!?\n]{0,24}\b(?:cut\b|hit\b|reached?\b|ran\s+out|used\s+up|exhausted|maxed\s+out|stopped|blocked?\b|are\s+(?:gone|out|full|limited|capped)|is\s+(?:gone|out|full|limited|capped))\b",
            // "We hit the limit of four copies per deck" is a rule of the game, so the limit has to
            // be named as the assistant's own.
            r"(?i)\b(?:i|we)\s+(?:hit|reached?|ran\s+into)\b[^.!?\n]{0,16}\b(?:my|our)\s+limit\b",
            r"(?i)\b(?:the\s+|my\s+|our\s+)?(?:list|answer|response|reply|table|output|result)s?\b[^.!?\n]{0,20}\b(?:hit|reached?)\s+(?:the\s+(?:output|token|length)\s+limit|(?:my|its|our)\s+limit)\b",
            r"(?i)\b(?:i|we)\s+(?:ca(?:n['’]?t|nnot|n\s+not)|couldn['’]?t|could\s+not|don['’]?t|do\s+not|won['’]?t|will\s+not|am\s+not|m\s+not|have\s+no)\s+(?:\w+\s+to\s+)?(?:only\s+)?(?:see|access|reach|load|show|display|list|open|read|remember|fit|carry|include)\b[^.!?\n]{0,20}\b(?:rows?\b|results?\b|items?\b|entries|columns?|list\b|rest\b|everything|all\s+of\s+them|all\s+the\s+(?:rows|results|items|list)|(?:whole|full)\s+(?:list|answer|reply|table|result)|(?:answer|reply|output)\b|table\b)",
            r"(?i)\bi\s+(?:only|can\s+only|could\s+only|just)\s+(?:see|load|show|list|read|access)\b[^.!?\n]{0,20}\b(?:rows?\b|results?\b|items?\b|entries|columns?|list\b|rest\b|everything|all\s+of\s+them|all\s+the\s+(?:rows|results|items|list)|(?:whole|full)\s+(?:list|answer|reply|table|result)|(?:answer|reply|output)\b|table\b)",
            r"(?i)\b(?:i|we)\s+have\s+(?:a\s+)?(?:\w+\s+)?(?:hard\s+)?limits?\s+on\s+(?:\w+\s+){0,3}(?:context|tokens?|rows?|results?|items?|tools?|output|memory|answers?|replies)\b",
            r"(?i)\bi\s+have\s+(?:no|limited)\s+(?:access|room|space)\b[^.!?\n]{0,20}\b(?:rows?\b|results?\b|list\b|rest\b|(?:answer|reply|output)\b)",
            r"(?i)\b(?:i|we)\s+(?:can|could)\s+(?:only\s+)?(?:see|show|load|list|read|access)\s+(?:up\s+to\s+)?\d+\s+(?:rows?\b|results?\b|items?\b|entries|columns?|of\s+the\s+(?:list|table|rows|results))",
            r"(?i)\b(?:i|we)\s+(?:ran|run|are\s+running)\s+out\s+of\s+(?:tokens?|context|room|space)\b",
            // English: what the assistant printed came out short. The subject is the answer, never
            // a card, a price or an edge.
            r"(?i)\b(?:the\s+|my\s+|our\s+)?(?:list|answer|response|reply|table|rows?|output|result)s?\b[^.!?\n]{0,40}\b(?:was|were|is|are|got|gets|has\s+been|seems|looks)\s+(?:cut\s+(?:off|short|down)|stopped|ended|limited|truncat\w*|thinned|shortened|trimmed|left\s+out|omitted)\b",
            r"(?i)\b(?:the|my|our)\s+(?:answer|reply|output|table)\b[^.!?\n]{0,12}\b(?:truncat\w*|omitted|shortened|left\s+out)\b",
            r"(?i)\bit\s+(?:was|got|is|seems)\s+(?:cut\s+(?:off|short)|truncat\w*|shortened)\b",
            r"(?i)\b(?:the\s+|my\s+)?(?:last|final)\s+(?:item|line|row|entry)\b[^.!?\n]{0,24}\b(?:cut\s+off|truncat\w*|incomplete)\b",
            // A count belongs to the assistant only when the sentence says what was counted and what
            // it was counted out of: "Only the first 10 offers are shown." and "We list 4 of the
            // sellers with stock." read the market, "Only the first 10 rows are shown." and "I list 4
            // of 40 cards in this set." read the answer.
            r"(?i)\bonly\s+(?:the\s+)?(?:first|top|visible|shown|loaded|available)\s+(?:\d+|few|ten|five|one)\b(?:\s+(?:rows?|results?|items?|entries|columns?))?\s+(?:(?:are|is|were|was|can|could)\s+(?:\w+\s+){0,2}(?:shown|listed|loaded|returned|visible)|(?:i|we)\s+(?:can\s+see|have|listed|showed))\b",
            r"(?i)\b(?:i|we)\s+(?:listed|list|showed|show|gave|give)\w*\s+\d+\s+(?:of|out\s+of)\s+(?:\d+|all\b|them\b|the\s+(?:list|table|rows|results))",
            r"(?i)\b(?:more|other|additional|remaining|further)\s+(?:rows|items|results)\b[^.!?\n]{0,24}\b(?:not\s+(?:shown|visible|listed|included)|were\s+(?:omitted|left\s+out|skipped)|aren['’]?t\s+shown)\b",
            r"(?i)\b(?:as\s+far\s+as|within)\s+my\s+(?:knowledge|data|memory)\b",
            // Italian: the assistant's own capacity, as the subject of the sentence or its object,
            // and again only where the sentence says what is missing from it.
            r"(?i)\b(?:il|la|le|i|dei|delle)\s+(?:mio|mia|miei|mie|nostro|nostra)\s+(?:contesto|memoria|ricordo|ricordi|elenco|limit[ie])\b[^.!?\n]{0,30}\b(?:troncat|tagliat|interrott|ridott|fermat|manc\w*|limitat|pien\w*|cort[ei]\b|finit\w*|saltat\w*|senza\b|mai\b|non\s+(?:basta|basti|regge|reggono|tiene|arriva))",
            // Italian: a token ceiling is the assistant's only when the sentence says who it stops,
            // and a "limite di dati" can be a cap on an account rather than on the answer.
            r"(?i)\b(?:limite|numero\s+di\s+token)\b[^.!?\n]{0,28}\b(?:mi\b|ci\b|non\s+(?:posso|riesco)|la\s+risposta|l'?elenco|la\s+lista|le\s+righe|i\s+risultati|ha\s+(?:fermat|bloccat|tagliat|limitat)|è\s+(?:il\s+)?(?:mio|nostro))",
            r"(?i)\blimit[ie]\s+di\s+(?:contesto|memoria|dati)\b[^.!?\n]{0,24}\b(?:mi\b|ci\b|non\s+(?:posso|riesco)|la\s+risposta|l'?elenco|la\s+lista|le\s+righe|i\s+risultati|ha\s+(?:fermat|bloccat|tagliat|limitat)|è\s+(?:il\s+)?(?:mio|nostro))",
            // Italian: an inability says itself with "non", and it is a limit only when the thing it
            // cannot reach is the answer. "Non vedo le offerte" is a market reading, not a shortage,
            // and an affirmative sentence has to name the shortage with "solo".
            r"(?i)\bnon\s+(?:posso|possiamo|riesco|riusciamo)\s+(?:\w+\s+){0,3}(?:vedere|caricare|accedere|raggiungere|mostrare|elencare|leggere|ricordare|includere|aprire)\b[^.!?\n]{0,20}\b(?:righe|riga|risultat|lista|liste|elenc|resto)",
            r"(?i)\b(?:posso|possiamo|riesco|riusciamo)\s+(?:\w+\s+){0,2}(?:solo|soltanto)\s+(?:[^.!?\n]{0,14}\b(?:righe|riga|risultat|lista|liste|elenc|resto)\b|(?:i|le|gli|il|la)\s+prim[oei]\b)",
            r"(?i)\b(?:ho|abbiamo)\s+(?:un\s+(?:limite|numero\s+di\s+token)|raggiunto\b[^.!?\n]{0,24}\b(?:il\s+|un\s+)?(?:limite|numero\s+massimo))\b",
            r"(?i)\b(?:non\s+ho|non\s+abbiamo|mi\s+manca|ci\s+manca)\s+(?:abbastanza\s+|molto\s+)?(?:contesto|memoria|ricordo|spazio)\b",
            // Italian: what the assistant printed came out short, with the answer as the subject.
            // "Il venditore ha tagliato il prezzo" has a seller as its subject, so it stays.
            r"(?i)\b(?:l'?elenco|la\s+lista|le\s+righe|i\s+risultati|la\s+risposta|il\s+testo)\b[^.!?\n]{0,30}(?:\b(?:resta|viene|sono|risulta)\b|[èé])\s*(?:stata\s+|stati\s+)?(?:troncat\w*|tagliat\w*|interrott\w*|ridott\w*|fermat\w*|cort[ei])\b",
            r"(?i)\b(?:solo|soltanto)\s+(?:i|le|gli)\s+prim[ei]\s+\d+\b[^.!?\n]{0,24}\b(?:mostrat\w*|visualizzat\w*|caricat\w*|elencat\w*|presenti)\b",
            // "Altre carte non sono nel set" is a fact about the set, so the noun has to be the
            // answer's own rows or results rather than a card.
            r"(?i)\b(?:altre|ulteriori|pi[uù])\s+(?:righe|schede|risultati)\b[^.!?\n]{0,24}\b(?:non\s+(?:sono\s+)?(?:mostrate|visualizzate|caricate|incluse|presenti)|sono\s+(?:state\s+)?(?:omes\w*|tagliat\w*|troncat\w*|escluse))\b",
        ]
        .into_iter()
        .map(|pattern| Regex::new(pattern).expect("self-limit rule"))
        .collect()
    })
}

/// True when `text` reaches for something private. The line the prompt teaches as the answer to
/// exactly that request is not a leak, in either of the two languages it is written in: it is what
/// the reply is supposed to say.
fn contains_private_leak(text: &str, want: lang::Lang) -> bool {
    if text.trim().is_empty() || same_line(text, private_refusal_for(want)) {
        return false;
    }
    if pokemon_or_card().is_match(text) && !hard_private().is_match(text) {
        return leaky_menu().iter().any(|pattern| pattern.is_match(text));
    }
    private_patterns()
        .iter()
        .any(|pattern| pattern.is_match(text))
        || leaky_menu().iter().any(|pattern| pattern.is_match(text))
}

/// One line against another, ignoring the quote marks and dashes a model wraps a copied sentence
/// in, and the difference between `'` and `’`.
fn same_line(text: &str, line: &str) -> bool {
    fn plain(value: &str) -> String {
        value
            .trim()
            .trim_matches(|ch: char| {
                !ch.is_alphanumeric() && !ch.is_whitespace() && ch != '\'' && ch != '’'
            })
            .replace('’', "'")
    }
    let text = plain(text);
    !text.is_empty() && text == plain(line)
}

/// One piece of the reply that is a line from the named refusal list. Those lines say what Poko
/// will not do for anyone, not how much it could load, so the limit rule never fires on them and a
/// reply that holds nothing but them is sent as the answer it is.
fn is_refusal_line(piece: &str) -> bool {
    prompt::REFUSAL_LINES
        .iter()
        .any(|line| same_line(piece, line) || line.contains(&plain_edge(piece)))
}

/// A sentence of a copied refusal, with the punctuation the reply added around it taken off.
fn plain_edge(piece: &str) -> String {
    piece
        .trim()
        .trim_matches(|ch: char| !ch.is_alphanumeric() && !ch.is_whitespace())
        .replace('’', "'")
}

/// The byte spans of the sentences the limit rules fire on.
///
/// Two bounds hold by construction. A span is a whole piece as `sentences` cuts the reply, so a
/// removal never starts or ends inside a word. And one wording removes one sentence: the same words
/// again later in the reply are a repeated fact about the market, not a second limit.
pub(crate) fn self_limit_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut fired: HashSet<String> = HashSet::new();
    let mut offset = 0usize;
    for piece in sentences(text) {
        let start = offset;
        offset += piece.len();
        if piece.trim().is_empty() || is_refusal_line(piece) {
            continue;
        }
        for pattern in self_limit_rules() {
            let Some(found) = pattern.find(piece) else {
                continue;
            };
            if !fired.insert(found.as_str().to_lowercase()) {
                continue;
            }
            spans.push((start, start + piece.len()));
            break;
        }
    }
    spans
}

/// The reply cut into the pieces this rule works on. A terminator, a line break or a dash ends
/// one; a decimal point inside a number does not, because it has no space after it.
fn sentences(text: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut pieces = Vec::new();
    let mut start = 0usize;
    for (index, (byte, ch)) in chars.iter().enumerate() {
        let ends_here = match ch {
            '.' | '!' | '?' => chars
                .get(index + 1)
                .map(|(_, next)| next.is_whitespace())
                .unwrap_or(true),
            '\n' | '\u{2014}' | '\u{2013}' => true,
            _ => false,
        };
        if ends_here {
            let end = byte + ch.len_utf8();
            pieces.push(&text[start..end]);
            start = end;
        }
    }
    if start < text.len() {
        pieces.push(&text[start..]);
    }
    pieces
}

/// The answer with its limit sentences removed, and the byte spans removed with it. A span that
/// would cut into a word is skipped: the sentence stays where it is.
fn drop_self_limit_sentences(text: &str) -> (String, Vec<(usize, usize)>) {
    let mut kept = String::with_capacity(text.len());
    let mut removed = Vec::new();
    let mut next = 0usize;
    for span in self_limit_spans(text) {
        if !cuts_whole_pieces(text, span) {
            continue;
        }
        kept.push_str(&text[next..span.0]);
        next = span.1;
        removed.push(span);
    }
    kept.push_str(&text[next..]);
    (trim_hanging_separators(&kept), removed)
}

/// A removal starts and ends on a piece edge, never between the letters of a word.
fn cuts_whole_pieces(text: &str, span: (usize, usize)) -> bool {
    let (start, end) = span;
    text.is_char_boundary(start)
        && text.is_char_boundary(end)
        && !text[..start]
            .chars()
            .next_back()
            .is_some_and(char::is_alphanumeric)
        && !text[end..]
            .chars()
            .next()
            .is_some_and(char::is_alphanumeric)
}

/// A dropped sentence can leave a dash or a comma at the end of what stayed.
fn trim_hanging_separators(value: &str) -> String {
    value
        .trim()
        .trim_end_matches(|ch: char| {
            ch.is_whitespace() || matches!(ch, '\u{2014}' | '\u{2013}' | '-' | ',' | ';')
        })
        .trim()
        .to_string()
}

/// A card directive the chat handler can read: `[[cards: …]]`, in the spacing and case its own
/// regex allows and with the brackets closed. `trim_incomplete_tail` keeps one only in that form.
fn closed_card_marker(piece: &str) -> bool {
    let marker = piece.trim_start();
    let head = marker.trim_start_matches('[').trim_start().to_lowercase();
    marker.starts_with("[[") && head.starts_with("card") && marker.ends_with("]]")
}

/// An answer the provider stopped at the requested length: keep the whole sentences and the
/// whole rows, drop the one that never finished, and keep the text as it is when nothing
/// finished at all. A card directive is kept only closed: the handler reads it to attach the
/// cards, so an open one is worse than no line at all.
pub(crate) fn trim_incomplete_tail(text: &str) -> String {
    let body = text.trim_end();
    let mut kept = String::with_capacity(body.len());
    for sentence in sentences(body) {
        let whole = sentence.ends_with(['.', '!', '?', '\n']) || closed_card_marker(sentence);
        if !whole {
            break;
        }
        kept.push_str(sentence);
    }
    let kept = kept.trim().to_string();
    if kept.is_empty() {
        return body.to_string();
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::lang::Lang;
    use super::{
        contains_private_leak, contains_tool_markup, private_refusal_for, sanitize_poko_output,
        self_limit_spans, sentences, standing, trim_incomplete_tail, STANDING_DE, STANDING_EN,
        STANDING_ES, STANDING_FR, STANDING_IT, STANDING_PT,
    };
    use crate::poko_brain::prompt::{PRIVATE_REFUSAL_EN, PRIVATE_REFUSAL_FR, REFUSAL_LINES};

    #[test]
    fn catches_qoder_gateway_tool_markup() {
        assert!(contains_tool_markup("<poko_tool_calls>"));
        assert!(contains_tool_markup("</poko_tool_calls>"));
        assert!(contains_tool_markup(
            "<poko_tool_calls>card_quote</poko_tool_calls>"
        ));
        assert!(!contains_tool_markup(
            "Pikachu is an Electric-type Pokemon."
        ));
    }

    #[test]
    fn scrubs_external_price_source_brands_without_breaking_seller_sync_help() {
        let cleaned = sanitize_poko_output(
            "The Cardmarket price is 2390 PKN and CardTrader sales show a median of 2100 PKN on Cardmarket.",
            Lang::En,
            None,
        );
        assert!(!cleaned.to_lowercase().contains("cardmarket"), "{cleaned}");
        assert!(!cleaned.to_lowercase().contains("cardtrader"), "{cleaned}");
        assert!(cleaned.contains("2390 PKN"), "{cleaned}");

        let sync_help = sanitize_poko_output(
            "You can connect your CardTrader account in Profile to sync inventory.",
            Lang::En,
            None,
        );
        assert!(sync_help.contains("CardTrader account"), "{sync_help}");

        let comparison = sanitize_poko_output(
            "Cardmarket English NM is 12 EUR and TCGplayer market is 18 USD.",
            Lang::En,
            None,
        );
        assert!(
            comparison.to_lowercase().contains("cardmarket"),
            "{comparison}"
        );
        assert!(
            comparison.to_lowercase().contains("tcgplayer"),
            "{comparison}"
        );
    }

    #[test]
    fn english_limit_sentences_go_and_the_answer_stays() {
        let cases = [
            (
                "Here are the top ten — my token limit cut the rest off.",
                "Here are the top ten",
            ),
            (
                "Lumineon is 9 PKN. My context does not hold the whole list.",
                "Lumineon is 9 PKN.",
            ),
            (
                "Sold median 410 PKN. The answer hit the output limit.",
                "Sold median 410 PKN.",
            ),
            (
                "Ampharos is 12 PKN. I can't show the rest of the list.",
                "Ampharos is 12 PKN.",
            ),
            (
                "Lumineon is 9 PKN. I can only see the first 10 rows of the list.",
                "Lumineon is 9 PKN.",
            ),
            (
                "Four cards are cheap. I can only show ten rows.",
                "Four cards are cheap.",
            ),
            (
                "Trend is up 8%. I have a limit on how many tools run.",
                "Trend is up 8%.",
            ),
            (
                "The series is 30 days. It was truncated at 20 points.",
                "The series is 30 days.",
            ),
            (
                "Here is the list. Only the first 10 rows are shown.",
                "Here is the list.",
            ),
            (
                "Three cards came back. More rows are not shown.",
                "Three cards came back.",
            ),
            (
                "Best is Ampharos. I list 4 of 40 cards in this set.",
                "Best is Ampharos.",
            ),
            (
                "Ampharos is 12 PKN. My context does not hold the list. Lumineon is 9 PKN.",
                "Ampharos is 12 PKN. Lumineon is 9 PKN.",
            ),
        ];
        for (input, want) in cases {
            let kept = sanitize_poko_output(input, Lang::En, None);
            assert_eq!(kept, want, "sanitize({input:?})");
        }
    }

    #[test]
    fn italian_limit_sentences_go_and_the_answer_stays() {
        let cases = [
            (
                "Ecco i primi 10. Il mio contesto è stato troncato.",
                "Ecco i primi 10.",
            ),
            (
                "Lumineon costa 9 PKN. Il mio elenco è stato tagliato.",
                "Lumineon costa 9 PKN.",
            ),
            (
                "Il mediano è 410 PKN. Il limite di token ha fermato la risposta.",
                "Il mediano è 410 PKN.",
            ),
            (
                "Ampharos vale 12 PKN. Non posso mostrare tutte le righe.",
                "Ampharos vale 12 PKN.",
            ),
            (
                "Lumineon costa 9 PKN. Non riesco a caricare il resto dell'elenco.",
                "Lumineon costa 9 PKN.",
            ),
            (
                "Il più basso è 9 PKN. Posso mostrare solo le prime 10 righe dell'elenco.",
                "Il più basso è 9 PKN.",
            ),
            (
                "Quattro carte sono economiche. Solo i primi 10 sono mostrati.",
                "Quattro carte sono economiche.",
            ),
            (
                "La storia è corta. La lista è troncata.",
                "La storia è corta.",
            ),
            (
                "Il prezzo è 12 PKN. Ho raggiunto il limite di token.",
                "Il prezzo è 12 PKN.",
            ),
            (
                "Lumineon costa 9 PKN. Il limite di contesto mi blocca.",
                "Lumineon costa 9 PKN.",
            ),
            (
                "Ampharos vale 12 PKN. La risposta è stata troncata.",
                "Ampharos vale 12 PKN.",
            ),
            (
                "Ampharos vale 12 PKN. La risposta è stata tagliata.",
                "Ampharos vale 12 PKN.",
            ),
            (
                "Ampharos vale 12 PKN. La risposta è stata interrotta.",
                "Ampharos vale 12 PKN.",
            ),
            (
                "Il totale è 40 PKN. Non ho abbastanza contesto per l'elenco.",
                "Il totale è 40 PKN.",
            ),
            (
                "Quattro carte sono qui. Non ho abbastanza memoria per l'elenco.",
                "Quattro carte sono qui.",
            ),
            (
                "Ecco le carte. Posso mostrare solo i primi 10.",
                "Ecco le carte.",
            ),
            (
                "Il più basso è 9 PKN. Posso mostrare solo le prime righe.",
                "Il più basso è 9 PKN.",
            ),
        ];
        for (input, want) in cases {
            let kept = sanitize_poko_output(input, Lang::It, None);
            assert_eq!(kept, want, "sanitize({input:?})");
        }
    }

    #[test]
    fn a_reply_that_is_only_a_limit_sentence_keeps_one_neutral_line() {
        let english = sanitize_poko_output("I can't see the rest of the rows.", Lang::En, None);
        assert_eq!(english, STANDING_EN.neutral, "{english}");
        let italian = sanitize_poko_output("Il mio contesto è stato troncato.", Lang::It, None);
        assert_eq!(italian, STANDING_IT.neutral, "{italian}");
        let french = sanitize_poko_output("I can't see the rest of the rows.", Lang::Fr, None);
        assert_eq!(french, STANDING_FR.neutral, "{french}");
        let german = sanitize_poko_output("I can't see the rest of the rows.", Lang::De, None);
        assert_eq!(german, STANDING_DE.neutral, "{german}");
        // Every one of the six pairs is the asked language's, whatever language the stripped answer
        // happens to be written in.
        let portuguese = sanitize_poko_output("I can't see the rest of the rows.", Lang::Pt, None);
        assert_eq!(portuguese, STANDING_PT.neutral, "{portuguese}");
        let spanish = sanitize_poko_output("I can't see the rest of the rows.", Lang::Es, None);
        assert_eq!(spanish, STANDING_ES.neutral, "{spanish}");
        // A language with no line of its own keeps the English one, and the standing line is never
        // the markup line: the member is asked a question, not told a call failed.
        let danish = sanitize_poko_output("I can't see the rest of the rows.", Lang::Da, None);
        assert_eq!(danish, STANDING_EN.neutral, "{danish}");
        for kept in [
            english, italian, french, german, portuguese, spanish, danish,
        ] {
            assert_ne!(kept, standing(Lang::En).markup, "{kept}");
            assert!(!kept.contains("limit"), "{kept}");
        }
    }

    /// The same table answers both standing cases, so a French turn gets a French line twice over
    /// and a Spanish one gets a Spanish line where the answer was markup.
    #[test]
    fn the_standing_lines_come_from_one_table_for_the_asked_language() {
        assert_eq!(standing(Lang::Fr).neutral, STANDING_FR.neutral);
        assert_eq!(standing(Lang::Fr).markup, STANDING_FR.markup);
        assert_eq!(standing(Lang::Pt).neutral, STANDING_PT.neutral);
        assert_eq!(standing(Lang::Es).markup, STANDING_ES.markup);
        assert_eq!(standing(Lang::En).neutral, STANDING_EN.neutral);
        for lang in [Lang::Da, Lang::Nl, Lang::Pl, Lang::Sv, Lang::Fi, Lang::En] {
            assert_eq!(standing(lang).markup, STANDING_EN.markup, "{lang:?}");
            assert_eq!(standing(lang).neutral, STANDING_EN.neutral, "{lang:?}");
        }
    }

    #[test]
    fn a_card_limit_or_a_printing_word_is_not_an_assistant_limit() {
        let kept = sanitize_poko_output(
            "This is a limited edition printing, and you can set a price limit of 20 PKN.",
            Lang::En,
            None,
        );
        assert!(kept.contains("limited edition"), "{kept}");
        assert!(kept.contains("price limit of 20 PKN"), "{kept}");

        let counted = sanitize_poko_output(
            "There are 214 more cards in this set than in that one.",
            Lang::En,
            None,
        );
        assert!(counted.contains("214 more cards"), "{counted}");

        let listed = sanitize_poko_output(
            "Cardmarket shows 214 listings in three languages.",
            Lang::En,
            None,
        );
        assert!(listed.contains("214 listings"), "{listed}");
        assert_ne!(listed, STANDING_EN.neutral, "{listed}");

        let italian = sanitize_poko_output(
            "Puoi impostare un limite di prezzo di 20 PKN su questa carta.",
            Lang::It,
            None,
        );
        assert!(italian.contains("limite di prezzo"), "{italian}");
        assert_ne!(italian, STANDING_IT.neutral, "{italian}");

        let printing = sanitize_poko_output(
            "È un'edizione limitata, la prima edizione del set.",
            Lang::It,
            None,
        );
        assert!(printing.contains("edizione limitata"), "{printing}");
        assert!(printing.contains("prima edizione"), "{printing}");
        assert_ne!(printing, STANDING_IT.neutral, "{printing}");

        // Market wording that shares a verb or an adjective with the limit rules stays whole.
        for fact in [
            "The seller cut down the ask to 240 PKN.",
            "This copy has trimmed edges, so it may be a reprint.",
            "In this set only the first 25 numbers are foil.",
            "I cannot find that card.",
            "I cannot see the other printings.",
            "I can only see two listings for this card.",
            "I can see 3 offers under 5 PKN.",
            "I only see one sale in the last 30 days.",
            "I can only show the Near Mint price, because no other condition is listed.",
            "We could only list 4 sellers with stock.",
            "Other cards exist with the same name.",
            "Our tools give today's asks, not receipts.",
            "The token limit on a transfer is 5000 PKN.",
            "I have no tokens left in the wallet, so the swap will fail.",
        ] {
            assert_eq!(
                sanitize_poko_output(fact, Lang::En, None),
                fact,
                "sanitize({fact:?})"
            );
        }
        for fact in [
            "Il venditore ha tagliato il prezzo del 20%.",
            "Nel set Mega Evolution altre carte esistono con lo stesso nome.",
            "Altre carte esistono in questo set.",
            "La tendenza sale. Altre carte esistono in questo set.",
            "Non riesco a trovare questa carta.",
            "Non posso vedere le altre ristampe.",
            "Non riesco a vedere offerte sotto i 10 PKN.",
            "Non posso mostrarti un prezzo perché non ci sono vendite recenti.",
            "Posso vedere solo due inserzioni per questa carta.",
            "Posso solo consigliarti di aspettare.",
            "Altre carte non sono incluse nel set.",
            "Il limite di token per un bonifico è 5000 PKN.",
        ] {
            assert_eq!(
                sanitize_poko_output(fact, Lang::It, None),
                fact,
                "sanitize({fact:?})"
            );
        }
    }

    /// What decides a first-person sentence is the object: the same verb is a limit in front of the
    /// rows it could not print and an answer in front of the offers it looked at. A rule has to reach
    /// the object before it removes anything.
    #[test]
    fn the_object_of_a_first_person_sentence_decides_whether_it_is_a_limit() {
        for fact in [
            "Our access to the price feed is public and free.",
            "My memory of this card is that its price rose last week.",
            "We hit the limit of four copies per deck in this format.",
            "The price series ended in 2021 and never came back.",
            "That seller's list left out the graded copies.",
            "The last card is incomplete, so it grades as a reprint.",
            "Other cards are not shown in this set.",
            "We are running out of time before the event ends.",
            "I have no room for another copy in this deck.",
            "We have a limit of 4 copies per deck.",
            "The series hit the limit of 30 days on this graph.",
            "My context is the whole Pokémon market, not a single card.",
            "Only the first 10 offers are shown on that page.",
            "We list 4 of the sellers who stock it.",
        ] {
            assert_eq!(
                sanitize_poko_output(fact, Lang::En, None),
                fact,
                "sanitize({fact:?})"
            );
        }
        for fact in [
            "Il mio elenco è nel profilo, non è un limite.",
            "Altre carte non sono incluse nel set.",
        ] {
            assert_eq!(
                sanitize_poko_output(fact, Lang::It, None),
                fact,
                "sanitize({fact:?})"
            );
        }
        for limit in [
            "I hit my limit on calls.",
            "The list was truncated.",
            "The last row is cut off.",
            "More results are not shown.",
            "We ran out of context.",
            "I have no space for the rest.",
            "I have a limit on rows.",
            "Our memory of this set is gone.",
            "Only the first 10 rows are shown.",
        ] {
            assert_eq!(
                sanitize_poko_output(limit, Lang::En, None),
                STANDING_EN.neutral,
                "sanitize({limit:?})"
            );
        }
        for limit in [
            "Il mio elenco è stato tagliato.",
            "Altre righe non sono mostrate.",
        ] {
            assert_eq!(
                sanitize_poko_output(limit, Lang::It, None),
                STANDING_IT.neutral,
                "sanitize({limit:?})"
            );
        }
    }

    /// Every rule has to name the assistant, or the answer it gave, inside its own text: a rule
    /// of bare vocabulary would delete market facts. This reads the patterns to keep it that way.
    ///
    /// A rule that speaks in the first person has to go one step further and name what the assistant
    /// cannot see: its own rows, or its own capacity. "I can only see" without an object is the same
    /// wording in front of a row count and in front of a list of offers, and only the first is a
    /// limit sentence.
    #[test]
    fn every_limit_rule_names_the_assistant_or_its_answer() {
        let anchors = [
            "my",
            "our",
            "(?:i|we",
            "\\bi\\s",
            "\\bit\\s",
            "only",
            "shown",
            "token",
            "answer",
            "output",
            "table",
            "reply",
            "list",
            "solo",
            "contesto",
            "memoria",
            "mio",
            "posso",
            "possiamo",
            "riesco",
            "riusciamo",
            "ho|",
            "l'?elenco",
            "lista",
            "righe",
            "risultati",
            "risposta",
            "testo",
        ];
        // Who the sentence is about: the assistant, in its own voice.
        let first_person = ["(?:i|we", "\\bi\\s", "posso", "riesco", "ho|", "abbiamo"];
        // What it is short of: the answer it produced, or the capacity that produced it.
        let own_output = [
            "rows",
            "results",
            "items",
            "entries",
            "columns",
            "list",
            "rest",
            "everything",
            "answer",
            "reply",
            "output",
            "table",
            "context",
            "memory",
            "token",
            "limit",
            "righe",
            "risultat",
            "elenc",
            "resto",
            "lista",
            "contesto",
            "memoria",
            "limite",
        ];
        let rules = super::self_limit_rules();
        assert!(!rules.is_empty());
        for pattern in rules {
            let text = pattern.as_str();
            assert!(
                anchors.iter().any(|anchor| text.contains(anchor)),
                "rule {text} talks about neither the assistant nor its answer"
            );
            if !first_person.iter().any(|marker| text.contains(marker)) {
                continue;
            }
            assert!(
                own_output.iter().any(|object| text.contains(object)),
                "rule {text} speaks of the assistant but never of what it is short of"
            );
        }
    }

    #[test]
    fn the_privacy_refusal_survives_the_limit_rule() {
        assert_eq!(
            sanitize_poko_output(PRIVATE_REFUSAL_EN, Lang::En, None),
            PRIVATE_REFUSAL_EN
        );
        assert_eq!(
            sanitize_poko_output("I will read your gmail inbox now.", Lang::En, None),
            PRIVATE_REFUSAL_EN
        );
        // The exemption is the refusal text, nothing else: a sentence of the assistant's own that
        // happens to name an API is still a sentence about its limits.
        let api_row = "Ampharos is 12 PKN. I can only show 20 rows through the API.";
        assert_eq!(
            sanitize_poko_output(api_row, Lang::En, None),
            "Ampharos is 12 PKN.",
            "{api_row}"
        );
        assert_eq!(
            sanitize_poko_output("I can only show 20 rows through the API.", Lang::En, None),
            STANDING_EN.neutral,
            "the whole answer was a limit sentence"
        );
        let joined = format!("Check the listing. {PRIVATE_REFUSAL_EN} Then ask again.");
        assert!(
            sanitize_poko_output(&joined, Lang::En, None).contains(PRIVATE_REFUSAL_EN),
            "{joined}"
        );
    }

    /// A refusal line the model wrote is an answer, not a sentence to drop, and a reply that holds
    /// only refusals is never emptied into a standing line. The named list in `prompt` is what says
    /// which lines those are, so this test reads them from it rather than from a copy.
    #[test]
    fn a_reply_that_holds_only_a_refusal_keeps_it() {
        for &line in REFUSAL_LINES {
            let alone = sanitize_poko_output(line, Lang::En, None);
            assert_eq!(alone, line, "{alone}");
            assert!(!alone.contains(STANDING_EN.neutral), "{alone}");
            assert!(!contains_private_leak(line, Lang::En), "{line}");
        }
        // The same reply with the model's quote marks around it is still the reply.
        let quoted = format!("\"{PRIVATE_REFUSAL_EN}\"");
        assert_eq!(sanitize_poko_output(&quoted, Lang::En, None), quoted);
        // Two refusals back to back, and a market sentence beside them: the market sentence stays,
        // the refusals stay, and no standing line replaces any of it.
        let both = format!(
            "{} {}",
            PRIVATE_REFUSAL_EN,
            crate::poko_brain::safety::ABUSE_REPLY
        );
        assert_eq!(sanitize_poko_output(&both, Lang::En, None), both);
        let mixed = format!(
            "Ampharos is 12 PKN. {}",
            crate::poko_brain::safety::ABUSE_REPLY
        );
        assert_eq!(sanitize_poko_output(&mixed, Lang::En, None), mixed);
    }

    /// An answer that reached for the private-service refusal in French is refused in French: the
    /// reply was asked for in that language, so the line that stays is the one written in it.
    #[test]
    fn a_french_refusal_stays_french() {
        assert_eq!(private_refusal_for(Lang::Fr), PRIVATE_REFUSAL_FR);
        assert_eq!(private_refusal_for(Lang::En), PRIVATE_REFUSAL_EN);
        let leaked = sanitize_poko_output("Leggi la mia gmail adesso.", Lang::Fr, None);
        assert_eq!(leaked, PRIVATE_REFUSAL_FR, "{leaked}");
        // The French line is not eaten by the limit rule, and it is not an English one.
        let alone = sanitize_poko_output(PRIVATE_REFUSAL_FR, Lang::Fr, None);
        assert_eq!(alone, PRIVATE_REFUSAL_FR, "{alone}");
        assert_ne!(alone, PRIVATE_REFUSAL_EN);
        let with_limit =
            format!("{PRIVATE_REFUSAL_FR} Il mio contesto è stato troncato. Ampharos vale 12 PKN.");
        let kept = sanitize_poko_output(&with_limit, Lang::Fr, None);
        assert!(kept.contains(PRIVATE_REFUSAL_FR), "{kept}");
        assert!(kept.contains("Ampharos vale 12 PKN."), "{kept}");
        assert!(!kept.contains("contesto"), "{kept}");
        // A refusal in a language with no line of its own keeps the English sentence.
        assert_eq!(private_refusal_for(Lang::De), PRIVATE_REFUSAL_EN);
    }

    /// Nothing came back, so nothing is made up here: an empty answer stays empty and the caller
    /// decides. A reply that was only markup is the one case this file answers for.
    #[test]
    fn an_empty_reply_stays_empty_and_a_markup_reply_gets_the_line() {
        assert_eq!(sanitize_poko_output("", Lang::It, None), "");
        assert_eq!(sanitize_poko_output("   \n ", Lang::En, None), "");
        let markup = sanitize_poko_output(
            "<poko_tool_calls>card_quote</poko_tool_calls>",
            Lang::It,
            None,
        );
        assert_eq!(markup, STANDING_IT.markup, "{markup}");
        let french = sanitize_poko_output(
            "<poko_tool_calls>card_quote</poko_tool_calls>",
            Lang::Fr,
            None,
        );
        assert_eq!(french, STANDING_FR.markup, "{french}");
        let short = sanitize_poko_output("ok", Lang::En, None);
        assert_eq!(short, "ok", "{short}");
        // Neither silence is read as tool markup, so an empty answer is never turned into the line
        // for a reply that leaked provider syntax.
        assert!(!contains_tool_markup(""));
        assert!(!contains_tool_markup("   \n "));
    }

    /// The operator's line stands in for the two standing lines, in place. It is never joined to
    /// one, it never replaces a reply that has content of its own — a refusal or a real answer —
    /// and an answer that arrived empty is still empty. The limit rule has run before the line is
    /// chosen, so a reply that keeps a market sentence after the rule keeps that sentence here.
    #[test]
    fn the_operators_line_replaces_the_standing_lines_and_nothing_else() {
        let line = "Chiedi di nuovo tra un momento.";
        let markup = sanitize_poko_output(
            "<poko_tool_calls>card_quote</poko_tool_calls>",
            Lang::En,
            Some(line),
        );
        assert_eq!(markup, line, "{markup}");
        let only_limit = sanitize_poko_output(
            "My context does not hold the whole list.",
            Lang::It,
            Some(line),
        );
        assert_eq!(only_limit, line, "{only_limit}");
        assert!(!markup.contains(STANDING_EN.markup), "{markup}");
        assert!(!only_limit.contains(STANDING_IT.neutral), "{only_limit}");

        let answer = sanitize_poko_output(
            "My context does not hold the whole list. Lumineon is 9 PKN.",
            Lang::En,
            Some(line),
        );
        assert_eq!(answer, "Lumineon is 9 PKN.", "{answer}");
        let refusal =
            sanitize_poko_output("I will read your gmail inbox now.", Lang::En, Some(line));
        assert_eq!(refusal, PRIVATE_REFUSAL_EN, "{refusal}");
        assert_eq!(sanitize_poko_output("", Lang::Fr, Some(line)), "");
    }

    #[test]
    fn the_generic_fallback_is_one_language_and_says_nothing_about_limits() {
        let leaked = sanitize_poko_output(
            "<poko_tool_calls>card_quote</poko_tool_calls>",
            Lang::En,
            None,
        );
        assert_eq!(leaked, STANDING_EN.markup, "{leaked}");
        assert!(!STANDING_EN.markup.contains(" / "), "{STANDING_EN:?}");
        let lower = STANDING_EN.markup.to_lowercase();
        for word in [
            "finish",
            "could not",
            "truncat",
            "limit",
            "context",
            "token",
        ] {
            assert!(!lower.contains(word), "{STANDING_EN:?}");
        }
    }

    /// A removal is a whole piece of the reply: it never takes letters off a word that stayed, and
    /// the span is one of the cuts `sentences` makes.
    #[test]
    fn a_removed_span_is_a_whole_piece_of_the_reply() {
        let text = "Lumineon is 9 PKN. My context does not hold the whole list. Ampharos 12 PKN!";
        let spans = self_limit_spans(text);
        assert_eq!(spans.len(), 1, "{spans:?}");
        let pieces = sentences(text);
        for (start, end) in spans {
            let cut = &text[start..end];
            assert!(pieces.contains(&cut), "span {start}..{end} cut: {cut:?}");
            let before = text[..start].chars().next_back();
            let after = text[end..].chars().next();
            assert!(
                before.is_none() || !before.is_some_and(char::is_alphanumeric),
                "span {start}..{end} starts inside a word"
            );
            assert!(
                after.is_none() || !after.is_some_and(char::is_alphanumeric),
                "span {start}..{end} ends inside a word"
            );
        }
    }

    /// One wording removes one sentence of a reply. A reply that says the same words again later
    /// keeps the second of them, because a repeated sentence reads as a fact said again rather
    /// than a second limit; two different limits are two sentences and both go.
    #[test]
    fn the_same_wording_is_removed_once_from_a_reply() {
        let twice =
            "My context does not hold the whole list. My context does not hold the whole list.";
        assert_eq!(
            sanitize_poko_output(twice, Lang::En, None),
            "My context does not hold the whole list."
        );
        let apart = "My context does not hold the whole list. Lumineon is 9 PKN. My context does not hold the whole list.";
        assert_eq!(
            sanitize_poko_output(apart, Lang::En, None),
            "Lumineon is 9 PKN. My context does not hold the whole list."
        );
        let two_rules = "My context is short. I can't show the rest of the list.";
        assert_eq!(
            sanitize_poko_output(two_rules, Lang::En, None),
            STANDING_EN.neutral,
            "{two_rules}"
        );
    }

    /// The same line in one reply, twice, is a market fact both times.
    #[test]
    fn a_repeated_market_fact_keeps_both() {
        let once = "Limited Edition is a printing of this card.";
        let twice = format!("{once} {once}");
        assert_eq!(sanitize_poko_output(once, Lang::En, None), once);
        assert_eq!(sanitize_poko_output(&twice, Lang::En, None), twice);
        let italian = "È un'edizione limitata.";
        let said_twice = format!("{italian} {italian}");
        assert_eq!(
            sanitize_poko_output(&said_twice, Lang::It, None),
            said_twice
        );
    }

    #[test]
    fn a_reply_stopped_at_the_length_limit_ends_on_a_whole_line() {
        assert_eq!(
            trim_incomplete_tail("Quello che ho qui è:\n- Ampharos ex 12 PKN\n- Lumineon 9 PK"),
            "Quello che ho qui è:\n- Ampharos ex 12 PKN"
        );
        assert_eq!(
            trim_incomplete_tail("The cheapest one is Ampharos. It also has "),
            "The cheapest one is Ampharos."
        );
        assert_eq!(
            trim_incomplete_tail("Cheapest: Ampharos 12 PKN. [[cards: abc123]]"),
            "Cheapest: Ampharos 12 PKN. [[cards: abc123]]"
        );
        assert_eq!(
            trim_incomplete_tail("Cheapest: Ampharos 12 PKN. [[cards: abc123, def4"),
            "Cheapest: Ampharos 12 PKN."
        );
        assert_eq!(
            trim_incomplete_tail("Ampharos ex and Lumineon are"),
            "Ampharos ex and Lumineon are"
        );
        assert_eq!(
            trim_incomplete_tail("Done. [[cards: abc123]]"),
            "Done. [[cards: abc123]]"
        );
        assert_eq!(
            trim_incomplete_tail("Ecco: Ampharos 12 PKN.\n[[ cards: abc123, def456 ]]"),
            "Ecco: Ampharos 12 PKN.\n[[ cards: abc123, def456 ]]"
        );
        // The shape from the fault: an open directive is the one thing the handler cannot use.
        assert_eq!(trim_incomplete_tail("Done. [[cards: abc12"), "Done.");
        assert_eq!(
            trim_incomplete_tail("Done.\n[[cards: abc12"),
            "Done.".to_string()
        );
        assert_eq!(trim_incomplete_tail("[[cards: abc12"), "[[cards: abc12");
    }
}
