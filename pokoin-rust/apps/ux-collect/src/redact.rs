//! What a url may say at all.
//!
//! A path and a query are one free-form string from a browser, so a column policy cannot
//! reach them: a seller's uid rides in `?sellerUid=`, a firebase uid sits in a path
//! segment, an invite code in `/join/…`. This module is the other half of `columns.rs` —
//! one set of tables, applied to every event row before it is written and to every
//! earlier export by `scrub`.
//!
//! Everything here is default-deny. A query parameter survives only if its name is in
//! [`QUERY_KEEP`] and its value matches the shape listed for it. A path segment survives
//! only if it is a literal of the route tables or a non-person parameter of a route that
//! matched. A json key survives only if `columns.rs` lists it with a shape. Whatever
//! survives then passes the value rules of [`value`], which is where an account hidden
//! inside a kept value is keyed or destroyed. The name of a redacted parameter is always
//! kept: which filters visitors ask for is the study.

use std::sync::OnceLock;

use serde_json::json;

use crate::columns::{JsonField, JsonShape, Policy};
use crate::keys;
use crate::salt::Salt;

/// What a value becomes when this module keeps none of it.
pub const REDACTED: &str = "redacted";

/// What a path segment becomes when this module cannot say what it is. `:x` keeps the
/// shape of the route — one segment where the card desk expects an id — while writing
/// nothing of the value.
pub const HIDDEN: &str = ":x";

/// A firebase uid is this many url-safe characters, bounded by anything else.
pub const UID_LEN: usize = 28;

/// An alphanumeric run of this many characters that mixes upper case, lower case and
/// digits is a uid or a token, whether or not it is exactly one. A base64 blob with a uid
/// inside it, or a uid with a letter glued to the front, is caught here.
pub const TOKEN_LEN: usize = 20;

/// Percent-decoding is repeated at most this many times before the value is refused.
pub const DECODE_ROUNDS: usize = 5;

/// Free search text is kept, clipped to this many characters.
pub const SEARCH_MAX: usize = 80;

/// The event field holding the request path.
pub const PATH_FIELD: &str = "clientRequestPath";

/// The event field holding the query, whose exemptions are read from that path.
pub const QUERY_FIELD: &str = "clientRequestQuery";

/// The event field naming the edge host the request arrived at, which decides whether the
/// url is ours to describe at all.
pub const HOST_FIELD: &str = "clientRequestHTTPHost";

/// The one path whose `key` is not a secret: the public list or set page it opens.
pub const LIST_KEY_PATH: &str = "/api/marketplace-list";

/// The parameter name of that pair.
pub const LIST_KEY_NAME: &str = "key";

/// The parameter that says what kind of list it is, which is what decides the key.
pub const LIST_KIND_NAME: &str = "kind";

/// `apps/api/src/lists.rs` `KINDS`: which of those kinds name a page of the catalogue.
pub const LIST_CATALOGUE_KINDS: [&str; 5] = ["set", "expansion", "game", "species", "name"];

/// The kinds whose `key` is a person or a shop: an account reference, keyed like every
/// other one, so the same seller is the same `u_…` here as in the tables.
pub const LIST_PERSON_KINDS: [&str; 5] = ["seller", "artist", "user", "shop", "player"];

/// A parameter whose name says a person: the value is keyed, so the account is the same
/// `u_…` here as in the tables. `seller_id`, `user[id]`, `shop`, `memberId`.
pub const ACCOUNT_NEEDLES: [&str; 8] = [
    "seller", "buyer", "user", "owner", "shop", "holder", "account", "member",
];

/// The exact names that were already account references before the needle list, kept so a
/// bare `handle` or `holder_key` is still one.
pub const ACCOUNT_NAMES: [&str; 12] = [
    "user",
    "userid",
    "user_id",
    "seller",
    "buyer",
    "owner",
    "username",
    "sellerusername",
    "buyername",
    "handle",
    "holder",
    "holder_key",
];

/// A path segment after one of which the url names somebody. The route tables decide the
/// shape of every url, and these markers say who, so nothing below one of them is written
/// as a route word: the first segment is the account and the rest is its data.
pub const PERSON_MARKERS: [&str; 9] = [
    "users", "u", "messages", "join", "location", "seller", "sellers", "shop", "profile",
];

/// The hosts whose urls this archive describes in full. A request that came at another
/// name — a scanner probing an arbitrary `Host:` header, a mirror, a lookalike domain — is
/// not a page of ours, so its path is cut to one segment and its query is destroyed.
pub const POKOIN_HOSTS: [&str; 5] = [
    "pokoin.com",
    "www.pokoin.com",
    "api.pokoin.com",
    "cdn.pokoin.com",
    "dashboard.pokoin.com",
];

/// The class a kept query parameter must match. This module lists which names are kept;
/// this decides what a listed name is allowed to hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// `^[0-9]{1,12}$`: `cardId`, `limit`, `offset`, `slices`.
    Num,
    /// `^[0-9]{1,13}$`: `_`, the cache-buster a browser writes as milliseconds since 1970.
    Stamp,
    /// A small number, or one of the words a switch is written with (`true`, `off`):
    /// `nativeOnly`, `fresh`, `progressive`.
    Flag,
    /// `^[0-9]+(,[0-9]+)*$` after decoding: `ids`, `cart`, `recent`, `card_id`.
    NumList,
    /// `^[a-z0-9_-]{1,32}$`: `game`, `kind`, `sort`, `lang`, `format`, `condition`.
    Word,
    /// `^[a-z0-9.-]{1,40}$`: `dict`, `v`.
    Version,
    /// `^[A-Z]{3}$`: `currency`.
    Currency,
    /// `^[a-z0-9-]{1,200}$`: `slug`, `artistSlug`.
    Catalog,
    /// `^[a-z]{2,12}:[a-z0-9-]{1,120}$` or a small number: `id`.
    CatalogId,
    /// Free text a visitor typed, clipped: `q`, `query`, `search`.
    Search,
    /// The list page of `LIST_KEY_PATH`, whose fate the same query's `kind` decides.
    Key,
}

/// Every query parameter the archive keeps, with the class it must match. A name that is
/// not here is written `name=redacted`: the name is the study's, the value is not. Names
/// are matched case-insensitively, so they are written lowercase here.
pub const QUERY_KEEP: &[(&str, Shape)] = &[
    ("cardid", Shape::Num),
    ("blueprintid", Shape::Num),
    ("limit", Shape::Num),
    ("offset", Shape::Num),
    ("page", Shape::Num),
    ("slices", Shape::Num),
    ("stacksize", Shape::Num),
    ("_", Shape::Stamp),
    ("nativeonly", Shape::Flag),
    ("fresh", Shape::Flag),
    ("progressive", Shape::Flag),
    ("hydrate", Shape::Flag),
    ("includefacets", Shape::Flag),
    ("summaries", Shape::Flag),
    ("tiles", Shape::Flag),
    ("warmup", Shape::Flag),
    ("card_id", Shape::NumList),
    ("ids", Shape::NumList),
    ("cardids", Shape::NumList),
    ("cart", Shape::NumList),
    ("recent", Shape::NumList),
    ("lang", Shape::Word),
    ("language", Shape::Word),
    ("search_language", Shape::Word),
    ("print_language", Shape::Word),
    ("format", Shape::Word),
    ("game", Shape::Word),
    ("kind", Shape::Word),
    ("producttype", Shape::Word),
    ("action", Shape::Word),
    ("tab", Shape::Word),
    ("sort", Shape::Word),
    ("condition", Shape::Word),
    ("dict", Shape::Version),
    ("v", Shape::Version),
    ("currency", Shape::Currency),
    ("slug", Shape::Catalog),
    ("artistslug", Shape::Catalog),
    ("id", Shape::CatalogId),
    ("q", Shape::Search),
    ("query", Shape::Search),
    ("search", Shape::Search),
    ("key", Shape::Key),
];

/// `market/src/game.js` `GAMES`: the basename a game site is served under. A url may begin
/// with one of these in front of any route below.
pub const GAME_SLUGS: [&str; 53] = [
    "one-piece",
    "riftbound",
    "magic",
    "yugioh",
    "lorcana",
    "flesh-and-blood",
    "digimon",
    "dragon-ball-super",
    "vanguard",
    "star-wars",
    "star-wars-destiny",
    "union-arena",
    "gundam",
    "sorcery",
    "palworld",
    "cyberpunk",
    "final-fantasy",
    "force-of-will",
    "my-little-pony",
    "the-spoils",
    "weiss-schwarz",
    "world-of-warcraft",
    "dragon-born",
    "battle-spirits-saga",
    "shadowverse-evolve",
    "grand-archive",
    "universus",
    "buddyfight",
    "wixoss",
    "hololive",
    "elestrals",
    "metazoo",
    "alpha-clash",
    "rush-of-ikorr",
    "cookierun",
    "godzilla",
    "dragon-ball-z",
    "naruto",
    "kryptik",
    "akora",
    "lightseekers",
    "bakugan",
    "age-of-sigmar-champions",
    "gate-ruler",
    "argent-saga",
    "metax",
    "caster-chronicles",
    "exodus",
    "transformers",
    "munchkin",
    "hellbreak",
    "chrono-clash",
    "zombie-world-order",
];

/// The routes, as the two tables write them: `solid/src/routes/*.js` for the pages,
/// `pokoin-rust/apps/api/src/main.rs` and the crate routers for the api, and
/// `market/src/punchouts.js` for the news articles. A `:name` is a parameter; its class
/// comes from [`PARAM_CLASSES`], and a parameter nobody classified is written `:x`.
///
/// A trailing `?` means the parameter is optional, exactly as the SPA router writes it.
pub const ROUTE_PATTERNS: &[&str] = &[
    // ---- the site ------------------------------------------------------------
    "/about",
    "/admin",
    "/ambassador",
    "/ambassadorprogram",
    "/artwork",
    "/associate",
    "/auth",
    "/bought",
    "/buy",
    "/buysell",
    "/cardgts",
    "/cardscan",
    "/careers",
    "/cart",
    "/checkout",
    "/collection",
    "/connect/cardrails",
    "/contact",
    "/dashboard",
    "/dashboard/scan",
    "/dash-preview",
    "/docs",
    "/earn",
    "/email-preferences",
    "/espurr",
    "/exchange",
    "/extension",
    "/extension.zip",
    "/extension/auth-bridge",
    "/extension/privacy",
    "/favorites",
    "/flex",
    "/forum",
    "/health",
    "/healthz",
    "/invite",
    "/inventory",
    "/inventory/scan",
    "/inventory/sync-review",
    "/jumbos",
    "/livez",
    "/login",
    "/marketplace",
    "/marketplace/admin",
    "/marketplace/admin/edit",
    "/competitive",
    "/marketplace/competitive",
    "/marketplace/explore",
    "/marketplace/sets",
    "/marketplace/signal",
    "/marketplace/watchlist",
    "/messages",
    "/metrics",
    "/mypokoin",
    "/mypokoin/1dr",
    "/mypokoin/collection",
    "/mypokoin/import",
    "/mypokoin/picked",
    "/mypokoin/pricer",
    "/mypokoin/settings",
    "/mypokoin/spreadsheet",
    "/mypokoin/zero",
    "/nft",
    "/news",
    "/ocr",
    "/ocr/artists",
    "/oauth2callback",
    "/orders",
    "/poko",
    "/poko/archive",
    "/privacy",
    "/product",
    "/profile",
    "/protection",
    "/readyz",
    "/sales",
    "/sanitize",
    "/scan",
    "/scancard",
    "/search",
    "/shipping",
    "/sitemap",
    "/stock",
    "/swap",
    "/tests",
    "/wallet",
    "/whitepaper",
    "/forum/category/:categoryId",
    "/forum/topic/:topicId",
    "/join/:code",
    "/messages/:username",
    "/mypokoin/location/:location",
    "/news/:slug",
    "/news/:year/:slug",
    "/product/:kind",
    "/marketplace/eras/:catalog?",
    "/marketplace/sets/:catalog",
    "/marketplace/portfolio/:listingId?",
    "/marketplace/:lang/artists/:catalog?",
    "/marketplace/:lang/cards/:cardId",
    "/marketplace/:lang/cards/:cardId/:catalog",
    "/marketplace/:lang/cards/:cardId/:catalog/versions",
    "/marketplace/:lang/guides/:catalog?",
    "/marketplace/:lang/languages/:catalog?",
    "/marketplace/:lang/pokemon/:catalog?",
    "/marketplace/:lang/rarities/:catalog?",
    "/marketplace/:lang/users/:username",
    "/competitive/cards/:cardId?",
    "/competitive/decklists/:decklistId",
    "/competitive/decks/:deckId?",
    "/competitive/players/:playerId?",
    "/competitive/tournaments/:id?",
    "/marketplace/competitive/cards/:cardId?",
    "/marketplace/competitive/decklists/:decklistId",
    "/marketplace/competitive/decks/:deckId?",
    "/marketplace/competitive/players/:playerId?",
    "/marketplace/competitive/tournaments/:id?",
    // ---- the api -------------------------------------------------------------
    "/api/account-addresses",
    "/api/cache-google-profile-picture",
    "/api/c1-dictionary",
    "/api/cardmarket-matches",
    "/api/cardmarket-redirect",
    "/api/cardrails/connector",
    "/api/cardtrader-assets",
    "/api/cardtrader-blueprint-listings",
    "/api/cardtrader-clean-listings",
    "/api/cardtrader-connect",
    "/api/cardtrader-daily-listings-refresh",
    "/api/cardtrader-deal-scan",
    "/api/cardtrader-disconnect",
    "/api/cardtrader-game-ingest",
    "/api/cardtrader-import-dry-run",
    "/api/cardtrader-live-listings",
    "/api/cardtrader-redirect",
    "/api/cardtrader-status",
    "/api/cardtrader-sync",
    "/api/cardtrader-webhook/:uid",
    "/api/cardtrader-zero",
    "/api/cardtrader-zero-pick",
    "/api/cardtrader-zero-picked",
    "/api/cardtrader-zero-pt-sort",
    "/api/cardtrader-zero-sort",
    "/api/cardrails-membership",
    "/api/client-country",
    "/api/client-error",
    "/api/create-order-checkout-session",
    "/api/create-pkn-checkout-session",
    "/api/crypto-pkn-purchase/:action",
    "/api/crypto-pkn-sale/:action",
    "/api/deck-card-version-lookup",
    "/api/dictionary",
    "/api/earn-pkn",
    "/api/extension-card-search",
    "/api/extension-download",
    "/api/flutter-debug-logs",
    "/api/limitless-expansion-blueprints",
    "/api/marketplace-artist-cards",
    "/api/marketplace-artist-suggestions",
    "/api/marketplace-blueprint-price",
    "/api/marketplace-card-cheapest-price",
    "/api/marketplace-card-last-median",
    "/api/marketplace-card-page",
    "/api/marketplace-card-price-history",
    "/api/marketplace-card-sales",
    "/api/marketplace-card-seo",
    "/api/marketplace-card-shortlink",
    "/api/marketplace-card-tiles",
    "/api/marketplace-card-url",
    "/api/marketplace-card-versions",
    "/api/marketplace-cards",
    "/api/marketplace-cart",
    "/api/marketplace-cart-sync",
    "/api/marketplace-checkout-quote",
    "/api/marketplace-competitive",
    "/api/marketplace-daily-medians",
    "/api/marketplace-debug-artists",
    "/api/marketplace-debug-events",
    "/api/marketplace-event",
    "/api/marketplace-expansions",
    "/api/marketplace-home",
    "/api/marketplace-home/best-sellers",
    "/api/marketplace-home/new-cards",
    "/api/marketplace-home/spotlight",
    "/api/marketplace-hot-blueprints",
    "/api/marketplace-image-log",
    "/api/marketplace-list",
    "/api/marketplace-listings",
    "/api/marketplace-listings-csv",
    "/api/marketplace-live",
    "/api/marketplace-native-sales",
    "/api/marketplace-orders",
    "/api/marketplace-price-check",
    "/api/marketplace-pricing-groups",
    "/api/marketplace-pricing-groups/apply",
    "/api/marketplace-pricing-strategies",
    "/api/marketplace-recents",
    "/api/marketplace-recommendations",
    "/api/marketplace-related",
    "/api/marketplace-rails",
    "/api/marketplace-search-candidates",
    "/api/marketplace-search-page",
    "/api/marketplace-seller-settings",
    "/api/marketplace-seller-shop",
    "/api/marketplace-shipping-options",
    "/api/marketplace-suggest",
    "/api/marketplace-tcgplayer-history",
    "/api/marketplace-version-set",
    "/api/marketplace-watchlist",
    "/api/money-request",
    "/api/news-event",
    "/api/news-stats",
    "/api/ops/pokoin-overview",
    "/api/poko-market",
    "/api/poko/news",
    "/api/powertools-connect",
    "/api/remove-profile-picture",
    "/api/request-pkn-withdraw",
    "/api/scan-batch",
    "/api/scan-pair",
    "/api/scan-phone",
    "/api/scan-session",
    "/api/scan-stream",
    "/api/scan/catalogs",
    "/api/scan/health",
    "/api/scan/identify",
    "/api/scan/identify-album",
    "/api/scan/print",
    "/api/searchbar-cancel",
    "/api/searchbar-cards",
    "/api/searchbar-token-predict",
    "/api/searchbar-trending",
    "/api/seller-api-grants",
    "/api/seller-api/v1",
    "/api/social-autopost",
    "/api/social-autopost/hot-card",
    "/api/social-post-agent",
    "/api/stripe-connect-onboard",
    "/api/stripe-webhook",
    "/api/tcgplayer-redirect",
    "/api/top-up-account-balance",
    "/api/transfer-account-balance",
    "/api/unlock-silver",
    "/api/upload-profile-picture",
    "/api/user-photos/:kind/:uid/:file",
    "/api/wallet-link",
    "/api/wpkn-exchange/:action",
    "/api/wpkn-pkn-quote",
];

/// A parameter of a route pattern, and what its position holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Param {
    /// Digits: a numeric id, a year.
    Num,
    /// An id of any ordinary shape, kept after the value rules.
    Id,
    /// A language code: `en`, `zh-hant`.
    Lang,
    /// A news or file slug.
    Slug,
    /// A catalogue slug: a card, set, species, artist, era or rarity page.
    Catalog,
    /// A lowercase word: a photo kind, an exchange action.
    Word,
    /// Somebody: a uid, a shop handle, a listing id. Keyed, as the tables key it.
    Keyed,
    /// A value that says something no report asks for: an invite code, a location.
    Opaque,
}

/// The class of each `:name` used by [`ROUTE_PATTERNS`]. A name missing here is
/// [`Param::Opaque`] too — the list is written out so the reader sees that an invite code
/// and a location are deliberately hidden, not merely unclassified.
pub const PARAM_CLASSES: &[(&str, Param)] = &[
    ("lang", Param::Lang),
    ("slug", Param::Slug),
    ("catalog", Param::Catalog),
    ("file", Param::Slug),
    ("cardId", Param::Id),
    ("deckId", Param::Id),
    ("decklistId", Param::Id),
    ("id", Param::Id),
    ("categoryId", Param::Num),
    ("topicId", Param::Num),
    ("year", Param::Num),
    ("kind", Param::Word),
    ("action", Param::Word),
    ("listingId", Param::Keyed),
    ("uid", Param::Keyed),
    ("username", Param::Keyed),
    ("playerId", Param::Keyed),
    // An invite code is bearer-ish and a city name says who someone is: neither is asked
    // for by any report, so neither leaves the archive in any form.
    ("code", Param::Opaque),
    ("location", Param::Opaque),
];

fn param_of(name: &str) -> Param {
    PARAM_CLASSES
        .iter()
        .find(|(listed, _)| *listed == name)
        .map(|(_, param)| *param)
        .unwrap_or(Param::Opaque)
}

#[derive(Clone, Debug)]
enum Part {
    Lit(String),
    Any(Param),
    Opt(Param),
}

#[derive(Clone, Debug)]
struct Route {
    parts: Vec<Part>,
}

struct Routes {
    routes: Vec<Route>,
    literals: Vec<String>,
}

static ROUTES: OnceLock<Routes> = OnceLock::new();

fn routes() -> &'static Routes {
    ROUTES.get_or_init(|| {
        let parsed = ROUTE_PATTERNS
            .iter()
            .map(|pattern| Route {
                parts: pattern
                    .split('/')
                    .skip(1)
                    .map(|segment| match segment.strip_prefix(':') {
                        Some(name) => {
                            let optional = name.ends_with('?');
                            let param = param_of(name.trim_end_matches('?'));
                            if optional {
                                Part::Opt(param)
                            } else {
                                Part::Any(param)
                            }
                        }
                        None => Part::Lit(segment.to_string()),
                    })
                    .collect(),
            })
            .collect::<Vec<_>>();
        let mut literals = parsed
            .iter()
            .flat_map(|route| route.parts.iter())
            .filter_map(|part| match part {
                Part::Lit(text) => Some(text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        literals.sort_unstable();
        literals.dedup();
        Routes {
            routes: parsed,
            literals,
        }
    })
}

/// What the value rules make of one already-decoded string.
enum Fate {
    /// Written as it came, byte for byte.
    Kept,
    /// Rewritten by the rules: a uid inside it became its key.
    Rewritten(String),
    /// The whole value goes.
    Hidden,
}

/// `NN`, `%zz` and a truncated escape are errors, not data.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'%' => {
                let hex = text.get(at + 1..at + 3)?;
                let byte = u8::from_str_radix(hex, 16).ok()?;
                out.push(byte);
                at += 3;
            }
            other => {
                out.push(other);
                at += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

enum Decoded {
    Settled(String),
    Unparsable,
}

/// Percent-decoding repeated until the text stops changing. A client that escaped a url
/// twice or three times hides an `@` behind `%2540`, and a rule that decodes once sees
/// neither. Text still changing after [`DECODE_ROUNDS`] is not a value anyone typed.
fn decode_fully(raw: &str) -> Decoded {
    let mut text = raw.to_string();
    for _ in 0..DECODE_ROUNDS {
        match percent_decode(&text) {
            Some(next) if next != text => text = next,
            Some(_) => return Decoded::Settled(text),
            None => return Decoded::Unparsable,
        }
    }
    Decoded::Unparsable
}

/// The rules that hold on every string this module keeps, written by the browser or by
/// the database. An `@` at any encoding depth destroys the value; an exact 28-character
/// run becomes the account key of that run; a run of 20 or more that mixes upper case,
/// lower case and digits — a uid inside base64, a uid with a prefix, a token — destroys
/// the value rather than being trusted to be nothing.
fn value(salt: &Salt, decoded: &str) -> Fate {
    if decoded.contains('@') {
        return Fate::Hidden;
    }
    let bytes = decoded.as_bytes();
    let mut out = String::with_capacity(decoded.len());
    let mut at = 0;
    let mut touched = false;
    while at < bytes.len() {
        let start = at;
        if bytes[at].is_ascii_alphanumeric() {
            while at < bytes.len() && bytes[at].is_ascii_alphanumeric() {
                at += 1;
            }
            let run = &decoded[start..at];
            if run.len() == UID_LEN {
                out.push_str(&keys::user_key(salt, run));
                touched = true;
            } else if run.len() >= TOKEN_LEN && looks_like_token(run) {
                return Fate::Hidden;
            } else {
                out.push_str(run);
            }
        } else {
            while at < bytes.len() && !bytes[at].is_ascii_alphanumeric() {
                at += 1;
            }
            out.push_str(&decoded[start..at]);
        }
    }
    if touched {
        Fate::Rewritten(out)
    } else {
        Fate::Kept
    }
}

fn looks_like_token(run: &str) -> bool {
    let (mut upper, mut lower, mut digit) = (false, false, false);
    for byte in run.bytes() {
        upper |= byte.is_ascii_uppercase();
        lower |= byte.is_ascii_lowercase();
        digit |= byte.is_ascii_digit();
    }
    upper && lower && digit
}

/// The raw spelling when no rule fired, the rewritten text if one did, `redacted` when a
/// rule destroyed it.
fn render(salt: &Salt, raw: &str, decoded: &str) -> String {
    match value(salt, decoded) {
        Fate::Kept => raw.to_string(),
        Fate::Rewritten(text) => text,
        Fate::Hidden => REDACTED.to_string(),
    }
}

fn shaped(text: &str, max: usize, allow: impl Fn(u8) -> bool) -> bool {
    !text.is_empty() && text.len() <= max && text.bytes().all(allow)
}

fn is_int(text: &str) -> bool {
    shaped(text, 12, |byte| byte.is_ascii_digit())
}

fn is_bool_word(text: &str) -> bool {
    ["true", "false", "on", "off", "yes", "no", "0", "1"]
        .iter()
        .any(|word| text.eq_ignore_ascii_case(word))
}

fn is_word(text: &str) -> bool {
    shaped(text, 32, |byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
    })
}

fn is_slug(text: &str) -> bool {
    shaped(text, 128, |byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
    })
}

/// `^[a-z0-9-]{1,200}$`: a card, set, species, artist or product page.
fn is_catalog_slug(text: &str) -> bool {
    shaped(text, 200, |byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
    })
}

/// `^[a-z0-9.-]{1,40}$`: a dictionary or build version.
fn is_version(text: &str) -> bool {
    shaped(text, 40, |byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'-')
    })
}

fn is_currency(text: &str) -> bool {
    text.len() == 3 && text.bytes().all(|byte| byte.is_ascii_uppercase())
}

/// `^[a-z]{2,12}:[a-z0-9-]{1,120}$` or a small number.
fn is_catalog_id(text: &str) -> bool {
    if is_int(text) {
        return true;
    }
    let Some((head, tail)) = text.split_once(':') else {
        return false;
    };
    (2..=12).contains(&head.len())
        && head.bytes().all(|byte| byte.is_ascii_lowercase())
        && shaped(tail, 120, |byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
        })
}

/// `^[A-Za-z0-9:._-]{1,120}$`: the key of a public list page.
fn is_list_key(text: &str) -> bool {
    shaped(text, 120, |byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b':' | b'.' | b'_' | b'-')
    })
}

fn is_id(text: &str) -> bool {
    shaped(text, 40, |byte| {
        byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
    })
}

fn is_lang(text: &str) -> bool {
    let Some((head, tail)) = text.split_once('-') else {
        return shaped(text, 3, |byte| byte.is_ascii_alphabetic());
    };
    shaped(head, 3, |byte| byte.is_ascii_alphabetic())
        && shaped(tail, 4, |byte| byte.is_ascii_alphanumeric())
}

/// `^[0-9]+((,|%2C|%2c)[0-9]+)*$`: a list of numeric ids, which are cards and not people,
/// however long the list gets. Checked on the decoded value, so a client that escaped the
/// comma is the same list.
fn is_numeric_id_list(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut at = 0;
    loop {
        let start = at;
        while at < bytes.len() && bytes[at].is_ascii_digit() {
            at += 1;
        }
        if at == start {
            return false;
        }
        if at == bytes.len() {
            return true;
        }
        let rest = &text[at..];
        let separator = if rest.starts_with(',') {
            1
        } else if rest.starts_with("%2C") || rest.starts_with("%2c") {
            3
        } else {
            return false;
        };
        at += separator;
    }
}

fn shape_allows(shape: Shape, decoded: &str) -> bool {
    match shape {
        Shape::Num => is_int(decoded),
        Shape::Stamp => shaped(decoded, 13, |byte| byte.is_ascii_digit()),
        Shape::Flag => is_int(decoded) || is_bool_word(decoded),
        Shape::NumList => is_numeric_id_list(decoded),
        Shape::Word => is_word(decoded),
        Shape::Version => is_version(decoded),
        Shape::Currency => is_currency(decoded),
        Shape::Catalog => is_catalog_slug(decoded),
        Shape::CatalogId => is_catalog_id(decoded),
        // Search text is anything, which is why it is clipped and read by the value rules
        // rather than by a shape, and a list key is decided by its kind.
        Shape::Search | Shape::Key => true,
    }
}

fn clip(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// What a visitor typed, decoded and clipped; a control character is a space.
fn search_text(salt: &Salt, decoded: &str) -> String {
    let clipped = clip(decoded, SEARCH_MAX);
    let written = match value(salt, &clipped) {
        Fate::Kept => clipped,
        Fate::Rewritten(text) => text,
        Fate::Hidden => return REDACTED.to_string(),
    };
    written
        .chars()
        .map(|letter| if letter.is_control() { ' ' } else { letter })
        .collect()
}

/// Search text as one query value: the four characters that would split or end a query
/// are written escaped again.
fn search_value(salt: &Salt, decoded: &str) -> String {
    let written = search_text(salt, decoded);
    let mut out = String::with_capacity(written.len());
    for letter in written.chars() {
        match letter {
            '&' => out.push_str("%26"),
            ';' => out.push_str("%3B"),
            '=' => out.push_str("%3D"),
            '#' => out.push_str("%23"),
            other => out.push(other),
        }
    }
    out
}

/// A parameter named one of these holds an account: its value is keyed, so the person is
/// the same `u_…` here as in the tables.
pub fn is_account_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.ends_with("uid")
        || ACCOUNT_NAMES.contains(&lower.as_str())
        || ACCOUNT_NEEDLES.iter().any(|needle| lower.contains(*needle))
}

/// The `key` of the list page, decided by the `kind` of the same query: a catalogue kind
/// names a page and is kept, a shop or artist kind names a person and is keyed, and a kind
/// that is in neither list says nothing about what the value is, so nothing is kept.
fn list_key(salt: &Salt, route: &str, kind: Option<&str>, raw: &str, decoded: &str) -> String {
    if !route.eq_ignore_ascii_case(LIST_KEY_PATH) {
        return REDACTED.to_string();
    }
    let person = |name: &str| {
        LIST_PERSON_KINDS
            .iter()
            .any(|kind| kind.eq_ignore_ascii_case(name))
    };
    let catalogue = |name: &str| {
        LIST_CATALOGUE_KINDS
            .iter()
            .any(|kind| kind.eq_ignore_ascii_case(name))
    };
    match kind {
        Some(kind) if person(kind) => keys::user_key(salt, decoded),
        Some(kind) if catalogue(kind) && (is_list_key(decoded) || is_numeric_id_list(decoded)) => {
            render(salt, raw, decoded)
        }
        _ => REDACTED.to_string(),
    }
}

/// One query parameter as it arrived and as it reads: the browser's own spelling of the
/// name and value is kept for the output, so a parameter this module leaves alone is
/// written exactly as it came.
struct Pair<'a> {
    name_raw: &'a str,
    name: String,
    value: Option<(&'a str, String)>,
}

/// A query whose request path is known, so the list-page exemption can be read from it. A
/// query this cannot decode is `redacted` whole: an unparsable url is never written as it
/// came. A `;` separates parameters exactly as `&` does, and the rebuilt query uses `&`.
pub fn query_at(salt: &Salt, route: &str, raw: &str) -> String {
    // Cloudflare writes the query with its `?`, so the first name is `?kind` unless that
    // mark is set aside: it is not part of any name, and it is written back as it came.
    let (mark, raw) = match raw.strip_prefix('?') {
        Some(rest) => ("?", rest),
        None => ("", raw),
    };
    let mut pairs: Vec<Pair> = Vec::new();
    for part in raw.split(['&', ';']) {
        let (name_raw, value_raw) = match part.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (part, None),
        };
        let name = match decode_fully(name_raw) {
            Decoded::Settled(text) => text,
            Decoded::Unparsable => return REDACTED.to_string(),
        };
        let value = match value_raw {
            None => None,
            Some(value_raw) => match decode_fully(value_raw) {
                Decoded::Settled(text) => Some((value_raw, text)),
                Decoded::Unparsable => return REDACTED.to_string(),
            },
        };
        pairs.push(Pair {
            name_raw,
            name,
            value,
        });
    }
    let kind = pairs
        .iter()
        .find(|pair| pair.name.eq_ignore_ascii_case(LIST_KIND_NAME))
        .and_then(|pair| pair.value.as_ref())
        .map(|(_, text)| text.clone());
    let mut parts = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let Pair {
            name_raw,
            name,
            value,
        } = pair;
        let Some((value_raw, decoded)) = value else {
            parts.push(name_raw.to_string());
            continue;
        };
        if decoded.is_empty() {
            parts.push(format!("{name_raw}={value_raw}"));
            continue;
        }
        if is_account_name(&name) {
            parts.push(format!("{name_raw}={}", keys::user_key(salt, &decoded)));
            continue;
        }
        let Some((_, shape)) = QUERY_KEEP
            .iter()
            .find(|(listed, _)| listed.eq_ignore_ascii_case(&name))
        else {
            parts.push(format!("{name_raw}={REDACTED}"));
            continue;
        };
        let text = match shape {
            Shape::Key => list_key(salt, route, kind.as_deref(), value_raw, &decoded),
            Shape::Search => search_value(salt, &decoded),
            shape if shape_allows(*shape, &decoded) => render(salt, value_raw, &decoded),
            _ => REDACTED.to_string(),
        };
        parts.push(format!("{name_raw}={text}"));
    }
    format!("{mark}{}", parts.join("&"))
}

/// A query on its own: nothing here can be a public list key, because no path says so.
pub fn query(salt: &Salt, raw: &str) -> String {
    query_at(salt, "", raw)
}

impl Param {
    fn write(self, salt: &Salt, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        match self {
            Param::Num if is_int(text) => text.to_string(),
            Param::Lang if is_lang(text) => text.to_string(),
            Param::Id if is_id(text) => render(salt, text, text),
            Param::Slug if is_slug(text) => render(salt, text, text),
            Param::Catalog if is_catalog_slug(text) => render(salt, text, text),
            Param::Word if is_word(text) => render(salt, text, text),
            Param::Keyed => keys::user_key(salt, text),
            _ => HIDDEN.to_string(),
        }
    }
}

impl Part {
    fn accepts(&self, text: &str) -> bool {
        match self {
            Part::Lit(lit) => lit.eq_ignore_ascii_case(text),
            _ => true,
        }
    }
}

fn matches(route: &Route, segments: &[String]) -> bool {
    let longest = route.parts.len();
    let shortest = if matches!(route.parts.last(), Some(Part::Opt(_))) {
        longest.saturating_sub(1)
    } else {
        longest
    };
    segments.len() >= shortest
        && segments.len() <= longest
        && route
            .parts
            .iter()
            .zip(segments)
            .all(|(part, text)| part.accepts(text))
}

/// One path: only what the route tables say is not a person survives, and the value rules
/// run on every segment of what is left. A path this cannot decode is `redacted` whole.
pub fn path(salt: &Salt, raw: &str) -> String {
    let mut segments: Vec<String> = Vec::new();
    for segment in raw.split('/').skip(1) {
        match decode_fully(segment) {
            Decoded::Settled(text) => segments.push(text),
            Decoded::Unparsable => return REDACTED.to_string(),
        }
    }
    if segments.is_empty() {
        return String::new();
    }
    let table = routes();
    // A game basename is part of the url, not of the route: the same shop is
    // `/marketplace/it/users/x` on the apex and `/one-piece/marketplace/it/users/x`.
    let prefixed = segments
        .first()
        .is_some_and(|first| GAME_SLUGS.contains(&first.as_str()));
    let rest = if prefixed {
        &segments[1..]
    } else {
        &segments[..]
    };
    let route = table.routes.iter().find(|route| matches(route, rest));
    let marker = rest.iter().position(|segment| {
        PERSON_MARKERS
            .iter()
            .any(|name| name.eq_ignore_ascii_case(segment))
    });
    let mut out: Vec<String> = Vec::with_capacity(segments.len());
    if prefixed {
        out.push(segments[0].clone());
    }
    for (index, segment) in rest.iter().enumerate() {
        if segment.is_empty() {
            out.push(String::new());
            continue;
        }
        let part = route.and_then(|route| route.parts.get(index));
        let below = marker.filter(|at| index > *at);
        let written = match part {
            // The marker word itself is one of the nine known ones: it says the url names
            // a person, which is a fact about the route and not about anybody.
            _ if marker == Some(index) => segment.clone(),
            Some(Part::Lit(_)) if below.is_none() => segment.clone(),
            Some(Part::Any(param)) | Some(Part::Opt(param)) if below.is_none() => {
                param.write(salt, segment)
            }
            // Below a person marker the url has named somebody: the next segment is the
            // account and whatever follows it is that person's data.
            _ if below.is_some_and(|at| index == at + 1) => match part {
                Some(Part::Any(param)) | Some(Part::Opt(param)) => param.write(salt, segment),
                _ => keys::user_key(salt, segment),
            },
            _ if table
                .literals
                .iter()
                .any(|lit| lit.eq_ignore_ascii_case(segment)) =>
            {
                segment.clone()
            }
            _ => HIDDEN.to_string(),
        };
        out.push(written);
    }
    format!("/{}", out.join("/"))
}

/// What the route table says of a decoded path: whether a route matched and whether the
/// url names a person, either by a keyed slot of that route or by a person marker.
fn table_hit(segments: &[String]) -> (bool, bool) {
    let prefixed = segments
        .first()
        .is_some_and(|first| GAME_SLUGS.contains(&first.as_str()));
    let rest = if prefixed { &segments[1..] } else { segments };
    let route = routes().routes.iter().find(|route| matches(route, rest));
    let keyed = route.is_some_and(|route| {
        route
            .parts
            .iter()
            .any(|part| matches!(part, Part::Any(Param::Keyed) | Part::Opt(Param::Keyed)))
    });
    let marker = rest.iter().any(|segment| {
        PERSON_MARKERS
            .iter()
            .any(|name| name.eq_ignore_ascii_case(segment))
    });
    (route.is_some(), keyed || marker)
}

fn decode_segments(raw: &str) -> Option<Vec<String>> {
    let mut segments = Vec::new();
    for segment in raw.split('/').skip(1) {
        match decode_fully(segment) {
            Decoded::Settled(text) => segments.push(text),
            Decoded::Unparsable => return None,
        }
    }
    Some(segments)
}

/// What an api path that no route names becomes: scanner noise has no shape worth keeping.
pub const OTHER: &str = "/:other";

/// A path at `api.pokoin.com`: a plain `/api/<name>` of at most two more words is kept,
/// whatever route table knows it, with the value rules on every segment; a path that names
/// a person per the route table is written by it; anything else is scanner noise.
pub fn api_path(salt: &Salt, raw: &str) -> String {
    let Some(segments) = decode_segments(raw) else {
        return REDACTED.to_string();
    };
    if matches!(
        segments.iter().map(String::as_str).collect::<Vec<_>>()[..],
        [""] | ["healthz"] | ["robots.txt"]
    ) {
        return raw.to_string();
    }
    if table_hit(&segments).1 {
        return path(salt, raw);
    }
    let word = |segment: &String| {
        !segment.is_empty()
            && segment
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    };
    if segments.first().map(String::as_str) != Some("api")
        || segments.len() < 2
        || segments.len() > 4
        || !segments.iter().all(word)
    {
        return OTHER.to_string();
    }
    let mut out = Vec::with_capacity(segments.len());
    for segment in &segments {
        out.push(render(salt, segment, segment));
    }
    format!("/{}", out.join("/"))
}

/// Directories that hold the site's own static files; any other directory is not named.
pub const STATIC_DIRS: [&str; 15] = [
    "home", "assets", "static", "fonts", "images", "img", "icons", "js", "css", "dist", "media",
    "chunks", "build", "public", "landing",
];

/// File extensions the site serves; a file with any other extension is not ours.
pub const STATIC_EXTENSIONS: [&str; 22] = [
    "js", "mjs", "css", "map", "png", "jpg", "jpeg", "webp", "avif", "gif", "svg", "ico", "txt",
    "xml", "json", "woff", "woff2", "ttf", "mp4", "webm", "html", "wasm",
];

/// `/home/<name>.css` is `/home/:file.css`: the directory and the extension are the
/// study's, the name of the file is not.
fn static_file(segments: &[String]) -> Option<String> {
    let (file, dirs) = segments.split_last()?;
    let (_, extension) = file.rsplit_once('.')?;
    if !STATIC_EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(extension))
    {
        return None;
    }
    let mut out: Vec<String> = dirs
        .iter()
        .map(|dir| {
            if STATIC_DIRS
                .iter()
                .any(|known| known.eq_ignore_ascii_case(dir))
            {
                dir.clone()
            } else {
                HIDDEN.to_string()
            }
        })
        .collect();
    out.push(format!(":file.{}", extension.to_ascii_lowercase()));
    Some(format!("/{}", out.join("/")))
}

/// A path at `pokoin.com`: the routes of the SPA and the static files of the landing page.
/// A route is walked by [`path`], an `/api/…` path by [`api_path`], and a path that is
/// neither is `/:other`.
pub fn site_path(salt: &Salt, raw: &str) -> String {
    if raw.len() > 1 && raw.ends_with('/') {
        let inner = site_path(salt, &raw[..raw.len() - 1]);
        return if inner == REDACTED {
            inner
        } else {
            format!("{inner}/")
        };
    }
    let Some(segments) = decode_segments(raw) else {
        return REDACTED.to_string();
    };
    if segments.is_empty() || segments == [""] {
        return raw.to_string();
    }
    if segments.first().map(String::as_str) == Some("api") {
        return api_path(salt, raw);
    }
    let (matched, person) = table_hit(&segments);
    if matched || person {
        return path(salt, raw);
    }
    static_file(&segments).unwrap_or_else(|| OTHER.to_string())
}

/// The path of a request that came at `host`: ours by the rules of that host, anything else
/// by [`path`] as it always was.
pub fn url_path(salt: &Salt, host: &str, raw: &str) -> String {
    let host = host.trim();
    if host.eq_ignore_ascii_case("api.pokoin.com") {
        api_path(salt, raw)
    } else if host.eq_ignore_ascii_case("pokoin.com") || host.eq_ignore_ascii_case("www.pokoin.com")
    {
        site_path(salt, raw)
    } else {
        path(salt, raw)
    }
}

/// Whether the request came at one of our own hosts.
pub fn is_pokoin_host(host: &str) -> bool {
    POKOIN_HOSTS
        .iter()
        .any(|name| name.eq_ignore_ascii_case(host.trim()))
}

/// The event fields this module owns. The path goes first: the query's one exemption is
/// read from the path this row will actually write. A row that came at a host that is not
/// ours describes somebody else's site, so its path is cut to its first segment and its
/// query is destroyed.
pub fn row(salt: &Salt, row: &mut serde_json::Map<String, serde_json::Value>) {
    let foreign = text_field(row, HOST_FIELD)
        .map(|host| !is_pokoin_host(&host))
        .unwrap_or(false);
    let route = text_field(row, PATH_FIELD);
    let search = text_field(row, QUERY_FIELD);
    let written = match route.as_deref() {
        Some(text) if foreign => match text.split_once('/') {
            Some((_, rest)) => path(salt, &format!("/{}", rest.split('/').next().unwrap_or(""))),
            None => String::new(),
        },
        Some(text) => match text_field(row, HOST_FIELD) {
            Some(host) => url_path(salt, &host, text),
            None => path(salt, text),
        },
        None => String::new(),
    };
    if route.is_some() {
        row.insert(
            PATH_FIELD.into(),
            serde_json::Value::String(written.clone()),
        );
    }
    if let Some(raw) = search {
        let keyed = if foreign {
            REDACTED.to_string()
        } else {
            query_at(salt, &written, &raw)
        };
        row.insert(QUERY_FIELD.into(), serde_json::Value::String(keyed));
    }
}

fn text_field(row: &serde_json::Map<String, serde_json::Value>, field: &str) -> Option<String> {
    row.get(field)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
}

/// The value rules on one plain text column, so a kept column cannot carry an account the
/// url rules would have caught. A text the rules destroy is written `redacted` rather than
/// dropped, so the row keeps the shape its header says it has.
pub fn text(salt: &Salt, raw: &str) -> String {
    match decode_fully(raw) {
        Decoded::Unparsable => REDACTED.to_string(),
        Decoded::Settled(decoded) => match value(salt, &decoded) {
            Fate::Kept => decoded,
            Fate::Rewritten(text) => text,
            Fate::Hidden => REDACTED.to_string(),
        },
    }
}

/// One json column as the archive writes it: only the keys `columns.rs` lists survive,
/// each behind its shape, and every string among them through the value rules. `None` is
/// SQL NULL, written when nothing of the object is keepable or it is not an object at all.
pub fn json(salt: &Salt, fields: &'static [JsonField], raw: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let object = value.as_object()?;
    let mut out = serde_json::Map::new();
    for field in fields {
        let Some(found) = object.get(field.name) else {
            continue;
        };
        if matches!(field.shape, JsonShape::Num | JsonShape::NumText) {
            if let Some(number) = found.as_i64() {
                out.insert(field.name.to_string(), json!(number));
                continue;
            }
        }
        let Some(text) = found.as_str() else {
            continue;
        };
        let decoded = match decode_fully(text) {
            Decoded::Settled(text) => text,
            Decoded::Unparsable => REDACTED.to_string(),
        };
        let written = match field.shape {
            JsonShape::Account => keys::user_key(salt, &decoded),
            JsonShape::Path => site_path(salt, &decoded),
            JsonShape::Search => search_text(salt, &decoded),
            JsonShape::Num if is_int(&decoded) => render(salt, text, &decoded),
            JsonShape::Word if is_word(&decoded) => render(salt, text, &decoded),
            JsonShape::Slug if is_slug(&decoded) => render(salt, text, &decoded),
            JsonShape::Text | JsonShape::NumText if is_catalogue_text(&decoded) => {
                match self::value(salt, &decoded) {
                    Fate::Kept => decoded,
                    Fate::Rewritten(rewritten) => rewritten,
                    Fate::Hidden => REDACTED.to_string(),
                }
            }
            JsonShape::Image if image_url(&decoded) => render(salt, text, &decoded),
            _ => continue,
        };
        if !written.is_empty() {
            out.insert(field.name.to_string(), serde_json::Value::String(written));
        }
    }
    if out.is_empty() {
        return None;
    }
    Some(serde_json::Value::Object(out).to_string())
}

/// One exported cell as the archive writes it, so the collector and `scrub` classify a
/// column identically: an account column becomes its key, a path column goes through the
/// url rules, a json column through the key list of `columns.rs`, and any other kept text
/// through the value rules. A column that reads NULL stays NULL — keying an absent uid
/// would invent a customer.
pub fn cell(salt: &Salt, policy: Policy, raw: Option<String>) -> Option<String> {
    let text = raw?;
    match policy {
        Policy::Drop => None,
        Policy::Replace => Some(keys::user_key(salt, &text)),
        Policy::Path => Some(site_path(salt, &text)),
        Policy::Json(spec) => json(salt, spec.fields(), &text),
        Policy::Keep => Some(self::text(salt, &text)),
    }
}

/// Catalogue text as printed on a card: at most 160 characters, no control character.
fn is_catalogue_text(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= 160 && !text.chars().any(char::is_control)
}

/// A card image url: one of our own cdn paths, with no query, no fragment and no account in
/// it. An image url from anywhere else is somebody else's file name.
fn image_url(text: &str) -> bool {
    let Some(rest) = text
        .strip_prefix("https://cdn.pokoin.com/")
        .or_else(|| text.strip_prefix("https://pokoin.com/"))
    else {
        return false;
    };
    !rest.is_empty() && !rest.contains(['?', '#', '@', ' ', '\\']) && rest.split('/').all(is_slug)
}
