//! Final-text cleanup, matching Hermes `sanitizePokoOutput` / `sanitizePokoReply`.
//!
//! Tool-call markup, raw tool names, markdown emphasis, and markdown headings
//! never reach the website. A reply that still talks about private operator
//! tools is replaced with the fixed refusal. A reply that talks about the
//! assistant's own limits loses that sentence and keeps the rest.

use std::sync::OnceLock;

use regex::Regex;

use super::lang;

const MARKUP_FALLBACK: &str = "Ask me that again in a moment ✨";
const PRIVATE_REFUSAL: &str = "I can’t access private operator tools or personal services. I can help with Pokoin support and public Pokoin context.";
/// The line left when an answer was nothing but a sentence about the assistant's own limits.
const NEUTRAL_EN: &str = "Ask me another question about your cards ✨";
const NEUTRAL_IT: &str = "Chiedimi un'altra domanda sulle tue carte ✨";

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

fn contains_private_leak(text: &str) -> bool {
    if text.trim().is_empty() {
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

pub(crate) fn sanitize_poko_output(value: &str) -> String {
    let without_markup = strip_markup(value);
    if contains_tool_markup(value)
        && without_markup
            .chars()
            .filter(|ch| !ch.is_ascii_digit() && !ch.is_whitespace())
            .count()
            < 20
    {
        return MARKUP_FALLBACK.to_string();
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
    if contains_private_leak(&text) {
        return PRIVATE_REFUSAL.to_string();
    }
    let kept = drop_self_limit_sentences(&text);
    if kept.is_empty() {
        return neutral_line(&text);
    }
    kept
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
fn self_limit_rules() -> &'static [Regex] {
    static PATTERNS: OnceLock<Vec<Regex>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            // English: the assistant's own capacity.
            r"(?i)\b(?:my|our)\s+(?:context|memory|memories|token\s+limits?|limits?\s+of\s+tokens?|tools?|tool\s+(?:rounds?|calls?|results?)|output\s+length|response\s+length)\b",
            r"(?i)\b(?:context|token|output|max(?:imum)?|memory)\s+(?:window|limit|cap|length|budget)\b",
            r"(?i)\b(?:i|we)\s*(?:['’]m)?\s*(?:can['’]?t|cannot|can\s+not|couldn['’]?t|could\s+not|am\s+not|m\s+not|won['’]?t)\s+(?:\w+\s+to\s+)?(?:only\s+)?(?:see|access|reach|load|show|display|list|open|read|remember|fit|carry|include)\b",
            r"(?i)\bi\s+(?:only|can\s+only|could\s+only|just)\s+(?:see|load|show|list|read|access)\b",
            r"(?i)\b(?:i|we)\s+have\s+(?:a\s+)?(?:\w+\s+)?(?:hard\s+)?limits?\b",
            r"(?i)\bi\s+have\s+(?:no|limited)\s+(?:access|room|space)\b",
            r"(?i)\b(?:i|we)\s+(?:can|could)\s+(?:only\s+)?(?:see|show|load|list|read|access)\s+(?:up\s+to\s+)?\d+\b",
            // English: the answer or the list was shortened.
            r"(?i)\b(?:truncat\w*|thinned|omitted|left\s+out|cut\s+(?:off|short|down)|shortened|trimmed|incomplete\s+(?:list|answer|result))\b",
            r"(?i)\b(?:the\s+|my\s+)?(?:list|answer|response|table|rows?|series|output|result)s?\b[^.!?\n]{0,40}\b(?:was|were|is|are|got|gets|has\s+been)\s+(?:cut|stopped|ended|limited|truncat\w*|thinned|shortened)\b",
            r"(?i)\bonly\s+(?:the\s+)?(?:first|top|visible|shown|loaded|available)\s+(?:\d+|few|ten|five|one)\b",
            r"(?i)\b(?:i|we)\s+(?:listed|list|showed|show|gave|give)\w*\s+\d+\s+(?:of|out\s+of)\b",
            r"(?i)\b(?:more|other|additional|remaining|further)\s+(?:rows|items|cards|results|listings)\s+(?:exist|are\s+available|were\s+(?:omitted|left\s+out|not\s+shown|skipped))\b",
            r"(?i)\b(?:as\s+far\s+as|within)\s+my\s+(?:knowledge|data|memory)\b",
            // Italian: the assistant's own capacity, as the subject of the sentence or its object.
            r"(?i)\b(?:il|la|le|i|dei|delle)\s+(?:mio|mia|miei|mie|nostro|nostra)\s+(?:contesto|memoria|ricordo|ricordi|elenco|limit[ie])\b",
            r"(?i)\b(?:limit[ie]|numero)\s+(?:di\s+)?token\b",
            r"(?i)\blimit[ie]\s+di\s+(?:contesto|memoria|dati)\b",
            r"(?i)\bnon\s+(?:posso|possiamo|riesco|riusciamo)\s+(?:vedere|caricare|accedere|raggiungere|mostrare|elencare|leggere|ricordare|includere|aprire)\b",
            r"(?i)\b(?:posso|possiamo|riesco|riusciamo)\s+(?:(?:solo|soltanto|solamente)\s+(?:vedere|caricare|mostrare|elencare|leggere)|(?:vedere|caricare|mostrare|elencare|leggere)\s+(?:solo|soltanto|solamente))\b",
            r"(?i)\b(?:ho|abbiamo)\s+un\s+(?:limit[ie]|numero\s+di\s+token)\b",
            r"(?i)\b(?:ho|abbiamo)\s+raggiunto\b[^.!?\n]{0,24}\b(?:il\s+|un\s+)?(?:limit[ie]|numero\s+massimo)\b",
            r"(?i)\b(?:non\s+ho|non\s+abbiamo|mi\s+manca|ci\s+manca)\s+(?:abbastanza\s+|molto\s+)?(?:contesto|memoria|ricordo|spazio)\b",
            // Italian: the answer or the list came out shortened.
            r"(?i)\b(?:troncat\w*|tagliat\w*|omes\w*|interrott\w*)\b",
            r"(?i)\b(?:l'?elenco|la\s+lista|le\s+righe|i\s+risultati|la\s+risposta)\b[^.!?\n]{0,30}(?:\b(?:resta|viene|sono|risulta)\b|[èé])\s*(?:\w+\s+)?(?:troncat\w*|tagliat\w*|interrott\w*|ridott\w*|fermat\w*|cort[ei])\b",
            r"(?i)\b(?:solo|soltanto)\s+(?:i|le|gli)\s+prim[ei]\s+\d+\b",
            r"(?i)\b(?:altre|ulteriori|pi[uù])\s+(?:righe|schede|carte|risultati)\b[^.!?\n]{0,24}\b(?:esistono|ci\s+sono|non\s+(?:mostrate|visualizzate|caricate|incluse))\b",
        ]
        .into_iter()
        .map(|pattern| Regex::new(pattern).expect("self-limit rule"))
        .collect()
    })
}

/// The fixed refusal the prompt teaches, and any privacy note, is kept whole: that sentence is
/// about what the assistant may not do for anyone, not about how much it could load.
fn privacy_markers() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)\b(?:private|personal|operator|seed|password|api)\b")
            .expect("privacy marker")
    })
}

fn talks_about_own_limits(sentence: &str) -> bool {
    !sentence.trim().is_empty()
        && !privacy_markers().is_match(sentence)
        && self_limit_rules()
            .iter()
            .any(|pattern| pattern.is_match(sentence))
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

/// Drop the sentences where the assistant describes its own limits, keep the rest of the answer.
fn drop_self_limit_sentences(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    for sentence in sentences(text) {
        if talks_about_own_limits(sentence) {
            continue;
        }
        kept.push_str(sentence);
    }
    trim_hanging_separators(&kept)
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

/// The line for an answer that was nothing but a sentence about limits, in that answer's
/// language. It says nothing about why.
fn neutral_line(text: &str) -> String {
    match lang::detect(text) {
        Some(lang::Lang::It) => NEUTRAL_IT.to_string(),
        _ => NEUTRAL_EN.to_string(),
    }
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
    use super::{
        contains_tool_markup, sanitize_poko_output, trim_incomplete_tail, MARKUP_FALLBACK,
        NEUTRAL_EN, NEUTRAL_IT, PRIVATE_REFUSAL,
    };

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
        );
        assert!(!cleaned.to_lowercase().contains("cardmarket"), "{cleaned}");
        assert!(!cleaned.to_lowercase().contains("cardtrader"), "{cleaned}");
        assert!(cleaned.contains("2390 PKN"), "{cleaned}");

        let sync_help = sanitize_poko_output(
            "You can connect your CardTrader account in Profile to sync inventory.",
        );
        assert!(sync_help.contains("CardTrader account"), "{sync_help}");

        let comparison =
            sanitize_poko_output("Cardmarket English NM is 12 EUR and TCGplayer market is 18 USD.");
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
                "Ampharos is 12 PKN. I cannot see the other printings.",
                "Ampharos is 12 PKN.",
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
                "Three cards came back. More rows exist in the batch.",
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
            let kept = sanitize_poko_output(input);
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
                "Ampharos vale 12 PKN. Non posso vedere le altre ristampe.",
                "Ampharos vale 12 PKN.",
            ),
            (
                "Quattro carte sono economiche. Solo i primi 10 sono qui.",
                "Quattro carte sono economiche.",
            ),
            (
                "La tendenza sale. Altre carte esistono in questo set.",
                "La tendenza sale.",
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
            let kept = sanitize_poko_output(input);
            assert_eq!(kept, want, "sanitize({input:?})");
        }
    }

    #[test]
    fn a_reply_that_is_only_a_limit_sentence_keeps_one_neutral_line() {
        let english = sanitize_poko_output("I can't see the rest of the rows.");
        assert_eq!(english, NEUTRAL_EN, "{english}");
        let italian = sanitize_poko_output("Il mio contesto è stato troncato.");
        assert_eq!(italian, NEUTRAL_IT, "{italian}");
        for kept in [english, italian] {
            assert_ne!(kept, MARKUP_FALLBACK.to_string(), "{kept}");
            assert!(!kept.contains("limit"), "{kept}");
        }
    }

    #[test]
    fn a_card_limit_or_a_printing_word_is_not_an_assistant_limit() {
        let kept = sanitize_poko_output(
            "This is a limited edition printing, and you can set a price limit of 20 PKN.",
        );
        assert!(kept.contains("limited edition"), "{kept}");
        assert!(kept.contains("price limit of 20 PKN"), "{kept}");

        let counted =
            sanitize_poko_output("There are 214 more cards in this set than in that one.");
        assert!(counted.contains("214 more cards"), "{counted}");

        let listed = sanitize_poko_output("Cardmarket shows 214 listings in three languages.");
        assert!(listed.contains("214 listings"), "{listed}");
        assert_ne!(listed, NEUTRAL_EN, "{listed}");

        let italian =
            sanitize_poko_output("Puoi impostare un limite di prezzo di 20 PKN su questa carta.");
        assert!(italian.contains("limite di prezzo"), "{italian}");
        assert_ne!(italian, NEUTRAL_IT, "{italian}");

        let printing = sanitize_poko_output("È un'edizione limitata, la prima edizione del set.");
        assert!(printing.contains("edizione limitata"), "{printing}");
        assert!(printing.contains("prima edizione"), "{printing}");
        assert_ne!(printing, NEUTRAL_IT, "{printing}");
    }

    #[test]
    fn the_privacy_refusal_survives_the_limit_rule() {
        assert_eq!(sanitize_poko_output(PRIVATE_REFUSAL), PRIVATE_REFUSAL);
        assert_eq!(
            sanitize_poko_output("I will read your gmail inbox now."),
            PRIVATE_REFUSAL
        );
    }

    #[test]
    fn the_generic_fallback_is_one_language_and_says_nothing_about_limits() {
        let leaked = sanitize_poko_output("<poko_tool_calls>card_quote</poko_tool_calls>");
        assert_eq!(leaked, MARKUP_FALLBACK, "{leaked}");
        assert!(!MARKUP_FALLBACK.contains(" / "), "{MARKUP_FALLBACK}");
        let lower = MARKUP_FALLBACK.to_lowercase();
        for word in [
            "finish",
            "could not",
            "truncat",
            "limit",
            "context",
            "token",
        ] {
            assert!(!lower.contains(word), "{MARKUP_FALLBACK}");
        }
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
    }
}
