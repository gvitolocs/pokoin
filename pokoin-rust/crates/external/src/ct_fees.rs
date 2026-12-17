//! CardTrader's seller commission: out of a CardTrader ask (what a seller
//! nets), and back onto a Pokoin price (the ask to list at on CardTrader).
//!
//! A CardTrader ask (`price_cents` of `/marketplace/products`, the listing
//! books, the PKP3 price file) is the price the seller set. The buyer pays it
//! plus CardTrader Safeguard (a fixed fee per item, €0.09–€0.64 by price,
//! [`safeguard_cents`]); the seller receives it minus CardTrader's commission
//! plus VAT on that commission. Pokoin prices are what a seller **nets**:
//!
//! ```text
//! fee  = max(1 cent, ask × rate)       rate: 5 % direct, 7 % CardTrader Zero
//! net  = ask − fee × (1 + VAT)         VAT: 22 % (Italy)
//! ```
//!
//! and a Pokoin price goes to CardTrader as the smallest whole-cent ask that
//! nets it ([`FeeRule::gross_cents`]), so CardTrader's fee is counted once:
//! Spiderling NM EN at 26 PKN (€0.13) is listed at €0.14, which nets €0.1278 =
//! 25.56 → 26 PKN. Listing it at €0.13 netted €0.1178 (23.6 PKN).
//!
//! The arithmetic is exact: prices in whole PKN (2 PKN = 1 cent), rates in
//! basis points, results in 10⁻⁸ PKN (`i128`). The same functions are proved
//! in `pokoin-rust/verus/ct_fees.rs` (net ≤ ask, the 1-cent minimum, net
//! monotonic in the ask, the gross-up nets at least the price and no smaller
//! ask does, the pricer floor).
//!
//! Source: CardTrader "Payments, fees and refunds"
//! (static.cardtrader.com/en/pages/payments-fees-and-refunds, read
//! 2026-10-21): EU sellers pay 5.0 % per item sold directly and 7.0 % per item
//! sold through CardTrader Zero, minimum 1 cent, VAT added (subscriptions
//! before March 2026, guaranteed to active sellers until 2026-12-31; 5.3 % and
//! 7.3 % for newer ones). The rates are settings because they change:
//! `CARDTRADER_FEE_DIRECT_PCT`, `CARDTRADER_FEE_ZERO_PCT`,
//! `CARDTRADER_FEE_VAT_PCT` (rates up to 30 %, VAT up to 50 %).

use std::sync::LazyLock;

/// Basis points per unit.
pub const BPS: i128 = 10_000;
/// Results are in 1 / `SCALE` PKN: exact for any basis-point rate and VAT.
pub const SCALE: i128 = BPS * BPS;
/// PKN per euro cent (200 PKN = €1).
pub const PKN_PER_CENT: i128 = 2;
/// Highest commission rate accepted from the environment, in basis points.
pub const MAX_RATE_BPS: i128 = 3_000;
/// Highest VAT accepted from the environment, in basis points.
pub const MAX_VAT_BPS: i128 = 5_000;
/// Largest ask the proofs cover (`verus/ct_fees.rs`): €5 billion.
pub const MAX_ASK_PKN: i128 = 1_000_000_000_000;
/// Largest Pokoin price the gross-up proof covers: €5 million.
pub const MAX_PRICE_PKN: i128 = 1_000_000_000;

/// The commission rule in force.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeeRule {
    pub direct_bps: i128,
    pub zero_bps: i128,
    pub vat_bps: i128,
    /// Minimum commission per item before VAT, in PKN (1 cent = 2 PKN).
    pub min_fee_pkn: i128,
}

/// How the offers are sold on CardTrader. `Direct` and `Zero` are the
/// market-wide rates (`FeeRule`, env-configurable: the professional floor and
/// the Zero price file); `Plan` is one connected seller's own rate from
/// CardTrader's full table ([`Tier`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Direct,
    Zero,
    Plan(Plan),
}

/// A connected seller's CardTrader commission: Zero (hub) or direct, at their tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub zero: bool,
    pub tier: Tier,
    /// VAT on the commission for this seller ([`vat_of`]), basis points.
    pub vat_bps: i128,
}

/// CardTrader's seller commission table ("Payments, fees and refunds",
/// static.cardtrader.com/en/pages/payments-fees-and-refunds, read
/// 2026-10-21), before VAT, minimum 1 cent:
///
/// | Tier | direct | Zero |
/// | --- | --- | --- |
/// | EU, subscribed before March 2026 (kept by active sellers until 2026-12-31) | 5.0 % | 7.0 % |
/// | EU, from March 2026 | 5.3 % | 7.3 % |
/// | outside the EU, before March 2026 | 6.0 % | 8.0 % |
/// | outside the EU, from March 2026 | 7.0 % | 10.0 % |
/// | 1-Day Ready | 16.5 % | 16.5 % |
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tier {
    EuBeforeMarch2026,
    Eu,
    ExtraEuBeforeMarch2026,
    ExtraEu,
    OneDayReady,
    /// Country not known, subscription before March 2026: priced at the
    /// worse of outside the EU (no VAT) and the EU at 27 % VAT ([`FeeRule`]).
    UnknownCountryBeforeMarch2026,
    /// Country not known, from March 2026.
    UnknownCountry,
}

impl Tier {
    pub fn rate_bps(self, zero: bool) -> i128 {
        match (self, zero) {
            (Tier::EuBeforeMarch2026, false) => 500,
            (Tier::EuBeforeMarch2026, true) => 700,
            (Tier::Eu, false) => 530,
            (Tier::Eu, true) => 730,
            (Tier::ExtraEuBeforeMarch2026, false) => 600,
            (Tier::ExtraEuBeforeMarch2026, true) => 800,
            (Tier::ExtraEu, false) => 700,
            (Tier::ExtraEu, true) => 1000,
            (Tier::OneDayReady, _) => 1650,
            (Tier::UnknownCountryBeforeMarch2026, zero) => Tier::ExtraEuBeforeMarch2026.rate_bps(zero),
            (Tier::UnknownCountry, zero) => Tier::ExtraEu.rate_bps(zero),
        }
    }

    /// For an unknown country, the EU tier of the same era it is also priced
    /// at (with the highest EU VAT).
    pub fn eu_counterpart(self) -> Option<Tier> {
        match self {
            Tier::UnknownCountryBeforeMarch2026 => Some(Tier::EuBeforeMarch2026),
            Tier::UnknownCountry => Some(Tier::Eu),
            _ => None,
        }
    }
}

/// The highest standard VAT in the EU (Hungary), basis points.
pub const MAX_EU_VAT_BPS: i128 = 2_700;

/// The last day CardTrader keeps the pre-March-2026 rates for active sellers.
pub const LEGACY_RATE_UNTIL: &str = "2026-12-31";

/// EU member states (ISO 3166-1 alpha-2), for the EU / non-EU tiers.
pub const EU_COUNTRIES: [&str; 27] = [
    "AT", "BE", "BG", "CY", "CZ", "DE", "DK", "EE", "ES", "FI", "FR", "GR", "HR", "HU", "IE", "IT", "LT", "LU",
    "LV", "MT", "NL", "PL", "PT", "RO", "SE", "SI", "SK",
];

/// The tier of a seller: 1-Day Ready, else by country (unknown is outside the
/// EU, the higher rate) and by when the subscription started (`before_march_2026`,
/// honoured until [`LEGACY_RATE_UNTIL`]; `today` is `YYYY-MM-DD`).
pub fn tier_of(one_day_ready: bool, country: Option<&str>, before_march_2026: bool, today: &str) -> Tier {
    if one_day_ready {
        return Tier::OneDayReady;
    }
    // Unknown country: the worse, at each price, of outside the EU (7 / 10 %,
    // no VAT) and the EU at 27 % VAT: on a 1-cent minimum the EU's VAT costs
    // more (14 c nets 12.73 c against 13 c), on a dearer card outside the EU
    // does. A seller is never priced above what they net.
    let code = country.map(|code| code.trim().to_uppercase()).filter(|code| !code.is_empty());
    let legacy = before_march_2026 && today <= LEGACY_RATE_UNTIL;
    let Some(code) = code else {
        return if legacy { Tier::UnknownCountryBeforeMarch2026 } else { Tier::UnknownCountry };
    };
    let eu = EU_COUNTRIES.contains(&code.as_str());
    match (eu, legacy) {
        (true, true) => Tier::EuBeforeMarch2026,
        (true, false) => Tier::Eu,
        (false, true) => Tier::ExtraEuBeforeMarch2026,
        (false, false) => Tier::ExtraEu,
    }
}

/// Standard VAT rates of the EU member states (2026), basis points.
pub const EU_VAT_BPS: [(&str, i128); 27] = [
    ("AT", 2000), ("BE", 2100), ("BG", 2000), ("CY", 1900), ("CZ", 2100), ("DE", 1900), ("DK", 2500),
    ("EE", 2400), ("ES", 2100), ("FI", 2550), ("FR", 2000), ("GR", 2400), ("HR", 2500), ("HU", 2700),
    ("IE", 2300), ("IT", 2200), ("LT", 2100), ("LU", 1700), ("LV", 2100), ("MT", 1800), ("NL", 2100),
    ("PL", 2300), ("PT", 2300), ("RO", 2100), ("SE", 2500), ("SI", 2200), ("SK", 2300),
];

/// The VAT CardTrader (an Italian company) adds to a seller's commission: a
/// private EU seller pays their own country's rate (a Danish one: 25 %); a
/// VAT-registered business pays none (reverse charge; PeppeV / Flareon99, a
/// Danish business) unless it is Italian (22 %, a domestic sale; redshakkio);
/// a seller outside the EU pays none. An unknown
/// country pays none, with the outside-EU commission ([`tier_of`]): the
/// costliest pair.
pub fn vat_of(country: Option<&str>, business: bool) -> i128 {
    let Some(code) = country.map(|code| code.trim().to_uppercase()).filter(|code| !code.is_empty()) else {
        return 0;
    };
    let Some((_, rate)) = EU_VAT_BPS.iter().find(|(eu, _)| *eu == code) else {
        return 0;
    };
    match (business, code.as_str()) {
        (true, "IT") => *rate,
        (true, _) => 0,
        (false, _) => *rate,
    }
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Channel::Direct => "direct",
            Channel::Zero => "zero",
            Channel::Plan(Plan { tier: Tier::OneDayReady, .. }) => "1dr",
            Channel::Plan(Plan { zero, tier, .. }) => match (tier, zero) {
                (Tier::EuBeforeMarch2026, false) => "eu-pre2026-direct",
                (Tier::EuBeforeMarch2026, true) => "eu-pre2026-zero",
                (Tier::Eu, false) => "eu-direct",
                (Tier::Eu, true) => "eu-zero",
                (Tier::ExtraEuBeforeMarch2026, false) => "extra-eu-pre2026-direct",
                (Tier::ExtraEuBeforeMarch2026, true) => "extra-eu-pre2026-zero",
                (Tier::ExtraEu, false) => "extra-eu-direct",
                (Tier::ExtraEu, true) => "extra-eu-zero",
                (Tier::OneDayReady, _) => "1dr",
                (Tier::UnknownCountryBeforeMarch2026, false) => "nocountry-pre2026-direct",
                (Tier::UnknownCountryBeforeMarch2026, true) => "nocountry-pre2026-zero",
                (Tier::UnknownCountry, false) => "nocountry-direct",
                (Tier::UnknownCountry, true) => "nocountry-zero",
            },
        }
    }

    /// The channel as a listing stores it (`ctChannel`): [`as_str`], and for
    /// a seller's plan its VAT (`eu-pre2026-direct@2500`).
    pub fn code(self) -> String {
        match self {
            Channel::Plan(plan) => format!("{}@{}", self.as_str(), plan.vat_bps),
            _ => self.as_str().to_string(),
        }
    }

    /// [`code`] back (a listing's stored `ctChannel`); unknown is Zero. A plan
    /// without its VAT (written before 2026-10-22) is at Italy's 22 %.
    pub fn parse(code: &str) -> Channel {
        let (name, vat) = match code.trim().split_once('@') {
            Some((name, vat)) => (name, vat.trim().parse::<i128>().ok().filter(|v| (0..=MAX_VAT_BPS).contains(v)).unwrap_or(2_200)),
            None => (code.trim(), 2_200),
        };
        let plan = |zero, tier| Channel::Plan(Plan { zero, tier, vat_bps: vat });
        match name {
            "direct" => Channel::Direct,
            "1dr" => plan(false, Tier::OneDayReady),
            "eu-pre2026-direct" => plan(false, Tier::EuBeforeMarch2026),
            "eu-pre2026-zero" => plan(true, Tier::EuBeforeMarch2026),
            "eu-direct" => plan(false, Tier::Eu),
            "eu-zero" => plan(true, Tier::Eu),
            "extra-eu-pre2026-direct" => plan(false, Tier::ExtraEuBeforeMarch2026),
            "extra-eu-pre2026-zero" => plan(true, Tier::ExtraEuBeforeMarch2026),
            "extra-eu-direct" => plan(false, Tier::ExtraEu),
            "extra-eu-zero" => plan(true, Tier::ExtraEu),
            "nocountry-pre2026-direct" => plan(false, Tier::UnknownCountryBeforeMarch2026),
            "nocountry-pre2026-zero" => plan(true, Tier::UnknownCountryBeforeMarch2026),
            "nocountry-direct" => plan(false, Tier::UnknownCountry),
            "nocountry-zero" => plan(true, Tier::UnknownCountry),
            _ => Channel::Zero,
        }
    }

    /// Zero (hub) sales, at any tier.
    pub fn is_zero(self) -> bool {
        match self {
            Channel::Direct => false,
            Channel::Zero => true,
            Channel::Plan(plan) => plan.zero,
        }
    }
}

/// The commission before VAT on an ask, scaled: `max(min, ask × rate)`, in
/// 1 / `BPS` PKN. (Verified in `verus/ct_fees.rs` as `fee_bps`.)
pub fn fee_bps(ask_pkn: i128, rate_bps: i128, min_fee_pkn: i128) -> i128 {
    let pct = ask_pkn * rate_bps;
    let min = min_fee_pkn * BPS;
    if pct > min {
        pct
    } else {
        min
    }
}

/// What the seller nets on an ask, in 1 / `SCALE` PKN (may be negative for a
/// 1-cent ask). (Verified as `net_scaled`.)
pub fn net_scaled(ask_pkn: i128, rate_bps: i128, vat_bps: i128, min_fee_pkn: i128) -> i128 {
    ask_pkn * SCALE - fee_bps(ask_pkn, rate_bps, min_fee_pkn) * (BPS + vat_bps)
}

/// A scaled amount to whole PKN, half up (prices are digits only, D000014).
/// (Verified as `round_pkn`.)
pub fn round_pkn(scaled: i128) -> i128 {
    (scaled + SCALE / 2).div_euclid(SCALE)
}

/// Does an ask of `cents` net at least `price_pkn` once rounded? (Verified as `nets`.)
pub fn nets(cents: i128, price_pkn: i128, rate_bps: i128, vat_bps: i128, min_fee_pkn: i128) -> bool {
    round_pkn(net_scaled(cents * PKN_PER_CENT, rate_bps, vat_bps, min_fee_pkn)) >= price_pkn
}

/// The smallest whole-cent CardTrader ask that nets `price_pkn` (rounded),
/// for `price_pkn ≥ 1`. Starts at half the price (no smaller ask can net it:
/// net ≤ ask) and stops by `price/2 + 4` cents with rates ≤ 30 % and VAT
/// ≤ 50 %. (Verified as `gross_cents`: the result nets the price and the cent
/// below it does not.)
pub fn gross_cents(price_pkn: i128, rate_bps: i128, vat_bps: i128, min_fee_pkn: i128) -> i128 {
    let mut cents = if price_pkn / 2 > 1 { price_pkn / 2 } else { 1 };
    let bound = price_pkn + 4;
    while cents < bound && !nets(cents, price_pkn, rate_bps, vat_bps, min_fee_pkn) {
        cents += 1;
    }
    cents
}

/// The pricer's last step: a target in 1 / `SCALE` PKN to whole PKN (when
/// `whole`), never under the floor. (Verified as `floor_price`.)
pub fn floor_price(target_scaled: i128, whole: bool, floor_pkn_scaled: i128) -> i128 {
    let rounded = if whole { round_pkn(target_scaled) * SCALE } else { target_scaled };
    if rounded < floor_pkn_scaled {
        floor_pkn_scaled
    } else {
        rounded
    }
}

/// How the pricer rounds a target (`pricing::ROUNDINGS`: `none`, `integer`,
/// `down`, `up`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rounding {
    Exact,
    Nearest,
    Down,
    Up,
}

/// The pricer's last step for every rounding mode: a target in 1 / `SCALE`
/// PKN rounded to whole PKN (nearest, down or up) or kept exact, never under
/// the floor. `floor_price` is its nearest/exact case. (Verified as
/// `floor_price_rounded`: the result is at least the floor, and is either
/// the floor or the target rounded in that mode.)
pub fn floor_price_rounded(target_scaled: i128, rounding: Rounding, floor_pkn_scaled: i128) -> i128 {
    let rounded = match rounding {
        Rounding::Exact => target_scaled,
        Rounding::Nearest => round_pkn(target_scaled) * SCALE,
        Rounding::Down => target_scaled.div_euclid(SCALE) * SCALE,
        Rounding::Up => -(-target_scaled).div_euclid(SCALE) * SCALE,
    };
    if rounded < floor_pkn_scaled {
        floor_pkn_scaled
    } else {
        rounded
    }
}

/// CardTrader Safeguard, the buyer's fee per item on top of the ask, in euro
/// cents (VAT included), by the item price in cents.
pub fn safeguard_cents(ask_cents: i128) -> i128 {
    match ask_cents {
        i128::MIN..=25 => 9,
        26..=300 => 10,
        301..=500 => 11,
        501..=700 => 14,
        701..=1000 => 15,
        1001..=1500 => 21,
        1501..=2000 => 27,
        2001..=3000 => 40,
        3001..=4000 => 52,
        _ => 64,
    }
}

impl FeeRule {
    /// EU seller, subscription before March 2026, Italian VAT.
    pub const DEFAULT: FeeRule = FeeRule { direct_bps: 500, zero_bps: 700, vat_bps: 2_200, min_fee_pkn: 2 };

    pub fn from_env() -> Self {
        let read = |name: &str, default: i128, max: i128| {
            std::env::var(name)
                .ok()
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|pct| pct.is_finite() && *pct >= 0.0)
                .map(|pct| ((pct * 100.0).round() as i128).min(max))
                .unwrap_or(default)
        };
        let base = Self::DEFAULT;
        Self {
            direct_bps: read("CARDTRADER_FEE_DIRECT_PCT", base.direct_bps, MAX_RATE_BPS),
            zero_bps: read("CARDTRADER_FEE_ZERO_PCT", base.zero_bps, MAX_RATE_BPS),
            vat_bps: read("CARDTRADER_FEE_VAT_PCT", base.vat_bps, MAX_VAT_BPS),
            min_fee_pkn: base.min_fee_pkn,
        }
    }

    pub fn rate_bps(&self, channel: Channel) -> i128 {
        match channel {
            Channel::Direct => self.direct_bps,
            Channel::Zero => self.zero_bps,
            Channel::Plan(plan) => plan.tier.rate_bps(plan.zero),
        }
    }

    /// The VAT on the commission: the seller's own for a plan.
    pub fn vat_for(&self, channel: Channel) -> i128 {
        match channel {
            Channel::Plan(plan) => plan.vat_bps,
            _ => self.vat_bps,
        }
    }

    /// The (rate, VAT) pairs an ask is priced at: one, or for an unknown
    /// country two (outside the EU without VAT, the EU at 27 %), of which the
    /// seller nets the lower.
    fn pairs(&self, channel: Channel) -> ([(i128, i128); 2], usize) {
        if let Channel::Plan(plan) = channel {
            if let Some(eu) = plan.tier.eu_counterpart() {
                return ([(plan.tier.rate_bps(plan.zero), 0), (eu.rate_bps(plan.zero), MAX_EU_VAT_BPS)], 2);
            }
        }
        ([(self.rate_bps(channel), self.vat_for(channel)), (0, 0)], 1)
    }

    /// What the seller nets on an ask in whole PKN, scaled (the lower of the
    /// pairs).
    pub fn net_scaled_at(&self, ask_pkn: i128, channel: Channel) -> i128 {
        let (pairs, n) = self.pairs(channel);
        pairs[..n].iter().map(|(rate, vat)| net_scaled(ask_pkn, *rate, *vat, self.min_fee_pkn)).min().unwrap_or(0)
    }

    /// Whether an ask in whole cents nets a whole-PKN price (at every pair).
    pub fn nets_at(&self, cents: i128, price_pkn: i128, channel: Channel) -> bool {
        let (pairs, n) = self.pairs(channel);
        pairs[..n].iter().all(|(rate, vat)| nets(cents, price_pkn, *rate, *vat, self.min_fee_pkn))
    }

    /// The smallest whole-cent ask that nets a whole-PKN price: net grows with
    /// the ask, so it is the largest of the pairs' own gross-ups.
    pub fn gross_at(&self, price_pkn: i128, channel: Channel) -> i128 {
        let (pairs, n) = self.pairs(channel);
        pairs[..n].iter().map(|(rate, vat)| gross_cents(price_pkn, *rate, *vat, self.min_fee_pkn)).max().unwrap_or(0)
    }

    pub fn pct(&self, channel: Channel) -> f64 {
        self.rate_bps(channel) as f64 / 100.0
    }

    /// What a seller nets on an ask in PKN, to a hundredth of a PKN; `None`
    /// when it nets nothing (a 1-cent ask). Asks are whole PKN; a fractional
    /// one is rounded to the PKN first.
    pub fn net_pkn(&self, ask_pkn: f64, channel: Channel) -> Option<f64> {
        if !(ask_pkn.is_finite() && ask_pkn > 0.0 && ask_pkn <= MAX_ASK_PKN as f64) {
            return None;
        }
        let ask = ask_pkn.round() as i128;
        let net = self.net_scaled_at(ask, channel);
        (net > 0).then(|| (net as f64 / SCALE as f64 * 100.0).round() / 100.0)
    }

    /// [`net_pkn`] in euro cents (not rounded).
    pub fn net_cents(&self, ask_cents: f64, channel: Channel) -> Option<f64> {
        if !(ask_cents.is_finite() && ask_cents > 0.0 && ask_cents * 2.0 <= MAX_ASK_PKN as f64) {
            return None;
        }
        let ask = (ask_cents * PKN_PER_CENT as f64).round() as i128;
        let net = self.net_scaled_at(ask, channel);
        (net > 0).then(|| net as f64 / SCALE as f64 / PKN_PER_CENT as f64)
    }

    /// The CardTrader ask, in whole euro cents, that nets a Pokoin price.
    pub fn gross_cents(&self, price_pkn: f64, channel: Channel) -> Option<i128> {
        // Prices are whole PKN; under 1 PKN there is no price to list.
        if !(price_pkn.is_finite() && price_pkn >= 1.0 && price_pkn <= MAX_PRICE_PKN as f64) {
            return None;
        }
        Some(self.gross_at(price_pkn.round() as i128, channel))
    }

    /// [`gross_cents`] in euro, for a CardTrader write.
    pub fn gross_eur(&self, price_pkn: f64, channel: Channel) -> Option<f64> {
        self.gross_cents(price_pkn, channel).map(|cents| cents as f64 / 100.0)
    }

    /// One price worked through, for reports and tooltips: the CardTrader ask
    /// that nets `price_pkn`, the commission with VAT, what the seller nets and
    /// what the buyer pays with Safeguard (cents).
    pub fn breakdown(&self, price_pkn: f64, channel: Channel) -> Option<serde_json::Value> {
        let cents = self.gross_cents(price_pkn, channel)?;
        let ask = cents * PKN_PER_CENT;
        let net = self.net_scaled_at(ask, channel);
        let fee = ask * SCALE - net;
        let to_cents = |scaled: i128| (scaled as f64 / SCALE as f64 / PKN_PER_CENT as f64 * 10_000.0).round() / 10_000.0;
        Some(serde_json::json!({
            "pricePkn": price_pkn.round(),
            "askCents": cents,
            "feeCents": to_cents(fee),
            "netCents": to_cents(net),
            "netPkn": (net as f64 / SCALE as f64 * 100.0).round() / 100.0,
            "buyerPaysCents": cents + safeguard_cents(cents),
            "channel": channel.as_str(),
        }))
    }

    /// The rule as the price check reports it (`ctFee`).
    pub fn describe(&self, channel: Channel) -> serde_json::Value {
        serde_json::json!({
            "pct": self.pct(channel),
            "vatPct": self.vat_for(channel) as f64 / 100.0,
            "minCents": self.min_fee_pkn as f64 / PKN_PER_CENT as f64,
            "channel": channel.as_str(),
        })
    }
}

/// The channel a connected seller's own CardTrader sales pay: CardTrader
/// Zero for an account that can sell through the hub (`can_sell_via_hub`),
/// direct otherwise. `stored` is the flag in the `/info` user Pokoin keeps as
/// `metadata.user` on the integration (absent on every account connected so
/// far: CardTrader's `/info` user carries only id, email and username);
/// `book` is the flag CardTrader prints on the seller's own offers in the
/// daily market book. Unknown is Zero, the higher rate, so a seller is never
/// priced above what they net.
pub fn channel_from(stored: Option<bool>, book: Option<bool>) -> Channel {
    match stored.or(book) {
        Some(false) => Channel::Direct,
        _ => Channel::Zero,
    }
}

fn flag(value: Option<&serde_json::Value>) -> Option<bool> {
    match value? {
        serde_json::Value::Bool(flag) => Some(*flag),
        serde_json::Value::String(text) if text == "true" || text == "false" => Some(text == "true"),
        _ => None,
    }
}

/// [`channel_from`] with only the stored flag (no database at hand).
pub fn seller_channel(integration_data: &serde_json::Value) -> Channel {
    let zero = channel_from(flag(integration_data.pointer("/metadata/user/can_sell_via_hub")), None) == Channel::Zero;
    plan_for(integration_data, zero, None)
}

/// The seller's own offers in the market book of the last week, by their
/// CardTrader user id: whether CardTrader lets them sell through Zero.
pub const SELLER_HUB_SQL: &str = "
    select bool_or(raw_metadata->'user'->>'can_sell_via_hub' = 'true') as hub, count(*)::int as offers,
           max(coalesce(nullif(raw_metadata->'user'->>'country_code', ''), seller_country)) as country
    from public.cardtrader_market_listing_snapshots
    where seller_account_id = $1 and last_seen_at >= now() - interval '7 days'";

/// Whether the seller's CardTrader subscription predates March 2026: the
/// integration's `metadata.feeEra` (`before-2026-03` or `current`), set when
/// the seller confirms it, else `CARDTRADER_FEE_ERA`, else `current`, the
/// higher rate, so a seller is never priced above what they net. Nothing
/// CardTrader returns (`/info`, the market book) says when an account opened.
/// CardTrader user ids whose sellers confirmed a subscription from before
/// March 2026 (2026-10-21: PeppeV / Flareon99 595699, redshakkio 180405).
/// `CARDTRADER_FEE_PRE2026_USERS` (comma-separated ids) adds more.
pub const PRE_MARCH_2026_USERS: [&str; 2] = ["595699", "180405"];

pub fn before_march_2026(integration_data: &serde_json::Value) -> bool {
    let user = ct_user_id(integration_data);
    let listed = std::env::var("CARDTRADER_FEE_PRE2026_USERS").unwrap_or_default();
    if !user.is_empty() && (PRE_MARCH_2026_USERS.contains(&user.as_str()) || listed.split(',').any(|id| id.trim() == user)) {
        return true;
    }
    let stored = integration_data.pointer("/metadata/feeEra").and_then(serde_json::Value::as_str).map(str::trim).unwrap_or("");
    let era = if stored.is_empty() { std::env::var("CARDTRADER_FEE_ERA").unwrap_or_default() } else { stored.to_string() };
    era.trim() == "before-2026-03"
}

fn today() -> String {
    crate::time_util::utc_day_key_from_ms(crate::time_util::now_ms())
}

/// A VAT-registered business: only the integration's `metadata.vatRegistered`
/// (`job cardtrader-fee-profile --vat-registered=true`). Unknown is private,
/// the costlier case: a private seller pays VAT, a business mostly does not.
/// CardTrader's `pro` account type is not proof of a VAT number.
pub fn vat_registered(integration_data: &serde_json::Value) -> bool {
    flag(integration_data.pointer("/metadata/vatRegistered")).unwrap_or(false)
}

fn plan_for(integration_data: &serde_json::Value, zero: bool, country: Option<&str>) -> Channel {
    let one_day_ready = integration_data.pointer("/metadata/oneDayReady") == Some(&serde_json::Value::Bool(true));
    let stored = integration_data
        .pointer("/metadata/country")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|code| !code.is_empty());
    let country = country.or(stored);
    Channel::Plan(Plan {
        zero,
        tier: tier_of(one_day_ready, country, before_march_2026(integration_data), &today()),
        vat_bps: vat_of(country, vat_registered(integration_data)),
    })
}

fn ct_user_id(integration_data: &serde_json::Value) -> String {
    match integration_data.pointer("/metadata/user/id") {
        Some(serde_json::Value::String(id)) => id.trim().to_string(),
        Some(serde_json::Value::Number(id)) => id.to_string(),
        _ => String::new(),
    }
}

/// The channel of a connected seller: the stored flag, else the market book
/// (redshakkio, CardTrader user 180405, is a Zero seller there; PeppeV,
/// 595699, is not), else Zero.
pub async fn resolve_seller_channel(db: &crate::db::DbPools, integration_data: &serde_json::Value) -> Channel {
    match db.read("pokemon").await {
        Ok(pool) => resolve_seller_channel_pool(&pool, integration_data).await,
        Err(_) => plan_for(integration_data, channel_from(flag(integration_data.pointer("/metadata/user/can_sell_via_hub")), None) == Channel::Zero, None),
    }
}

/// [`resolve_seller_channel`] on a pool of the shared database (the outbox,
/// Scan Connect).
pub async fn resolve_seller_channel_pool(pool: &sqlx::PgPool, integration_data: &serde_json::Value) -> Channel {
    let stored = flag(integration_data.pointer("/metadata/user/can_sell_via_hub"));
    let id = ct_user_id(integration_data);
    let (book, country) = if id.is_empty() {
        (None, None)
    } else {
        match sqlx::query_as::<_, (Option<bool>, i32, Option<String>)>(SELLER_HUB_SQL).bind(&id).fetch_one(pool).await {
            Ok((hub, offers, country)) => ((offers > 0).then_some(hub == Some(true)), country),
            Err(error) => {
                tracing::warn!(%error, "seller channel: market book unavailable");
                (None, None)
            }
        }
    };
    let zero = channel_from(stored, book) == Channel::Zero;
    plan_for(integration_data, zero, country.as_deref())
}

pub fn seller_ct_account_id(integration_data: &serde_json::Value) -> Option<String> {
    let id = ct_user_id(integration_data);
    (!id.is_empty()).then_some(id)
}

/// Cached CardTrader integration profile for a connected seller: their fee
/// channel plus their CardTrader account id (so the pricer can exclude the
/// seller's own CardTrader listings from market floors).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SellerCtProfile {
    pub channel: Channel,
    pub account_id: Option<String>,
}

/// A connected seller's CardTrader fee channel and account id by uid, cached
/// for an hour per process (the price check asks on every page).
pub async fn seller_ct_profile_cached(
    firestore: &dyn crate::firebase::FirestoreStore,
    db: &crate::db::DbPools,
    uid: &str,
) -> Option<SellerCtProfile> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    type ProfileCache = HashMap<String, (Option<SellerCtProfile>, Instant)>;
    static CACHE: LazyLock<Mutex<ProfileCache>> = LazyLock::new(Default::default);
    if uid.is_empty() {
        return None;
    }
    if let Some((profile, at)) = CACHE.lock().ok().and_then(|cache| cache.get(uid).cloned()) {
        if at.elapsed() < Duration::from_secs(3_600) {
            return profile;
        }
    }
    let profile = match crate::cardtrader::integration::read_integration_doc(firestore, uid).await {
        Ok(doc)
            if crate::cardtrader::integration::safe_status_from_doc(&doc)["connected"] == true =>
        {
            Some(SellerCtProfile {
                channel: resolve_seller_channel(db, &doc.data).await,
                account_id: seller_ct_account_id(&doc.data),
            })
        }
        _ => None,
    };
    if let Ok(mut cache) = CACHE.lock() {
        cache.insert(uid.to_string(), (profile.clone(), Instant::now()));
    }
    profile
}

/// A connected seller's channel by uid, cached for an hour per process (the
/// price check asks on every page).
pub async fn seller_channel_cached(
    firestore: &dyn crate::firebase::FirestoreStore,
    db: &crate::db::DbPools,
    uid: &str,
) -> Option<Channel> {
    seller_ct_profile_cached(firestore, db, uid)
        .await
        .map(|profile| profile.channel)
}

/// The rule of this process (read once from the environment).
pub fn rule() -> FeeRule {
    static RULE: LazyLock<FeeRule> = LazyLock::new(FeeRule::from_env);
    *RULE
}

/// CardTrader sellers park unavailable/draft listings at €10,000.00 (which lands
/// around €10,000.64–€10,001.64 with CardTrader Zero hub fees) or at absurd
/// values at or above €99,999 (€100,000.64, €250k+, €1,000,000.64). Legitimate
/// high-end grails sit between €11,000 and €55,000, so filter the €10k
/// placeholder band and values at or above €99,999 specifically rather than a
/// flat €10,000 ceiling.
pub const PLACEHOLDER_10K_MIN_EUR_CENTS: i64 = 999_900;
pub const PLACEHOLDER_10K_MAX_EUR_CENTS: i64 = 1_000_500;
pub const PLACEHOLDER_ABSURD_MIN_EUR_CENTS: i64 = 9_999_900;
pub const PLACEHOLDER_10K_MIN_PKN: f64 = 1_999_800.0;
pub const PLACEHOLDER_10K_MAX_PKN: f64 = 2_001_000.0;
pub const PLACEHOLDER_ABSURD_MIN_PKN: f64 = 19_999_800.0;

pub fn is_placeholder_eur_cents(eur_cents: i64) -> bool {
    (PLACEHOLDER_10K_MIN_EUR_CENTS..=PLACEHOLDER_10K_MAX_EUR_CENTS).contains(&eur_cents)
        || eur_cents >= PLACEHOLDER_ABSURD_MIN_EUR_CENTS
}

pub fn is_placeholder_eur(eur: f64) -> bool {
    if !eur.is_finite() || eur <= 0.0 {
        return false;
    }
    if eur >= 99_999.0 {
        return true;
    }
    is_placeholder_eur_cents((eur * 100.0).round() as i64)
}

pub fn is_placeholder_pkn(pkn: f64) -> bool {
    pkn.is_finite()
        && ((PLACEHOLDER_10K_MIN_PKN..=PLACEHOLDER_10K_MAX_PKN).contains(&pkn)
            || pkn >= PLACEHOLDER_ABSURD_MIN_PKN)
}

pub fn sql_not_placeholder_pkn(expr: &str) -> String {
    format!("not ((({expr}) between 1999800 and 2001000) or ({expr}) >= 19999800)")
}

pub fn sql_not_placeholder_eur(expr: &str) -> String {
    format!("not ((({expr}) between 9999 and 10005) or ({expr}) >= 99999)")
}

#[cfg(test)]
mod placeholder_tests {
    use super::*;

    #[test]
    fn filters_cardtrader_10k_and_absurd_placeholders_only() {
        for cents in [
            999_900,
            999_964,
            1_000_000,
            1_000_061,
            1_000_064,
            1_000_164,
            1_000_500,
            9_999_900,
            10_000_064,
            100_000_064,
        ] {
            assert!(
                is_placeholder_eur_cents(cents),
                "expected placeholder for {cents} cents"
            );
            assert!(
                is_placeholder_eur(cents as f64 / 100.0),
                "expected placeholder for {cents} cents as eur"
            );
            assert!(
                is_placeholder_pkn((cents * 2) as f64),
                "expected placeholder for {} pkn",
                cents * 2
            );
        }
        // Legitimate cards & grails stay untouched.
        for cents in [
            10, 1_420, 99_900, 999_800, 1_054_900, 1_500_000, 2_500_000, 5_500_000,
        ] {
            assert!(
                !is_placeholder_eur_cents(cents),
                "unexpected placeholder for {cents} cents"
            );
            assert!(
                !is_placeholder_eur(cents as f64 / 100.0),
                "unexpected placeholder for {cents} cents as eur"
            );
            assert!(
                !is_placeholder_pkn((cents * 2) as f64),
                "unexpected placeholder for {} pkn",
                cents * 2
            );
        }
    }
}
