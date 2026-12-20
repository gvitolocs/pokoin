//! Cross-market Cardmarket ↔ TCGplayer maths.
//!
//! Cardmarket stores EUR (guide rows and offer floors in cents). TCGplayer
//! stores USD. Both feeds live in different Postgres databases, so the join
//! happens here after each side has been read: convert with the newest
//! `fx_rates_daily` EUR→USD print, pick a realistic buy/sell pair, drop stale
//! or one-listing junk, and rank the remaining cards.

use serde_json::{json, Map, Value as Json};

use super::poko_market_math::{js_num, round2, round2_or_none};

/// Cardmarket guide runs older than this are treated as stale (same window as
/// the pricer).
pub const CM_GUIDE_MAX_AGE_DAYS: i64 = 4;
/// Language-specific Cardmarket offer floors older than this are stale.
pub const CM_OFFER_MAX_AGE_DAYS: i64 = 7;
/// TCGplayer snapshots older than this are stale.
pub const TCG_MAX_AGE_DAYS: i64 = 3;
/// ECB prints older than this are not used (same window as the pricer).
pub const FX_MAX_AGE_DAYS: i64 = 10;
/// Default floor so bulk commons do not dominate a ranking.
pub const DEFAULT_MIN_PRICE_EUR: f64 = 2.0;
/// Default listing-count floor on a Cardmarket offer facet.
pub const DEFAULT_MIN_OFFERS: i64 = 2;
/// A sell/buy ratio above this is treated as a mismatched printing, not arb.
pub const MAX_SELL_TO_BUY_RATIO: f64 = 6.0;
/// Spreads above this percent are treated as outliers.
pub const MAX_SPREAD_PCT: f64 = 400.0;
pub const DEFAULT_LIMIT: i64 = 10;
pub const MAX_LIMIT: i64 = 50;

pub const MARKET_CARDMARKET: &str = "cardmarket";
pub const MARKET_TCGPLAYER: &str = "tcgplayer";

/// One stored EUR→USD print.
#[derive(Debug, Clone, PartialEq)]
pub struct FxRate {
    pub day: String,
    pub eur_usd: f64,
}

impl FxRate {
    pub fn to_json(&self) -> Json {
        json!({
            "eurUsd": js_num((self.eur_usd * 10_000.0).round() / 10_000.0),
            "usdPerEur": js_num((self.eur_usd * 10_000.0).round() / 10_000.0),
            "day": self.day,
            "base": "EUR",
            "quote": "USD",
        })
    }
}

/// Native + converted quote of one market.
#[derive(Debug, Clone, PartialEq)]
pub struct SideQuote {
    pub market: &'static str,
    pub currency: &'static str,
    pub metric: String,
    pub native: f64,
    pub eur: f64,
    pub usd: f64,
    pub as_of: String,
    pub language_specific: bool,
    pub condition_specific: bool,
    pub offers: Option<i64>,
    pub subtype: Option<String>,
    pub product_id: Option<String>,
}

impl SideQuote {
    pub fn to_json(&self) -> Json {
        let mut body = Map::new();
        body.insert("market".into(), json!(self.market));
        body.insert("currency".into(), json!(self.currency));
        body.insert("metric".into(), json!(self.metric));
        body.insert("native".into(), js_num(round2(self.native)));
        body.insert("eur".into(), js_num(round2(self.eur)));
        body.insert("usd".into(), js_num(round2(self.usd)));
        body.insert("asOf".into(), json!(self.as_of));
        body.insert("languageSpecific".into(), json!(self.language_specific));
        body.insert("conditionSpecific".into(), json!(self.condition_specific));
        if let Some(offers) = self.offers {
            body.insert("offers".into(), json!(offers));
        }
        if let Some(subtype) = &self.subtype {
            body.insert("subtype".into(), json!(subtype));
        }
        if let Some(product_id) = &self.product_id {
            body.insert("productId".into(), json!(product_id));
        }
        Json::Object(body)
    }
}

/// Buy one market, sell the other, both in EUR.
#[derive(Debug, Clone, PartialEq)]
pub struct Spread {
    pub buy_market: &'static str,
    pub sell_market: &'static str,
    pub buy_eur: f64,
    pub sell_eur: f64,
    pub spread_eur: f64,
    pub spread_pct: f64,
    pub roi_pct: f64,
}

impl Spread {
    pub fn to_json(&self) -> Json {
        json!({
            "buyMarket": self.buy_market,
            "sellMarket": self.sell_market,
            "direction": format!("{}→{}", self.buy_market, self.sell_market),
            "buyEur": js_num(round2(self.buy_eur)),
            "sellEur": js_num(round2(self.sell_eur)),
            "spreadEur": js_num(round2(self.spread_eur)),
            "spreadPct": js_num(round2(self.spread_pct)),
            "roiPct": js_num(round2(self.roi_pct)),
        })
    }
}

/// Filters for a ranking or a single-card quote.
#[derive(Debug, Clone, PartialEq)]
pub struct ArbFilters {
    pub language: String,
    pub condition: String,
    pub reverse: bool,
    pub first_edition: bool,
    pub buy_market: Option<String>,
    pub sell_market: Option<String>,
    pub min_price_eur: f64,
    pub min_offers: i64,
    pub max_age_days: i64,
    pub realistic: bool,
    pub sort: SortKey,
    pub limit: i64,
}

impl Default for ArbFilters {
    fn default() -> Self {
        Self {
            language: "EN".into(),
            condition: "NM".into(),
            reverse: false,
            first_edition: false,
            buy_market: None,
            sell_market: None,
            min_price_eur: DEFAULT_MIN_PRICE_EUR,
            min_offers: DEFAULT_MIN_OFFERS,
            max_age_days: CM_OFFER_MAX_AGE_DAYS,
            realistic: true,
            sort: SortKey::SpreadPct,
            limit: DEFAULT_LIMIT,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    SpreadPct,
    SpreadEur,
    Roi,
}

impl SortKey {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "spreadeur" | "spread_eur" | "eur" | "absolute" | "profit" => Self::SpreadEur,
            "roi" | "roipct" | "roi_pct" => Self::Roi,
            _ => Self::SpreadPct,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::SpreadPct => "spreadPct",
            Self::SpreadEur => "spreadEur",
            Self::Roi => "roi",
        }
    }
}

/// One ranked or quoted card after both markets have been joined.
#[derive(Debug, Clone, PartialEq)]
pub struct JoinedCard {
    pub card_id: String,
    pub name: String,
    pub set_name: String,
    pub card_number: String,
    pub path: String,
    pub cardmarket: SideQuote,
    pub tcgplayer: SideQuote,
    pub spread: Spread,
}

impl JoinedCard {
    pub fn to_json(&self) -> Json {
        json!({
            "cardId": self.card_id,
            "name": self.name,
            "setName": self.set_name,
            "cardNumber": self.card_number,
            "path": self.path,
            "url": format!("https://pokoin.com{}", self.path),
            "cardmarket": self.cardmarket.to_json(),
            "tcgplayer": self.tcgplayer.to_json(),
            "spread": self.spread.to_json(),
        })
    }
}

pub fn usd_to_eur(usd: f64, eur_usd: f64) -> Option<f64> {
    if !usd.is_finite() || usd <= 0.0 || !eur_usd.is_finite() || eur_usd <= 0.0 {
        return None;
    }
    Some(usd / eur_usd)
}

pub fn eur_to_usd(eur: f64, eur_usd: f64) -> Option<f64> {
    if !eur.is_finite() || eur <= 0.0 || !eur_usd.is_finite() || eur_usd <= 0.0 {
        return None;
    }
    Some(eur * eur_usd)
}

pub fn cents_to_eur(cents: i64) -> Option<f64> {
    if cents <= 0 {
        return None;
    }
    Some(cents as f64 / 100.0)
}

/// Facets that travel with a Cardmarket quote.
#[derive(Debug, Clone, PartialEq)]
pub struct CardmarketQuoteInput<'a> {
    pub native_eur: f64,
    pub metric: &'a str,
    pub as_of: &'a str,
    pub language_specific: bool,
    pub condition_specific: bool,
    pub offers: Option<i64>,
    pub product_id: Option<String>,
}

/// Build a Cardmarket side quote from a EUR native price.
pub fn cardmarket_quote(fx: &FxRate, input: CardmarketQuoteInput<'_>) -> Option<SideQuote> {
    let usd = eur_to_usd(input.native_eur, fx.eur_usd)?;
    Some(SideQuote {
        market: MARKET_CARDMARKET,
        currency: "EUR",
        metric: input.metric.to_string(),
        native: input.native_eur,
        eur: input.native_eur,
        usd,
        as_of: input.as_of.to_string(),
        language_specific: input.language_specific,
        condition_specific: input.condition_specific,
        offers: input.offers,
        subtype: None,
        product_id: input.product_id,
    })
}

/// Build a TCGplayer side quote from a USD native price.
pub fn tcgplayer_quote(
    native_usd: f64,
    fx: &FxRate,
    metric: &str,
    as_of: &str,
    subtype: Option<String>,
    product_id: Option<String>,
) -> Option<SideQuote> {
    let eur = usd_to_eur(native_usd, fx.eur_usd)?;
    Some(SideQuote {
        market: MARKET_TCGPLAYER,
        currency: "USD",
        metric: metric.to_string(),
        native: native_usd,
        eur,
        usd: native_usd,
        as_of: as_of.to_string(),
        language_specific: false,
        condition_specific: false,
        offers: None,
        subtype,
        product_id,
    })
}

pub fn normalize_market(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "cardmarket" | "cm" | "eu" | "europe" | "european" => Some(MARKET_CARDMARKET),
        "tcgplayer" | "tcg" | "us" | "usa" => Some(MARKET_TCGPLAYER),
        _ => None,
    }
}

/// Spread of buying `buy` and selling `sell`. None when the sell is not higher.
pub fn spread_of(buy: &SideQuote, sell: &SideQuote) -> Option<Spread> {
    if buy.eur <= 0.0 || sell.eur <= 0.0 || sell.eur <= buy.eur {
        return None;
    }
    let spread_eur = sell.eur - buy.eur;
    let spread_pct = (spread_eur / buy.eur) * 100.0;
    Some(Spread {
        buy_market: buy.market,
        sell_market: sell.market,
        buy_eur: buy.eur,
        sell_eur: sell.eur,
        spread_eur,
        spread_pct,
        roi_pct: spread_pct,
    })
}

/// Pick the requested direction, or the profitable one when both sides are open.
pub fn pick_spread(
    cardmarket: &SideQuote,
    tcgplayer: &SideQuote,
    buy_market: Option<&str>,
    sell_market: Option<&str>,
) -> Option<Spread> {
    let want_buy = buy_market.and_then(normalize_market);
    let want_sell = sell_market.and_then(normalize_market);
    match (want_buy, want_sell) {
        (Some(MARKET_CARDMARKET), Some(MARKET_TCGPLAYER) | None) => {
            spread_of(cardmarket, tcgplayer)
        }
        (Some(MARKET_TCGPLAYER), Some(MARKET_CARDMARKET) | None) => {
            spread_of(tcgplayer, cardmarket)
        }
        (None, Some(MARKET_TCGPLAYER)) => spread_of(cardmarket, tcgplayer),
        (None, Some(MARKET_CARDMARKET)) => spread_of(tcgplayer, cardmarket),
        _ => {
            let cm_to_tcg = spread_of(cardmarket, tcgplayer);
            let tcg_to_cm = spread_of(tcgplayer, cardmarket);
            match (cm_to_tcg, tcg_to_cm) {
                (Some(left), Some(right)) => {
                    if left.spread_eur >= right.spread_eur {
                        Some(left)
                    } else {
                        Some(right)
                    }
                }
                (Some(left), None) => Some(left),
                (None, Some(right)) => Some(right),
                (None, None) => None,
            }
        }
    }
}

pub fn is_realistic_spread(spread: &Spread, filters: &ArbFilters) -> bool {
    if spread.buy_eur < filters.min_price_eur || spread.sell_eur < filters.min_price_eur {
        return false;
    }
    if !filters.realistic {
        return spread.spread_eur > 0.0;
    }
    if spread.spread_pct > MAX_SPREAD_PCT {
        return false;
    }
    if spread.buy_eur > 0.0 && (spread.sell_eur / spread.buy_eur) > MAX_SELL_TO_BUY_RATIO {
        return false;
    }
    true
}

pub fn offers_meet_floor(offers: Option<i64>, min_offers: i64, realistic: bool) -> bool {
    if !realistic {
        return true;
    }
    match offers {
        Some(count) => count >= min_offers,
        // A missing count is kept only when the caller did not ask for a floor
        // above 1; otherwise one unknown listing is treated as junk.
        None => min_offers <= 1,
    }
}

/// True when a TCGplayer subtype matches the requested finish.
pub fn subtype_matches(subtype: &str, reverse: bool, first_edition: bool) -> bool {
    let text = subtype.trim().to_ascii_lowercase();
    let is_reverse = text.contains("reverse");
    let is_first = text.starts_with("1st edition") || text.contains("1st edition");
    is_reverse == reverse && is_first == first_edition
}

/// Prefer Normal, then Holofoil, among subtypes that match the finish.
pub fn subtype_rank(subtype: &str) -> i32 {
    let text = subtype.trim().to_ascii_lowercase();
    if text == "normal" {
        0
    } else if text == "holofoil" {
        1
    } else if text.contains("holo") && !text.contains("reverse") {
        2
    } else {
        3
    }
}

pub fn sort_joined(cards: &mut [JoinedCard], sort: SortKey) {
    cards.sort_by(|left, right| {
        let (a, b) = match sort {
            SortKey::SpreadEur => (left.spread.spread_eur, right.spread.spread_eur),
            SortKey::Roi => (left.spread.roi_pct, right.spread.roi_pct),
            SortKey::SpreadPct => (left.spread.spread_pct, right.spread.spread_pct),
        };
        b.partial_cmp(&a)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.card_id.cmp(&right.card_id))
    });
}

pub fn take_limit(mut cards: Vec<JoinedCard>, limit: i64) -> Vec<JoinedCard> {
    let limit = limit.clamp(1, MAX_LIMIT) as usize;
    if cards.len() > limit {
        cards.truncate(limit);
    }
    cards
}

pub fn round_money(value: f64) -> Option<f64> {
    round2_or_none(value)
}

/// Parse a ranking/quote filter object from tool or query params.
pub fn filters_from_params(params: &Json) -> Result<ArbFilters, String> {
    let mut filters = ArbFilters::default();
    if let Some(language) = param_text(params, "language") {
        let guess = super::poko_market_math::normalize_language(&language);
        if guess.matched {
            filters.language = guess.code.to_string();
        } else if !language.trim().is_empty() {
            return Err("language must be a print language such as EN, IT, or JP".into());
        }
    }
    if let Some(condition) = param_text(params, "condition") {
        let guess = super::poko_market_math::normalize_condition(&condition);
        if guess.matched && !guess.vague {
            filters.condition = guess.primary.to_string();
        } else if !condition.trim().is_empty() {
            return Err("condition must be NM, SP, MP, PL, or Poor".into());
        }
    }
    if let Some(flag) = param_bool(params, "reverse") {
        filters.reverse = flag;
    }
    if let Some(flag) =
        param_bool(params, "firstEdition").or_else(|| param_bool(params, "first_edition"))
    {
        filters.first_edition = flag;
    }
    if let Some(market) = param_text(params, "buyMarket").or_else(|| param_text(params, "buy")) {
        filters.buy_market = Some(
            normalize_market(&market)
                .ok_or_else(|| "buyMarket must be cardmarket or tcgplayer".to_string())?
                .to_string(),
        );
    }
    if let Some(market) = param_text(params, "sellMarket").or_else(|| param_text(params, "sell")) {
        filters.sell_market = Some(
            normalize_market(&market)
                .ok_or_else(|| "sellMarket must be cardmarket or tcgplayer".to_string())?
                .to_string(),
        );
    }
    if let (Some(buy), Some(sell)) = (&filters.buy_market, &filters.sell_market) {
        if buy == sell {
            return Err("buyMarket and sellMarket must be different".into());
        }
    }
    if let Some(value) = param_f64(params, "minPriceEur") {
        if value < 0.0 {
            return Err("minPriceEur must be >= 0".into());
        }
        filters.min_price_eur = value;
    }
    if let Some(value) = param_f64(params, "minOffers") {
        filters.min_offers = (value as i64).clamp(0, 50);
    }
    if let Some(value) = param_f64(params, "maxAgeDays") {
        filters.max_age_days = (value as i64).clamp(1, 30);
    }
    if let Some(flag) = param_bool(params, "realistic") {
        filters.realistic = flag;
    }
    if let Some(sort) = param_text(params, "sort") {
        filters.sort = SortKey::parse(&sort);
    }
    if let Some(limit) = param_f64(params, "limit") {
        filters.limit = (limit as i64).clamp(1, MAX_LIMIT);
    }
    Ok(filters)
}

fn param_text(params: &Json, key: &str) -> Option<String> {
    params.get(key).and_then(|value| match value {
        Json::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Json::Number(number) => Some(number.to_string()),
        Json::Bool(flag) => Some(flag.to_string()),
        _ => None,
    })
}

fn param_f64(params: &Json, key: &str) -> Option<f64> {
    params.get(key).and_then(|value| match value {
        Json::Number(number) => number.as_f64(),
        Json::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    })
}

fn param_bool(params: &Json, key: &str) -> Option<bool> {
    params.get(key).and_then(|value| match value {
        Json::Bool(flag) => Some(*flag),
        Json::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" => Some(true),
            "false" | "0" | "no" => Some(false),
            _ => None,
        },
        Json::Number(number) => number.as_i64().map(|n| n != 0),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fx() -> FxRate {
        FxRate {
            day: "2026-12-18".into(),
            eur_usd: 1.10,
        }
    }

    fn cm(eur: f64) -> SideQuote {
        cardmarket_quote(
            &fx(),
            CardmarketQuoteInput {
                native_eur: eur,
                metric: "enNmFloor",
                as_of: "2026-12-18",
                language_specific: true,
                condition_specific: true,
                offers: Some(4),
                product_id: None,
            },
        )
        .expect("cm quote")
    }

    fn tcg(usd: f64) -> SideQuote {
        tcgplayer_quote(
            usd,
            &fx(),
            "marketPrice",
            "2026-12-18",
            Some("Normal".into()),
            None,
        )
        .expect("tcg quote")
    }

    #[test]
    fn spread_converts_tcgplayer_usd_to_eur() {
        let cardmarket = cm(10.0);
        let tcgplayer = tcg(16.5); // 16.5 / 1.10 = 15 EUR
        assert!((tcgplayer.eur - 15.0).abs() < 1e-9);
        let spread = spread_of(&cardmarket, &tcgplayer).expect("profitable");
        assert_eq!(spread.buy_market, MARKET_CARDMARKET);
        assert_eq!(spread.sell_market, MARKET_TCGPLAYER);
        assert!((spread.spread_eur - 5.0).abs() < 1e-9);
        assert!((spread.spread_pct - 50.0).abs() < 1e-9);
    }

    #[test]
    fn pick_spread_honours_direction_and_defaults_to_the_wider_side() {
        let cardmarket = cm(20.0);
        let tcgplayer = tcg(11.0); // 10 EUR
        let forced = pick_spread(
            &cardmarket,
            &tcgplayer,
            Some("tcgplayer"),
            Some("cardmarket"),
        )
        .expect("forced");
        assert_eq!(forced.buy_market, MARKET_TCGPLAYER);
        let auto = pick_spread(&cardmarket, &tcgplayer, None, None).expect("auto");
        assert_eq!(auto.buy_market, MARKET_TCGPLAYER);
        assert!(
            pick_spread(&cm(10.0), &tcg(11.0), Some("cardmarket"), Some("tcgplayer")).is_none()
        );
    }

    #[test]
    fn realistic_filter_drops_cheap_and_outlier_spreads() {
        let filters = ArbFilters::default();
        let cheap = Spread {
            buy_market: MARKET_CARDMARKET,
            sell_market: MARKET_TCGPLAYER,
            buy_eur: 0.4,
            sell_eur: 1.2,
            spread_eur: 0.8,
            spread_pct: 200.0,
            roi_pct: 200.0,
        };
        assert!(!is_realistic_spread(&cheap, &filters));
        let outlier = Spread {
            buy_market: MARKET_CARDMARKET,
            sell_market: MARKET_TCGPLAYER,
            buy_eur: 5.0,
            sell_eur: 50.0,
            spread_eur: 45.0,
            spread_pct: 900.0,
            roi_pct: 900.0,
        };
        assert!(!is_realistic_spread(&outlier, &filters));
        let ok = Spread {
            buy_market: MARKET_CARDMARKET,
            sell_market: MARKET_TCGPLAYER,
            buy_eur: 10.0,
            sell_eur: 14.0,
            spread_eur: 4.0,
            spread_pct: 40.0,
            roi_pct: 40.0,
        };
        assert!(is_realistic_spread(&ok, &filters));
    }

    #[test]
    fn one_listing_junk_fails_the_offer_floor() {
        assert!(!offers_meet_floor(Some(1), 2, true));
        assert!(offers_meet_floor(Some(2), 2, true));
        assert!(!offers_meet_floor(None, 2, true));
        assert!(offers_meet_floor(Some(1), 2, false));
    }

    #[test]
    fn subtype_match_keeps_reverse_and_first_edition_apart() {
        assert!(subtype_matches("Normal", false, false));
        assert!(subtype_matches("Holofoil", false, false));
        assert!(!subtype_matches("Reverse Holofoil", false, false));
        assert!(subtype_matches("Reverse Holofoil", true, false));
        assert!(subtype_matches("1st Edition Holofoil", false, true));
        assert!(!subtype_matches("1st Edition Holofoil", false, false));
        assert!(subtype_rank("Normal") < subtype_rank("Holofoil"));
    }

    #[test]
    fn ranking_sorts_by_spread_pct_then_limit() {
        let mut cards = vec![
            joined("2", 10.0, 12.0),
            joined("1", 10.0, 15.0),
            joined("3", 10.0, 11.0),
        ];
        sort_joined(&mut cards, SortKey::SpreadPct);
        let top = take_limit(cards, 2);
        assert_eq!(top[0].card_id, "1");
        assert_eq!(top[1].card_id, "2");
    }

    #[test]
    fn filters_from_params_reads_italian_language_and_rejects_same_market() {
        let filters = filters_from_params(&json!({
            "language": "inglese",
            "condition": "NM",
            "buyMarket": "cardmarket",
            "sellMarket": "tcgplayer",
            "limit": 10,
            "sort": "spreadEur"
        }))
        .expect("filters");
        assert_eq!(filters.language, "EN");
        assert_eq!(filters.buy_market.as_deref(), Some(MARKET_CARDMARKET));
        assert_eq!(filters.sort, SortKey::SpreadEur);
        assert!(filters_from_params(&json!({
            "buyMarket": "tcgplayer",
            "sellMarket": "tcg"
        }))
        .is_err());
    }

    fn joined(card_id: &str, buy: f64, sell: f64) -> JoinedCard {
        let cardmarket = cm(buy);
        let tcgplayer = tcg(sell * 1.10);
        let spread = spread_of(&cardmarket, &tcgplayer).expect("spread");
        JoinedCard {
            card_id: card_id.into(),
            name: "Pikachu".into(),
            set_name: "Base".into(),
            card_number: "58/102".into(),
            path: format!("/marketplace/en/cards/{card_id}"),
            cardmarket,
            tcgplayer,
            spread,
        }
    }
}
