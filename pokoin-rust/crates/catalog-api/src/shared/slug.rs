//! Port of `_slug.js` plus the identical `slugify` of
//! `marketplace-expansions.js` / `marketplace-expansion-page.js`.

/// `foldDiacritics(value)` — NFKD then strip U+0300..U+036F combining marks.
pub fn fold_diacritics(value: &str) -> String {
    let folded: String = value
        .nfkd()
        .filter(|ch| !('\u{0300}'..='\u{036f}').contains(ch))
        .collect();
    folded
}

/// `slugPart(value)`.
pub fn slug_part(value: &str) -> String {
    let lowered = fold_diacritics(value).trim().to_lowercase();
    let dashed = dash_re().replace_all(&lowered, "-");
    dashed.trim_matches('-').to_string()
}

/// `slugify(value)` of the expansions/expansion-page handlers: like
/// [`slug_part`] but `&` becomes ` and ` first and the result caps at 140
/// UTF-16 units.
pub fn slugify(value: &str) -> String {
    let lowered = fold_diacritics(value).trim().to_lowercase();
    let with_and = lowered.replace('&', " and ");
    let dashed = dash_re().replace_all(&with_and, "-");
    super::js::slice_utf16(dashed.trim_matches('-'), 140)
}

/// `normalizeLegacyPokemonSlugParts(parts)` — `pok`+`mon` folds to `pokemon`.
pub fn normalize_legacy_pokemon_slug_parts(parts: &[&str]) -> Vec<String> {
    let mut normalized = Vec::with_capacity(parts.len());
    let mut index = 0usize;
    while index < parts.len() {
        if parts[index] == "pok" && parts.get(index + 1) == Some(&"mon") {
            normalized.push("pokemon".to_string());
            index += 2;
        } else {
            normalized.push(parts[index].to_string());
            index += 1;
        }
    }
    normalized
}

/// `slugParts(value)`.
pub fn slug_parts(value: &str) -> Vec<String> {
    let slug = slug_part(value);
    if slug.is_empty() {
        return Vec::new();
    }
    let parts: Vec<&str> = slug.split('-').filter(|part| !part.is_empty()).collect();
    normalize_legacy_pokemon_slug_parts(&parts)
}

use unicode_normalization::UnicodeNormalization;

fn dash_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"[^a-z0-9]+").expect("valid regex"))
}
