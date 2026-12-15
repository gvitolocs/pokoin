use std::sync::LazyLock;

use regex::Regex;

/// Hide a bot token before it reaches a log line.
///
/// Telegram request URLs look like `https://api.telegram.org/bot<id>:<secret>/…`.
/// The exact configured token is replaced first. A second pass covers the same
/// shape when the token value itself was not available to the caller.
pub fn redact(error_text: &str, token: &str) -> String {
    let replaced = if token.is_empty() {
        error_text.to_string()
    } else {
        error_text.replace(token, "<token>")
    };
    token_shape()
        .replace_all(&replaced, "bot<token>")
        .into_owned()
}

fn token_shape() -> &'static Regex {
    static RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"bot\d+:[A-Za-z0-9_-]{30,}").expect("token shape"));
    &RE
}
