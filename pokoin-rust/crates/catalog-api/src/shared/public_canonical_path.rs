//! Port of `_public_canonical_path.js`.

/// `publicCanonicalPath(path, slug)` — prefix a router path with the game
/// slug unless it is already prefixed. Pokémon stays unprefixed (empty
/// slug), and so do already-prefixed paths.
pub fn public_canonical_path(path: &str, slug: &str) -> String {
    let raw = path.trim();
    let prefix = slug.trim_matches('/');
    if raw.is_empty() || prefix.is_empty() {
        return raw.to_string();
    }
    if raw == format!("/{prefix}") || raw.starts_with(&format!("/{prefix}/")) {
        return raw.to_string();
    }
    if raw.starts_with('/') {
        format!("/{prefix}{raw}")
    } else {
        format!("/{prefix}/{raw}")
    }
}
