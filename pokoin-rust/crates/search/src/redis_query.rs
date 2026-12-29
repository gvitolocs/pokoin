/// High-recall Redis Search query. Pokoin ranks the hits afterwards.
pub fn redis_search_query(raw: &str, print_language: &str) -> String {
    let tokens = query_tokens(raw);
    if tokens.is_empty() {
        return String::new();
    }
    let last = tokens.len() - 1;
    let text = tokens
        .iter()
        .enumerate()
        .map(|(index, token)| token_clause(token, tokens.len() > 1 && index == last))
        .collect::<Vec<_>>()
        .join(" ");
    match print_clause(print_language) {
        Some(print) => format!("({text}) {print}"),
        None => text,
    }
}

fn query_tokens(raw: &str) -> Vec<String> {
    let folded: String = raw
        .chars()
        .filter(|ch| *ch != '\'' && *ch != '\u{2019}')
        .collect::<String>()
        .to_lowercase();
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in folded.chars() {
        if ch.is_ascii_alphanumeric() {
            current.push(ch);
        } else if !current.is_empty() {
            push_token(&mut tokens, &current);
            current.clear();
        }
    }
    if !current.is_empty() {
        push_token(&mut tokens, &current);
    }
    tokens.truncate(8);
    tokens
}

fn push_token(tokens: &mut Vec<String>, token: &str) {
    if !tokens.iter().any(|existing| existing == token) {
        tokens.push(token.to_string());
    }
}

fn token_clause(token: &str, is_trailing_in_multi: bool) -> String {
    if token.chars().all(|ch| ch.is_ascii_digit()) {
        return format!(
            "(@card_number:{token} | @name:{token} | @set_name:{token} | @expansion_name:{token})"
        );
    }
    // RediSearch's default MIN_PREFIX=2 yields zero hits for one-character
    // prefix wildcards, so a bare letter matches as a whole token instead:
    // `n` finds `N` and `N's Plan`, not nothing. When it is the trailing token
    // of a multi-token query (`charizard e` while typing `ex`, `charizard v`,
    // `black n`), make it an optional DIALECT 2 boost (`~(...)`) so mid-typing
    // letters never collapse recall to zero while exact matches still rise first.
    if token.len() == 1 {
        let prefix = if is_trailing_in_multi { "~" } else { "" };
        return format!(
            "{prefix}(@name:{token} | @name_compact:{token} | @name_normalized:{token} | @nicknames:{token} | @card_number:{token} | @set_name:{token} | @expansion_name:{token})"
        );
    }
    let mut parts = vec![
        format!("@name:{token}*"),
        format!("@name_compact:{token}*"),
        format!("@name_normalized:{token}*"),
        format!("@nicknames:{token}*"),
        format!("@card_number:{token}*"),
        format!("@set_name:{token}*"),
        format!("@expansion_name:{token}*"),
    ];
    if token.len() >= 6 {
        parts.push(format!("@name:%%{token}%%"));
        parts.push(format!("@name_compact:%%{token}%%"));
    } else if token.len() >= 4 {
        parts.push(format!("@name:%{token}%"));
        parts.push(format!("@name_compact:%{token}%"));
    }
    format!("({})", parts.join(" | "))
}

fn print_clause(value: &str) -> Option<String> {
    let want = value.trim().to_ascii_lowercase();
    if want.is_empty() || want == "all" {
        return None;
    }
    if matches!(
        want.as_str(),
        "japanese" | "ja" | "jp" | "ko" | "korean" | "jpko"
    ) {
        return Some(
            "(@effective_print_bucket:{japanese} | @effective_print_bucket:{korean})".into(),
        );
    }
    if want.len() >= 2
        && want.len() <= 24
        && want
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' || ch == '-')
    {
        return Some(format!("(@effective_print_bucket:{{{want}}})"));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const N_CLAUSE: &str = "(@name:n | @name_compact:n | @name_normalized:n | @nicknames:n | @card_number:n | @set_name:n | @expansion_name:n)";

    #[test]
    fn a_bare_letter_is_an_exact_token_not_a_dropped_one() {
        assert_eq!(redis_search_query("N", "all"), N_CLAUSE);
        assert!(!redis_search_query("n", "all").contains(":n*"));
    }

    #[test]
    fn a_letter_keeps_its_neighbour_word() {
        let query = redis_search_query("n black", "all");
        assert!(query.starts_with(N_CLAUSE), "{query}");
        assert!(query.contains("@name:black*"), "{query}");
        assert!(query.contains("@set_name:black*"), "{query}");
        assert!(query.contains("@name:%black%"), "{query}");
    }

    #[test]
    fn a_trailing_letter_is_an_optional_boost_so_mid_typing_keeps_recall() {
        let charizard_v = redis_search_query("charizard v", "all");
        assert!(charizard_v.contains("@name:charizard*"), "{charizard_v}");
        assert!(charizard_v.contains("@name:%%charizard%%"), "{charizard_v}");
        assert!(
            charizard_v.contains("~(@name:v | @name_compact:v"),
            "{charizard_v}"
        );
        assert!(!charizard_v.contains(":v*"), "{charizard_v}");

        let charizard_e = redis_search_query("charizard e", "all");
        assert!(
            charizard_e.contains("~(@name:e | @name_compact:e"),
            "{charizard_e}"
        );

        let black_n = redis_search_query("black n", "all");
        assert!(black_n.ends_with(&format!("~{N_CLAUSE}")), "{black_n}");
    }

    #[test]
    fn a_bare_digit_keeps_the_numeric_exact_clause() {
        assert_eq!(
            redis_search_query("5", "all"),
            "(@card_number:5 | @name:5 | @set_name:5 | @expansion_name:5)"
        );
    }

    #[test]
    fn print_language_wraps_the_text() {
        let black = token_clause("black", true);
        assert_eq!(
            redis_search_query("n black", "western"),
            format!("({N_CLAUSE} {black}) (@effective_print_bucket:{{western}})")
        );
        assert_eq!(redis_search_query("n", "all"), N_CLAUSE);
    }
}
