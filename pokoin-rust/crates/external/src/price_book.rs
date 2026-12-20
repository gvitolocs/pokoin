//! CardTrader asks of the games other than Pokémon, from the CardRails PKP3
//! price files (`GET {origin}/v1/prices/{game}`, built nightly on nespc by
//! pokoin-scanner `native/price_book`): the file the Pokoin extension's side
//! panel prices from.
//!
//! The satellite game databases keep only one cheapest offer per blueprint
//! (`cardtrader_blueprint_listing_cache`), so they cannot price a listing by
//! its facets. The PKP3 file carries four CardTrader ask sources per
//! (language, condition, finish), with graded, signed and altered copies left
//! out:
//! - source 7 (`SOURCE_CT_ASK`): cheapest CardTrader Zero / hub (or "1 day
//!   ready") ask across all Zero sellers (`Zero · all`).
//! - source 9 (`SOURCE_CT_ALL_ASK`): cheapest CardTrader ask across ALL active
//!   CardTrader sellers (Zero + non-Zero, pro + normal).
//! - source 10 (`SOURCE_CT_ZERO_PRO_ASK`): cheapest CardTrader Zero ask of
//!   **pro / 1-Day-Ready** sellers (`Zero · pro`).
//! - source 11 (`SOURCE_CT_ZERO_NORMAL_ASK`): cheapest CardTrader Zero ask of
//!   **normal (private)** Zero sellers (`Zero · normal`).
//!
//! Pokémon keeps the live snapshot book of `price_check::pro_floor_sql`.
//!
//! The rule is the extension's (`rust-c1/crates/pokoin-c1/src/pricebook.rs`,
//! `grid`): the cheapest copy in the listing's condition or a better one
//! (NM > SP > MP > PL > PO), never a worse one, of the same language and
//! finish (foil). The file does not split first edition from unlimited.
//!
//! Layout: 24-byte header (magic `PKP3`, version u16, game u16, generated_at
//! u64, rows u32, reserved u32), then 12-byte rows sorted by card id:
//! card_id u32, source u8, variant u8, n u16, cents u32, little-endian.
//! Variant = `lang + 16 * condition + 128 * finish`.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

pub const MAGIC: &[u8; 4] = b"PKP3";
pub const HEADER: usize = 24;
pub const ROW: usize = 12;
/// Cheapest CardTrader Zero ask per (language, condition, finish) — all Zero (pro/1DR + normal).
pub const SOURCE_CT_ASK: u8 = 7;
/// Cheapest CardTrader ask across ALL active sellers (Zero + non-Zero, pro + normal)
/// per (language, condition, finish).
pub const SOURCE_CT_ALL_ASK: u8 = 9;
/// Cheapest CardTrader Zero ask of **pro / 1-Day-Ready** sellers per (language, condition, finish).
pub const SOURCE_CT_ZERO_PRO_ASK: u8 = 10;
/// Cheapest CardTrader Zero ask of **normal (private)** Zero sellers per (language, condition, finish).
pub const SOURCE_CT_ZERO_NORMAL_ASK: u8 = 11;

/// Language codes of the file (code = index + 1).
pub const LANGS: [&str; 16] = [
    "EN", "IT", "FR", "DE", "ES", "PT", "JP", "ZH", "KO", "ID", "NL", "PL", "RU", "ZHT", "TH", "VI",
];

/// The files are rebuilt twice a day; an hour keeps the API near them.
const MAX_AGE: Duration = Duration::from_secs(60 * 60);
/// A failed download is retried after this, not on every request.
const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);
const DEFAULT_ORIGIN: &str = "https://cardrails-api.pokoin.com";

/// One source-7 row: the cheapest Zero ask of a card in one facet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ask {
    pub card_id: u32,
    pub variant: u8,
    pub cents: u32,
}

/// The CardTrader ask rows of one game's PKP3 file, each sorted by card id:
/// - `rows`: source 7 (all CardTrader Zero: pro/1DR + normal Zero)
/// - `all_rows`: source 9 (all active CardTrader sellers: Zero + non-Zero, pro + normal)
/// - `zero_pro_rows`: source 10 (CardTrader Zero pro / 1-Day-Ready)
/// - `zero_normal_rows`: source 11 (CardTrader Zero normal / private)
#[derive(Debug, Default)]
pub struct CtAsks {
    rows: Vec<Ask>,
    all_rows: Vec<Ask>,
    zero_pro_rows: Vec<Ask>,
    zero_normal_rows: Vec<Ask>,
    /// The header's `generated_at` (Unix seconds): when the file was built.
    pub generated_at: u64,
}

fn slice_card(rows: &[Ask], card_id: u32) -> &[Ask] {
    let start = rows.partition_point(|ask| ask.card_id < card_id);
    let end = rows.partition_point(|ask| ask.card_id <= card_id);
    &rows[start..end]
}

impl CtAsks {
    /// Keep sources 7 (all Zero), 9 (all CT sellers), 10 (Zero pro/1DR), and 11 (Zero normal).
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < HEADER || &bytes[..4] != MAGIC {
            return Err("not a PKP3 price file".into());
        }
        let rows = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
        if bytes.len() < HEADER + rows * ROW {
            return Err(format!(
                "truncated PKP3: {rows} rows need {} bytes",
                HEADER + rows * ROW
            ));
        }
        let mut out: Vec<Ask> = Vec::new();
        let mut all_out: Vec<Ask> = Vec::new();
        let mut zero_pro_out: Vec<Ask> = Vec::new();
        let mut zero_normal_out: Vec<Ask> = Vec::new();
        for b in bytes[HEADER..HEADER + rows * ROW].as_chunks::<ROW>().0 {
            let source = b[4];
            if !matches!(
                source,
                SOURCE_CT_ASK
                    | SOURCE_CT_ALL_ASK
                    | SOURCE_CT_ZERO_PRO_ASK
                    | SOURCE_CT_ZERO_NORMAL_ASK
            ) {
                continue;
            }
            let cents = u32::from_le_bytes([b[8], b[9], b[10], b[11]]);
            if crate::ct_fees::is_placeholder_eur_cents(i64::from(cents)) {
                continue;
            }
            let ask = Ask {
                card_id: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                variant: b[5],
                cents,
            };
            match source {
                SOURCE_CT_ASK => out.push(ask),
                SOURCE_CT_ALL_ASK => all_out.push(ask),
                SOURCE_CT_ZERO_PRO_ASK => zero_pro_out.push(ask),
                SOURCE_CT_ZERO_NORMAL_ASK => zero_normal_out.push(ask),
                _ => {}
            }
        }
        // The file is sorted already; sorting again keeps lookups right if not.
        for bucket in [
            &mut out,
            &mut all_out,
            &mut zero_pro_out,
            &mut zero_normal_out,
        ] {
            bucket.sort_by_key(|ask| ask.card_id);
            bucket.shrink_to_fit();
        }
        let generated_at = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
        Ok(Self {
            rows: out,
            all_rows: all_out,
            zero_pro_rows: zero_pro_out,
            zero_normal_rows: zero_normal_out,
            generated_at,
        })
    }

    /// Every source-7 row, sorted by card id (the price store's refill).
    pub fn rows(&self) -> &[Ask] {
        &self.rows
    }

    /// Every source-7 (all Zero) ask of one card.
    pub fn card(&self, card_id: u32) -> &[Ask] {
        slice_card(&self.rows, card_id)
    }

    /// Every source-9 (all CardTrader sellers) ask of one card, falling back to
    /// source 7 when the PKP3 file was built before source 9 existed.
    pub fn card_all(&self, card_id: u32) -> &[Ask] {
        if self.all_rows.is_empty() {
            return self.card(card_id);
        }
        slice_card(&self.all_rows, card_id)
    }

    /// Every source-10 (Zero pro / 1-Day-Ready) ask of one card, falling back to
    /// source 7 when the PKP3 file was built before source 10 existed.
    pub fn card_zero_pro(&self, card_id: u32) -> &[Ask] {
        if self.zero_pro_rows.is_empty() && self.zero_normal_rows.is_empty() {
            return self.card(card_id);
        }
        slice_card(&self.zero_pro_rows, card_id)
    }

    /// Every source-11 (Zero normal / private) ask of one card.
    pub fn card_zero_normal(&self, card_id: u32) -> &[Ask] {
        slice_card(&self.zero_normal_rows, card_id)
    }

    /// Whether this PKP3 file includes source 9 (all CardTrader sellers).
    pub fn has_all_asks(&self) -> bool {
        !self.all_rows.is_empty()
    }

    /// Whether this PKP3 file splits Zero into pro/1DR (source 10) and normal (source 11).
    pub fn has_zero_tiers(&self) -> bool {
        !self.zero_pro_rows.is_empty() || !self.zero_normal_rows.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// (lang 1..=16, condition 0..=4, finish) of a variant.
pub fn split_variant(variant: u8) -> Option<(u8, u8, bool)> {
    let base = variant & 127;
    if base == 0 || base > 80 {
        return None;
    }
    Some(((base - 1) % 16 + 1, (base - 1) / 16, variant & 128 != 0))
}

/// Language code (1..=16) of a listing language (`EN`, `JP`, `ZHT`, …).
pub fn lang_code(raw: &str) -> Option<u8> {
    let key = raw.trim().to_ascii_uppercase().replace('_', "-");
    let code = match key.as_str() {
        "JA" | "JPN" | "JAPANESE" => "JP",
        "ZH-CN" | "ZHS" | "CN" | "CHINESE" => "ZH",
        "ZH-TW" | "TW" => "ZHT",
        "KR" | "KOREAN" => "KO",
        other => other,
    };
    LANGS
        .iter()
        .position(|lang| *lang == code)
        .map(|i| i as u8 + 1)
}

/// Condition index (0 NM … 4 PO) of a `price_check::condition_key`.
pub fn condition_index(key: &str) -> Option<u8> {
    match key {
        "" | "NM" => Some(0),
        "SP" => Some(1),
        "MP" => Some(2),
        "PL" => Some(3),
        "Poor" | "PO" => Some(4),
        _ => None,
    }
}

/// `(cheapest ask overall, cheapest ask of this facet)` in EUR cents. The
/// facet price is the cheapest copy of the same language and finish in this
/// condition or a better one; a worse copy never prices a better condition.
pub fn facet_cents(
    asks: &[Ask],
    language: &str,
    condition: &str,
    finish: bool,
) -> (Option<u32>, Option<u32>) {
    let cheapest = asks
        .iter()
        .map(|ask| ask.cents)
        .filter(|cents| *cents > 0)
        .min();
    let (Some(lang), Some(cond)) = (lang_code(language), condition_index(condition)) else {
        return (cheapest, None);
    };
    let matched = asks
        .iter()
        .filter(|ask| ask.cents > 0)
        .filter(|ask| {
            split_variant(ask.variant)
                .is_some_and(|(l, c, f)| l == lang && c <= cond && f == finish)
        })
        .map(|ask| ask.cents)
        .min();
    (cheapest, matched)
}

/// The cheapest ask, in EUR cents, sharing the attributes `m` asks for with
/// the listing (the price file has no first edition, so that toggle is
/// ignored): its language, its finish, and its condition or a better one.
/// [`facet_cents`] is the all-on case and is used for it. An attribute the
/// listing does not state matches nothing when it is asked for.
pub fn facet_cents_by(
    asks: &[Ask],
    language: &str,
    condition: &str,
    finish: bool,
    m: crate::price_check::Match,
) -> Option<u32> {
    if m.condition && m.language && m.finish {
        return facet_cents(asks, language, condition, finish).1;
    }
    let lang = lang_code(language);
    let cond = condition_index(condition);
    if (m.language && lang.is_none()) || (m.condition && cond.is_none()) {
        return None;
    }
    asks.iter()
        .filter(|ask| ask.cents > 0)
        .filter(|ask| {
            split_variant(ask.variant).is_some_and(|(l, c, f)| {
                (!m.language || Some(l) == lang)
                    && (!m.condition || cond.is_some_and(|cond| c <= cond))
                    && (!m.finish || f == finish)
            })
        })
        .map(|ask| ask.cents)
        .min()
}

/// EUR cents → PKN (1 PKN = €0.005).
pub fn pkn_from_cents(cents: u32) -> f64 {
    f64::from(cents) * 2.0
}

/// Buyer-facing CardTrader marketplace EUR cents (from PKP3) → seller ask in
/// PKN after stripping CardTrader's Safeguard buyer fee (`ct_fees::strip_safeguard_cents`).
pub fn seller_ask_pkn_from_cents(cents: u32) -> f64 {
    (crate::ct_fees::strip_safeguard_cents(i128::from(cents)) * crate::ct_fees::PKN_PER_CENT) as f64
}

fn origin() -> String {
    std::env::var("POKOIN_PRICE_FILE_ORIGIN")
        .ok()
        .map(|value| value.trim().trim_end_matches('/').to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_ORIGIN.to_string())
}

struct Slot {
    asks: Option<Arc<CtAsks>>,
    at: Instant,
    refreshing: bool,
}

type Slots = HashMap<String, Arc<Mutex<Option<Slot>>>>;

fn slots() -> &'static std::sync::Mutex<Slots> {
    static SLOTS: OnceLock<std::sync::Mutex<Slots>> = OnceLock::new();
    SLOTS.get_or_init(Default::default)
}

fn http() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .user_agent("pokoin-api-price-check/1.0")
            .build()
            .unwrap_or_default()
    })
}

/// Download and parse one game's file, uncached (the price store's refill;
/// requests go through [`ct_asks`]). A game without a file answers `HTTP 404`.
pub async fn download(game: &str) -> Result<CtAsks, String> {
    let url = format!("{}/v1/prices/{}", origin(), game);
    let response = http()
        .get(&url)
        .send()
        .await
        .map_err(|error| format!("{url}: {error}"))?;
    if !response.status().is_success() {
        return Err(format!("{url}: HTTP {}", response.status().as_u16()));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|error| format!("{url}: {error}"))?;
    // Parsing Magic's file is millions of rows: off the async workers.
    tokio::task::spawn_blocking(move || CtAsks::parse(&bytes))
        .await
        .map_err(|error| error.to_string())?
}

/// One game's CardTrader asks: cached for an hour, one download at a time per
/// game, with stale-while-revalidate so once warm in RAM a caller never blocks
/// on a background refresh. `None` when the file cannot be read (the comp is
/// then empty, never an error for the whole price check).
pub async fn ct_asks(game: &str) -> Option<Arc<CtAsks>> {
    let slot = slots()
        .lock()
        .ok()?
        .entry(game.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(None)))
        .clone();
    let mut guard = slot.lock().await;
    if let Some(cached) = guard.as_mut() {
        let fresh = match cached.asks {
            Some(_) => cached.at.elapsed() < MAX_AGE,
            None => cached.at.elapsed() < RETRY_AFTER,
        };
        if fresh {
            return cached.asks.clone();
        }
        // Stale-while-revalidate: serve the warm in-memory book immediately
        // while one background task refreshes it.
        if let Some(stale) = cached.asks.clone() {
            if !cached.refreshing {
                cached.refreshing = true;
                let slot_bg = slot.clone();
                let game_bg = game.to_string();
                tokio::spawn(async move {
                    let next = download(&game_bg).await;
                    let mut bg_guard = slot_bg.lock().await;
                    match next {
                        Ok(asks) => {
                            *bg_guard = Some(Slot {
                                asks: Some(Arc::new(asks)),
                                at: Instant::now(),
                                refreshing: false,
                            });
                        }
                        Err(error) => {
                            tracing::warn!(game = %game_bg, %error, "price file background refresh failed");
                            if let Some(existing) = bg_guard.as_mut() {
                                existing.at = Instant::now() - MAX_AGE + RETRY_AFTER;
                                existing.refreshing = false;
                            }
                        }
                    }
                });
            }
            return Some(stale);
        }
    }
    let asks = match download(game).await {
        Ok(asks) => Some(Arc::new(asks)),
        Err(error) => {
            tracing::warn!(game, %error, "price file unavailable");
            // Keep serving the last good file while the new one fails.
            guard.as_ref().and_then(|cached| cached.asks.clone())
        }
    };
    *guard = Some(Slot {
        asks: asks.clone(),
        at: Instant::now(),
        refreshing: false,
    });
    asks
}
