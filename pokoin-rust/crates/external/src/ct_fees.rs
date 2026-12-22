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
    /// Unknown tier, subscription before March 2026. Use the higher base.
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
            (Tier::UnknownCountryBeforeMarch2026, zero) => {
                Tier::ExtraEuBeforeMarch2026.rate_bps(zero)
            }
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
    "AT", "BE", "BG", "CY", "CZ", "DE", "DK", "EE", "ES", "FI", "FR", "GR", "HR", "HU", "IE", "IT",
    "LT", "LU", "LV", "MT", "NL", "PL", "PT", "RO", "SE", "SI", "SK",
];

/// The tier of a seller: 1-Day Ready, else by country (unknown is outside the
/// EU, the higher rate) and by when the subscription started (`before_march_2026`,
/// honoured until [`LEGACY_RATE_UNTIL`]; `today` is `YYYY-MM-DD`).
pub fn tier_of(
    one_day_ready: bool,
    country: Option<&str>,
    before_march_2026: bool,
    today: &str,
) -> Tier {
    if one_day_ready {
        return Tier::OneDayReady;
    }
    // Unknown tier retains the higher base commission.
    let code = country
        .map(|code| code.trim().to_uppercase())
        .filter(|code| !code.is_empty());
    let legacy = before_march_2026 && today <= LEGACY_RATE_UNTIL;
    let Some(code) = code else {
        return if legacy {
            Tier::UnknownCountryBeforeMarch2026
        } else {
            Tier::UnknownCountry
        };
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
    ("AT", 2000),
    ("BE", 2100),
    ("BG", 2000),
    ("CY", 1900),
    ("CZ", 2100),
    ("DE", 1900),
    ("DK", 2500),
    ("EE", 2400),
    ("ES", 2100),
    ("FI", 2550),
    ("FR", 2000),
    ("GR", 2400),
    ("HR", 2500),
    ("HU", 2700),
    ("IE", 2300),
    ("IT", 2200),
    ("LT", 2100),
    ("LU", 1700),
    ("LV", 2100),
    ("MT", 1800),
    ("NL", 2100),
    ("PL", 2300),
    ("PT", 2300),
    ("RO", 2100),
    ("SE", 2500),
    ("SI", 2200),
    ("SK", 2300),
];

/// Pricing allowance on the commission. Missing or unsupported Pokoin
/// profile countries use the highest rate in our EU table.
pub fn vat_of(country: Option<&str>) -> i128 {
    let code = country.unwrap_or_default().trim();
    EU_VAT_BPS
        .iter()
        .find(|(eu, _)| eu.eq_ignore_ascii_case(code))
        .map_or(MAX_EU_VAT_BPS, |(_, rate)| *rate)
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Channel::Direct => "direct",
            Channel::Zero => "zero",
            Channel::Plan(Plan {
                tier: Tier::OneDayReady,
                ..
            }) => "1dr",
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
            Some((name, vat)) => (
                name,
                vat.trim()
                    .parse::<i128>()
                    .ok()
                    .filter(|v| (0..=MAX_VAT_BPS).contains(v))
                    .unwrap_or(2_200),
            ),
            None => (code.trim(), 2_200),
        };
        let plan = |zero, tier| {
            Channel::Plan(Plan {
                zero,
                tier,
                vat_bps: vat,
            })
        };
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
pub fn nets(
    cents: i128,
    price_pkn: i128,
    rate_bps: i128,
    vat_bps: i128,
    min_fee_pkn: i128,
) -> bool {
    round_pkn(net_scaled(
        cents * PKN_PER_CENT,
        rate_bps,
        vat_bps,
        min_fee_pkn,
    )) >= price_pkn
}

/// An ask this many cents provably nets `price_pkn`: a cent adds
/// `2 · (SCALE − rate · (BPS + vat))` to the net before the minimum fee, so
/// covering `price · SCALE` plus the whole minimum-fee term is enough. `None`
/// when a cent adds nothing, i.e. the pair takes at least half of every ask — no
/// gross-up exists then, and no bound may be claimed.
fn gross_bound(price_pkn: i128, rate_bps: i128, vat_bps: i128, min_fee_pkn: i128) -> Option<i128> {
    let per_cent = 2 * (SCALE - rate_bps * (BPS + vat_bps));
    if per_cent <= 0 {
        return None;
    }
    let need = price_pkn * SCALE + min_fee_pkn * BPS * (BPS + vat_bps);
    Some((need + per_cent - 1) / per_cent)
}

/// The smallest whole-cent CardTrader ask that nets `price_pkn` (rounded), for
/// `price_pkn ≥ 1`, or `None` when no ask nets it.
///
/// `nets` is monotone in the ask within the validated rate bounds, so the answer
/// is the first cent that passes, and a binary search over `gross_bound`'s provable
/// ceiling finds it exactly. The old linear scan stopped at `price + 4`
/// and returned that ceiling even though it did not net the price, which silently
/// under-netted (and let the pricer ratchet its own ask down). (Verified as
/// `gross_cents`: the result nets the price and the cent below it does not.)
pub fn gross_cents(
    price_pkn: i128,
    rate_bps: i128,
    vat_bps: i128,
    min_fee_pkn: i128,
) -> Option<i128> {
    let mut hi = gross_bound(price_pkn, rate_bps, vat_bps, min_fee_pkn)?;
    let mut lo = 1_i128;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if nets(mid, price_pkn, rate_bps, vat_bps, min_fee_pkn) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    nets(lo, price_pkn, rate_bps, vat_bps, min_fee_pkn).then_some(lo)
}

/// The pricer's last step: a target in 1 / `SCALE` PKN to whole PKN (when
/// `whole`), never under the floor. (Verified as `floor_price`.)
pub fn floor_price(target_scaled: i128, whole: bool, floor_pkn_scaled: i128) -> i128 {
    let rounded = if whole {
        round_pkn(target_scaled) * SCALE
    } else {
        target_scaled
    };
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
pub fn floor_price_rounded(
    target_scaled: i128,
    rounding: Rounding,
    floor_pkn_scaled: i128,
) -> i128 {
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

/// Strip CardTrader's buyer-facing Safeguard fee from a `/marketplace/products`
/// buyer total in euro cents to recover the seller's underlying ask in cents.
///
/// CardTrader's public `/api/v2/marketplace/products` API (which feeds
/// `cardtrader_market_listing_snapshots`, PKP3 price files, and
/// `cardtrader_facet_prices`) returns `ask + safeguard_cents(ask)` for every
/// offer, whereas `POST/PUT /products` and `/products/export` take the seller
/// ask without Safeguard. For every `ask >= 1`,
/// `strip_safeguard_cents(ask + safeguard_cents(ask)) == ask`. For rare
/// FX-rounded totals in a tier-boundary gap (e.g. 2028..=2040), returns the
/// largest seller ask whose buyer-facing total does not exceed `buyer_cents`.
pub fn strip_safeguard_cents(buyer_cents: i128) -> i128 {
    if buyer_cents <= 10 {
        return 1;
    }
    match buyer_cents {
        ..=34 => buyer_cents - 9,
        35 => 25,
        36..=310 => buyer_cents - 10,
        311 => 300,
        312..=511 => buyer_cents - 11,
        512..=514 => 500,
        515..=714 => buyer_cents - 14,
        715 => 700,
        716..=1015 => buyer_cents - 15,
        1016..=1021 => 1000,
        1022..=1521 => buyer_cents - 21,
        1522..=1527 => 1500,
        1528..=2027 => buyer_cents - 27,
        2028..=2040 => 2000,
        2041..=3040 => buyer_cents - 40,
        3041..=3052 => 3000,
        3053..=4052 => buyer_cents - 52,
        4053..=4064 => 4000,
        _ => buyer_cents - 64,
    }
}

/// Strip CardTrader's buyer-facing Safeguard fee from a marketplace price in
/// PKN (2 PKN = 1 euro cent), returning the seller's underlying ask in PKN.
pub fn strip_safeguard_pkn(buyer_pkn: f64) -> f64 {
    if !(buyer_pkn.is_finite() && buyer_pkn > 0.0) {
        return buyer_pkn;
    }
    let buyer_cents = (buyer_pkn / PKN_PER_CENT as f64).round() as i128;
    (strip_safeguard_cents(buyer_cents) * PKN_PER_CENT) as f64
}

impl FeeRule {
    /// EU seller, subscription before March 2026, Italian VAT.
    pub const DEFAULT: FeeRule = FeeRule {
        direct_bps: 500,
        zero_bps: 700,
        vat_bps: 2_200,
        min_fee_pkn: 2,
    };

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
    /// country two (both tiers with the profile VAT), of which the
    /// seller nets the lower.
    fn pairs(&self, channel: Channel) -> ([(i128, i128); 2], usize) {
        if let Channel::Plan(plan) = channel {
            if let Some(eu) = plan.tier.eu_counterpart() {
                return (
                    [
                        (plan.tier.rate_bps(plan.zero), plan.vat_bps),
                        (eu.rate_bps(plan.zero), plan.vat_bps),
                    ],
                    2,
                );
            }
        }
        ([(self.rate_bps(channel), self.vat_for(channel)), (0, 0)], 1)
    }

    /// What the seller nets on an ask in whole PKN, scaled (the lower of the
    /// pairs).
    pub fn net_scaled_at(&self, ask_pkn: i128, channel: Channel) -> i128 {
        let (pairs, n) = self.pairs(channel);
        pairs[..n]
            .iter()
            .map(|(rate, vat)| net_scaled(ask_pkn, *rate, *vat, self.min_fee_pkn))
            .min()
            .unwrap_or(0)
    }

    /// Whether an ask in whole cents nets a whole-PKN price (at every pair).
    pub fn nets_at(&self, cents: i128, price_pkn: i128, channel: Channel) -> bool {
        let (pairs, n) = self.pairs(channel);
        pairs[..n]
            .iter()
            .all(|(rate, vat)| nets(cents, price_pkn, *rate, *vat, self.min_fee_pkn))
    }

    /// The smallest whole-cent ask that nets a whole-PKN price: net grows with
    /// the ask, so it is the largest of the pairs' own gross-ups — and `None`
    /// when any pair has no gross-up at all, because that pair would under-net.
    pub fn gross_at(&self, price_pkn: i128, channel: Channel) -> Option<i128> {
        let (pairs, n) = self.pairs(channel);
        let mut gross: Option<i128> = None;
        for (rate, vat) in &pairs[..n] {
            let cents = gross_cents(price_pkn, *rate, *vat, self.min_fee_pkn)?;
            gross = Some(gross.map_or(cents, |ask| ask.max(cents)));
        }
        gross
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

    /// The largest whole-PKN Pokoin price whose CardTrader ask does not exceed
    /// `target_ask` PKN.
    ///
    /// A `feeExclusive: false` rule reads the competitor's *ask*, while
    /// `price_pkn` is what the seller *nets* and [`gross_at`] grosses the
    /// commission back up on the push — so an ask stored as a price lists the
    /// card at or above the competitor it was meant to undercut.
    pub fn net_ask(&self, target_ask: f64, channel: Channel) -> Option<f64> {
        if !(target_ask.is_finite() && target_ask >= 1.0 && target_ask <= MAX_ASK_PKN as f64) {
            return None;
        }
        let ask = target_ask.floor() as i128;
        let net = self.net_scaled_at(ask, channel);
        if net <= 0 {
            return None;
        }
        // The exact net of `ask` is not a whole PKN, and rounding it down is not
        // always enough: `gross_at` of the price under it can still clear `ask`
        // when the fee sits at its 2-PKN minimum.
        let mut price = (net as f64 / SCALE as f64).floor() as i128;
        while price >= 1
            && self
                .gross_at(price, channel)
                .is_none_or(|cents| cents * PKN_PER_CENT > ask)
        {
            price -= 1;
        }
        (price >= 1).then_some(price as f64)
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

    /// The CardTrader ask, in whole euro cents, that nets a Pokoin price;
    /// `None` when the price is unusable or no ask nets it.
    pub fn gross_cents(&self, price_pkn: f64, channel: Channel) -> Option<i128> {
        // Prices are whole PKN; under 1 PKN there is no price to list.
        if !(price_pkn.is_finite() && price_pkn >= 1.0 && price_pkn <= MAX_PRICE_PKN as f64) {
            return None;
        }
        self.gross_at(price_pkn.round() as i128, channel)
    }

    /// [`gross_cents`] in euro, for a CardTrader write.
    pub fn gross_eur(&self, price_pkn: f64, channel: Channel) -> Option<f64> {
        self.gross_cents(price_pkn, channel)
            .map(|cents| cents as f64 / 100.0)
    }

    /// One price worked through, for reports and tooltips: the CardTrader ask
    /// that nets `price_pkn`, the commission with VAT, what the seller nets and
    /// what the buyer pays with Safeguard (cents).
    pub fn breakdown(&self, price_pkn: f64, channel: Channel) -> Option<serde_json::Value> {
        let cents = self.gross_cents(price_pkn, channel)?;
        let ask = cents * PKN_PER_CENT;
        let net = self.net_scaled_at(ask, channel);
        let fee = ask * SCALE - net;
        let to_cents = |scaled: i128| {
            (scaled as f64 / SCALE as f64 / PKN_PER_CENT as f64 * 10_000.0).round() / 10_000.0
        };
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

/// CardTrader's country determines the subscription tier when the seller
/// has recent offers. It never supplies the VAT rate.
const SELLER_COUNTRY_SQL: &str = "
    select max(coalesce(nullif(raw_metadata->'user'->>'country_code', ''), seller_country))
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
    if !user.is_empty()
        && (PRE_MARCH_2026_USERS.contains(&user.as_str())
            || listed.split(',').any(|id| id.trim() == user))
    {
        return true;
    }
    let stored = integration_data
        .pointer("/metadata/feeEra")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let era = if stored.is_empty() {
        std::env::var("CARDTRADER_FEE_ERA").unwrap_or_default()
    } else {
        stored.to_string()
    };
    era.trim() == "before-2026-03"
}

fn today() -> String {
    crate::time_util::utc_day_key_from_ms(crate::time_util::now_ms())
}

/// Use Zero for connected sellers even when CardTrader reports Direct.
/// The VAT allowance is independent of the integration's registration flag.
fn plan_for(data: &serde_json::Value, book_country: Option<&str>, date: &str) -> Channel {
    let one_day_ready =
        data.pointer("/metadata/oneDayReady") == Some(&serde_json::Value::Bool(true));
    let profile = data
        .get("pokoinShipFromCountry")
        .and_then(serde_json::Value::as_str);
    let country = [
        book_country,
        data.pointer("/metadata/country")
            .and_then(serde_json::Value::as_str),
        profile,
    ]
    .into_iter()
    .flatten()
    .map(str::trim)
    .find(|code| {
        code.len() == 2
            && code.bytes().all(|b| b.is_ascii_alphabetic())
            && !code.eq_ignore_ascii_case("EU")
    });
    Channel::Plan(Plan {
        zero: !one_day_ready,
        tier: tier_of(one_day_ready, country, before_march_2026(data), date),
        vat_bps: vat_of(profile),
    })
}

pub fn seller_channel(data: &serde_json::Value) -> Channel {
    plan_for(data, None, &today())
}

fn ct_user_id(integration_data: &serde_json::Value) -> String {
    match integration_data.pointer("/metadata/user/id") {
        Some(serde_json::Value::String(id)) => id.trim().to_string(),
        Some(serde_json::Value::Number(id)) => id.to_string(),
        _ => String::new(),
    }
}

/// Resolve the tier for a pricing document loaded with read_pricing_doc.
pub async fn resolve_seller_channel(db: &crate::db::DbPools, data: &serde_json::Value) -> Channel {
    match db.read("pokemon").await {
        Ok(pool) => resolve_seller_channel_pool(&pool, data).await,
        Err(_) => seller_channel(data),
    }
}

pub async fn resolve_seller_channel_pool(pool: &sqlx::PgPool, data: &serde_json::Value) -> Channel {
    let id = ct_user_id(data);
    if id.is_empty() {
        return seller_channel(data);
    }
    let country = sqlx::query_scalar::<_, Option<String>>(SELLER_COUNTRY_SQL)
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "seller tier: market book unavailable");
            None
        });
    plan_for(data, country.as_deref(), &today())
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
    let profile = match crate::cardtrader::integration::read_pricing_doc(firestore, uid).await {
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

#[cfg(test)]
mod profile_vat_tests {
    use super::*;
    use crate::cardtrader::integration;
    use crate::firebase::MemoryFirestore;
    use serde_json::json;

    #[tokio::test]
    async fn marowak_uses_profile_vat_on_zero_even_for_direct_registered_sellers() {
        let fs = MemoryFirestore::new();
        let data = json!({"metadata": {
            "user": {"can_sell_via_hub": false},
            "country": "IT", "feeEra": "before-2026-03", "vatRegistered": true
        }});
        fs.seed(
            integration::COLLECTION,
            &integration::integration_doc_id("seller"),
            data.clone(),
        )
        .await;
        for (profile, vat, cents) in [
            (json!({}), 2700, 883),
            (json!({"shipFromCountry": " dk "}), 2500, 882),
            (json!({"ship_from_country": "IT"}), 2200, 880),
            (json!({"shipFromCountry": "XX"}), 2700, 883),
        ] {
            fs.seed("users", "seller", profile).await;
            let doc = integration::read_pricing_doc(&fs, "seller").await.unwrap();
            let channel = plan_for(&doc.data, Some("IT"), "2026-12-19");
            assert_eq!(channel.code(), format!("eu-pre2026-zero@{vat}"));
            assert_eq!(FeeRule::DEFAULT.gross_cents(1609.0, channel), Some(cents));
            assert_eq!(Channel::parse(&channel.code()), channel);
        }
        let stored = integration::read_integration_doc(&fs, "seller")
            .await
            .unwrap();
        assert_eq!(stored.data, data);
    }

    #[test]
    fn keeps_subscription_tiers_and_applies_maximum_when_missing() {
        let data = json!({"metadata": {"feeEra": "current"}});
        assert_eq!(
            plan_for(&data, Some("DK"), "2027-01-01").code(),
            "eu-zero@2700"
        );
        assert_eq!(
            plan_for(&data, Some("US"), "2027-01-01").code(),
            "extra-eu-zero@2700"
        );
        let unknown = plan_for(&data, None, "2027-01-01");
        assert_eq!(FeeRule::DEFAULT.net_scaled_at(2000, unknown), 1746 * SCALE);
        assert_eq!(
            EU_VAT_BPS.iter().map(|(_, rate)| *rate).max(),
            Some(MAX_EU_VAT_BPS)
        );
    }

    #[test]
    fn strip_safeguard_inverts_every_ask_and_handles_boundary_gaps() {
        for ask in 1..=50_000i128 {
            let buyer = ask + safeguard_cents(ask);
            assert_eq!(
                strip_safeguard_cents(buyer),
                ask,
                "exact inverse for ask={ask}c buyer={buyer}c"
            );
        }
        for buyer in 10..=5_000i128 {
            let ask = strip_safeguard_cents(buyer);
            assert!(ask >= 1);
            assert!(
                ask + safeguard_cents(ask) <= buyer,
                "buyer={buyer} ask={ask}"
            );
            assert!(
                (ask + 1) + safeguard_cents(ask + 1) > buyer,
                "buyer={buyer} ask={ask} must be maximal"
            );
        }
        // Live CardTrader example: PimpiTCG €22.40 buyer-facing -> €22.00 seller ask.
        assert_eq!(strip_safeguard_cents(2240), 2200);
        assert_eq!(strip_safeguard_pkn(4480.0), 4400.0);
        // Under €0.10 clamps safely to 1 cent (2 PKN), never 0 or negative.
        assert_eq!(strip_safeguard_cents(9), 1);
        assert_eq!(strip_safeguard_pkn(18.0), 2.0);
    }
}

#[cfg(test)]
mod gross_up_tests {
    use super::*;

    /// Every channel shape a listing can carry, at the VAT extremes.
    fn channels() -> Vec<Channel> {
        let names = [
            "direct",
            "zero",
            "1dr",
            "eu-pre2026-direct",
            "eu-pre2026-zero",
            "eu-direct",
            "eu-zero",
            "extra-eu-pre2026-direct",
            "extra-eu-pre2026-zero",
            "extra-eu-direct",
            "extra-eu-zero",
            "nocountry-pre2026-direct",
            "nocountry-pre2026-zero",
            "nocountry-direct",
            "nocountry-zero",
        ];
        let mut out = vec![Channel::Direct, Channel::Zero];
        for name in names {
            for vat in [0, 1700, MAX_EU_VAT_BPS, MAX_VAT_BPS] {
                let channel = Channel::parse(&format!("{name}@{vat}"));
                assert_eq!(
                    Channel::parse(&channel.code()),
                    channel,
                    "{name}@{vat} round-trips"
                );
                out.push(channel);
            }
        }
        out
    }

    /// The gross-up table over the whole price range: the ask nets the price at
    /// every rate pair, no smaller cent does, and an ask is never below the price
    /// it has to survive.
    #[test]
    fn every_channel_grosses_up_to_an_ask_that_nets_the_price() {
        let prices: Vec<i128> = (1_i128..=400)
            .chain([
                500,
                999,
                1000,
                1609,
                10_000,
                999_999,
                1_000_000,
                MAX_PRICE_PKN - 1,
            ])
            .collect();
        for channel in channels() {
            for price in &prices {
                let cents = FeeRule::DEFAULT
                    .gross_at(*price, channel)
                    .unwrap_or_else(|| panic!("{} has no gross-up at {price} pkn", channel.code()));
                assert!(
                    FeeRule::DEFAULT.nets_at(cents, *price, channel),
                    "{cents} cents does not net {price} pkn on {}",
                    channel.code()
                );
                assert!(
                    cents * 2 >= *price,
                    "an ask under the price cannot net it: {cents} cents for {price} pkn on {}",
                    channel.code()
                );
                if cents > 1 {
                    assert!(
                        !FeeRule::DEFAULT.nets_at(cents - 1, *price, channel),
                        "{cents} is not the smallest ask that nets {price} pkn on {}",
                        channel.code()
                    );
                }
            }
        }
    }

    /// The search is the first cent that nets — the linear scan the bounded
    /// gross-up replaces, kept as the oracle.
    #[test]
    fn the_gross_up_is_exactly_the_first_cent_that_nets() {
        for rate in [0, 500, 1000, 1650, 2000, 2500, MAX_RATE_BPS] {
            for vat in [0, 1900, 2700, MAX_VAT_BPS] {
                for min_fee in [0, 25, 100, 1000] {
                    for price in [1, 2, 7, 64, 1609, 9999] {
                        let cents = gross_cents(price, rate, vat, min_fee)
                            .unwrap_or_else(|| panic!("no gross-up at rate {rate}, vat {vat}"));
                        let mut linear = 1;
                        while !nets(linear, price, rate, vat, min_fee) {
                            linear += 1;
                            assert!(linear < 100_000, "the oracle never nets {price}");
                        }
                        assert_eq!(
                            cents, linear,
                            "price {price}, rate {rate}, vat {vat}, min fee {min_fee}"
                        );
                    }
                }
            }
        }
    }

    /// A pair that leaves no ask with the price has no gross-up. Answering with
    /// the search ceiling anyway is what let the pricer list an ask that under-net
    /// and then ratchet it downwards.
    #[test]
    fn an_impossible_pair_is_none_rather_than_an_under_net() {
        // 100 % commission: the net is never positive.
        assert_eq!(gross_cents(100, BPS, 0, 0), None);
        // More than 100 % once VAT is on the commission.
        assert_eq!(gross_cents(100, 7000, MAX_VAT_BPS, 0), None);
        // A minimum fee the price cannot carry is still grossable: the ask grows.
        assert!(gross_cents(1, 1000, 2200, 1000).is_some_and(|cents| cents > 1));
        assert!(gross_cents(1, MAX_RATE_BPS, MAX_VAT_BPS, 1000).is_some());
    }
}
