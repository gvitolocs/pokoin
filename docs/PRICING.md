# Pokoin Pricer — Architecture & Reference

> **Last updated:** 2026-12-17 (reflects PR #886 Zero-all / condition-or-better / self-exclusion, PR #888 multi-TCG independent pricing & latest-day active daily-dump + Pokoin trend fallback, PKP3 source 9 all-CardTrader-sellers minimum, and ScanDesk all-seller default suggestions).

## How the Pricer Works End-to-End

Pokoin pricing has **three surfaces** powered by one shared market-comp engine (`GET /api/marketplace-price-check`, `pokoin-rust/crates/external/src/price_check.rs`) and one mirrored strategy evaluator (`pokoin-rust/crates/external/src/pricing.rs` on the server, `market/src/pricer.js` on the web, backed by the Verus-verified integer rounding core `ct_fees::floor_price_rounded`):

1. **MyPokoin Pricer (Strategies & Pricing Groups):** Sellers define named strategies (`users/{uid}.pricingStrategies`, up to 50) and assign listings to pricing groups (`seller_pricing_groups`, up to 200). Groups reprice on **Apply** (`POST /api/marketplace-pricing-groups/apply`) or nightly (`autoDaily` at 05:15 UTC).
2. **ScanDesk Default Suggested Pricing (no strategy selected):** Automatically suggests a price per scanned card — **first** from cards currently for sale in the latest day's CardTrader daily dump (`suggestPriceFromActiveMarket`), **second** from Pokoin trends (facet trend slices → Cardmarket guide trend → TCGplayer market → cheapest other-seller Pokoin ask), and only falls back to the `€10,000` (`2,000,000 PKN`) sentinel when no active offer or trend exists.
3. **ScanDesk Batch Strategy / Group Pricing & Card Rails Quotes:** Evaluates every card in the batch against its own TCG catalog using the chosen strategy (`strategyComp` + `applyStrategy`), leaving cards with no matching comp unpriced (and paused if submitted).

### Multi-TCG Independent Card Resolution (2026-12-17)

Every card is priced independently in **its own TCG** — even inside a mixed-TCG ScanDesk batch or multi-game inventory board:

- **Client game detection** (`priceGame` in `market/src/inventory-price.js`): resolves each row's game from `marketplaceGame` → `game` → mobile scanner `recognition.catalog` prefix (`onepiece-en`, `riftbound`, `mtg`, `ygo`, `fab`, `dbs`, `swu`, etc.) → `/card-images/<game>/` URL prefix → batch default → host fallback.
- **Per-item game key**: `GET /api/marketplace-price-check` accepts optional per-item game overrides (`cardId:COND:LANG:FLAGS:GAME`) and ScanDesk groups lookups per TCG so Pokémon, One Piece, Riftbound, Magic, Lorcana, etc. each hit their own catalog and price feed.
- **Server auto-resolution** (`resolve_unmatched_card_games` in `price_check.rs`): if a card id is missing from the initially requested catalog, the API checks the indexed multi-game `cardtrader_facet_prices` table first (1 query across all games), then probes Pokémon and satellite `marketplace_search_candidates` tables in parallel so OOS or mis-tagged cards still resolve to their true TCG.
- **Pokémon vs. Satellite TCGs** (full tier parity across all TCGs):
  - **Pokémon** reads live offers from `cardtrader_market_listing_snapshots` (full per-offer daily dump book) or the `cardtrader_facet_prices` store (`basis = 'pro'`), keeping every CardTrader tier distinct:
    - `ctMatchAll` (**All active CardTrader sellers**: Zero + non-Zero, `pro` + `normal`; requested via `allSellers=1`)
    - `ctMatchZeroAll` (**Zero · all**: all Zero / 1-Day-Ready sellers combined)
    - `ctMatchZero` (**Zero · pro / 1DR**: `pro` Zero sellers + 1-Day-Ready sellers)
    - `ctMatchZeroNormal` (**Zero · normal**: private Zero sellers, neither `pro` nor `1-Day-Ready`)
    - `ctMatch` (**Pro sellers**: `pro` Zero + non-Zero)
  - **All other TCGs** (One Piece, Riftbound, Magic, Yu-Gi-Oh!, Lorcana, Flesh and Blood, Digimon, Dragon Ball Super, Star Wars Unlimited, etc.) read their PKP3 price file (`GET https://cardrails-api.pokoin.com/v1/prices/{game}`, cached 1 h, bypassing `cardtrader_facet_prices` on `zeroOnly=1` or `allSellers=1`):
    - **Source 7 (`SOURCE_CT_ASK`)** and `cardtrader_facet_prices` (`basis = 'zero'`) → `ctMatchZeroAll` (**Zero · all**: pro/1DR + normal Zero).
    - **Source 9 (`SOURCE_CT_ALL_ASK`)** → `ctMatchAll` (**All active CardTrader sellers**: Zero + non-Zero, pro + normal; falls back to source 7 until rebuilt).
    - **Source 10 (`SOURCE_CT_ZERO_PRO_ASK`)** → `ctMatchZero` (**Zero · pro / 1DR**: pro Zero + 1-Day-Ready; falls back to source 7 until rebuilt).
    - **Source 11 (`SOURCE_CT_ZERO_NORMAL_ASK`)** → `ctMatchZeroNormal` (**Zero · normal**: private Zero sellers, neither pro nor 1-Day-Ready).

### ScanDesk Suggested-Price Chain (2026-12-17)

When a ScanDesk batch uses **Suggested prices** (`solid/src/pages/scan-desk/price-run.js`, `market/src/scan-pricing.js`, no strategy selected) — and in the single-card `ListingForm` suggestion:

1. **Active listings from the latest daily dump — ALL CardTrader sellers** (`suggestPriceFromActiveMarket`): grouped per TCG via `GET /api/marketplace-price-check?allSellers=1`. Uses **`ctMatchAll.CLFE.pkn`** first (minimum across **all** active CardTrader sellers — Zero and non-Zero, pro and normal, condition-or-better — net of CardTrader seller commission), falling back to `ctMatchZeroAll.CLFE.pkn` → `ctMatchedPkn` → `ctMatch.CLFE.pkn` only when `ctMatchAll` is absent. Graded, signed, or altered copies never auto-price from raw asks.
2. **Pokoin trend fallback** (only when Step 1 returns no active offer for the card's facets):
   - Facet-matched Pokoin trend slices (`GET /api/marketplace-card-sales?cardId=&slices=1`, `suggestPriceFromSlices`), relaxing finish/1st → nearest condition → language tiers (`KO → JP → EU → EN → other`).
   - Non-sold comp trends (`suggestTrendFallbackFromComp`): Cardmarket guide `trend` (same finish `F` → any `""`) → TCGplayer `market` (`F` → `""`) → other sellers' cheapest active Pokoin listing (`pokoinCheapestPkn`).
3. **Upload-safe fallback**: `€10,000` (`2,000,000 PKN`, `SCAN_FALLBACK_PRICE_EUR`), automatically repriced at `05:30 UTC` by `pokoin-api job price-fallback-listings` once market data appears (status unchanged).

### Scheduled Jobs & Timers

| UTC Time | Job / Timer | What it updates |
| --- | --- | --- |
| `02:45` | `pokoin-cardmarket-guides` (`pokoin-cardmarket-catalog guides --apply`) | Cardmarket public price guides (`cardmarket_price_guide`) for all mapped games |
| `04:30`, `18:30` | `pokoin-rust-job-cardtrader-facet-prices` (`job cardtrader-facet-prices`) | Rebuilds `cardtrader_facet_prices` (Pokémon pro floor + satellite PKP3 Zero floors) after the 23:00 daily dump & price-book builds |
| `05:15` | `pokoin-rust-job-pricing-groups-daily` (`job pricing-groups-daily`) | Applies every seller pricing group with `autoDaily = true`, oldest apply first |
| `05:30` | `pokoin-rust-job-price-fallback-listings` (`job price-fallback-listings`) | Reprices stock still sitting at the `2,000,000 PKN` (`€10,000`) scan fallback without changing paused/live status |
| `16:30` | `fx-rates-daily` (`job fx-rates-daily`) | Fetches ECB FX rates (`fx_rates_daily`) for TCGplayer USD→EUR and all 14 seller display currencies |

---

## Pokoin's CardTrader reference price

Since 2026-10-15 every place that prices a card from CardTrader uses one rule
(`pokoin-rust/crates/external/src/price_check.rs`, `pro_floor_sql`):

> the cheapest **current** offer of a **professional** CardTrader seller
> (`seller_type = 'pro'`) of the **same printing**, with the same
> **condition**, **language**, **reverse** and **first edition**.

- Offers come from `cardtrader_market_listing_snapshots` (the complete daily
  book). Only offers present in each blueprint's **latest daily dump snapshot**
  (`last_seen_at >= max(last_seen_at) - 1 hour` within the 3-day freshness
  window) count — vanished/sold ghost rows from earlier days, sellers on
  vacation (`cardtrader_seller_vacation.on_vacation`) and graded, signed or
  altered copies do not count. A graded, signed or altered listing has no
  CardTrader price. When pricing for a connected seller (`exclude_ct_sellers`),
  Pokémon reads the live book directly so the seller's own CardTrader listings
  are always excluded across both Zero and non-Zero strategies.
- Private (`normal`) sellers do not count: their one-off asks undercut the
  market and made every comp too low.
- No fallback to another facet. A reverse holo is never priced from the plain
  copy (card 128540: NM EN 64 PKN, NM EN reverse 590 PKN), a first edition
  never from the unlimited one. No matching professional offer means no
  CardTrader price.
- Pokoin conditions map to CardTrader's: NM → NM, LP/SP → Slightly Played,
  MP → Moderately Played, HP/PL → Played, PO/Poor → Poor
  (`condition_key`, mirrored by `pricerCondition` in
  `market/src/inventory-price.js`). Before, LP, HP and PO matched nothing and
  were priced from offers of any condition.

Where it is used:

- `GET /api/marketplace-price-check` (`ctMatchedPkn`, `ctBasis: "pro"`). Items
  are `card:CONDITION:LANGUAGE[:FLAGS]` with flags `R` (reverse), `F` (first
  edition), `H` (foil), `G` (graded), `S` (signed) and `A` (altered); each
  comp is also returned under that key so two copies of one card never share
  a comp.
- MyPokoin board market column, pricing strategies with the CardTrader source,
  the collection's suggested asks, and the card desk's suggested price (the
  sold graph only fills in when no professional offer exists).

## Net of CardTrader's commission (2026-10-21)

A CardTrader ask (`price_cents` in `/marketplace/products`, the listing books
and the PKP3 file) is the price the seller set. CardTrader adds the buyer's
Safeguard fee on top (€0.09–€0.64 per item) and takes its commission, plus VAT
on it, from the seller. Every CardTrader figure Pokoin shows or prices from is
what the seller **nets** (`pokoin-rust/crates/external/src/ct_fees.rs`):

```text
fee = max(1 cent, ask × rate)    rate: 5 % direct (Pokémon pro floor, sold medians, tile minimum)
                                       7 % CardTrader Zero (the other games' price file)
net = ask − fee × (1 + 22 % VAT)
```

A connected seller's own sales use their own rate from CardTrader's full
table (`ct_fees::Tier`, `Channel::Plan`): EU direct / Zero 5.0 / 7.0 % for
subscriptions before March 2026 (kept by active sellers until 2026-12-31),
5.3 / 7.3 % from March 2026; outside the EU 6 / 8 % (7 / 10 %); 1-Day Ready
16.5 %. The country and Zero status come from the seller's own offers in the market
book (`country_code`, `can_sell_via_hub`). VAT on the commission is per seller
(`ct_fees::vat_of`): a private EU seller pays their own country's rate (a
Danish one: 25 %); a VAT-registered business pays none outside Italy (reverse
charge) and 22 % in Italy (a domestic sale); outside the EU, none. Whether a
seller is a VAT-registered business is only the integration's
`metadata.vatRegistered` (`seller_integrations/{uid}__cardtrader`), set when the
seller confirms it; unset is private, the costlier case. On 2026-10-22 PeppeV /
Flareon99 (Denmark) confirmed a VAT-registered business: 5 % direct, no VAT.
redshakkio (Italy) pays 22 % either way.

```bash
# on the Pi, with the API's environment: show the plan, then set the flag
/srv/pokoin/rust/current job cardtrader-fee-profile --seller=<uid>
/srv/pokoin/rust/current job cardtrader-fee-profile --seller=<uid> --vat-registered=true --apply
```

An unknown country is
priced, at each price, at the worse of outside the EU (7 / 10 %, no VAT) and
the EU at 27 % VAT (Hungary): on the 1-cent minimum the VAT costs more (a
14 c ask nets 12.73 c, Denmark's 5 % + 25 % nets 12.75 c), on dearer cards
the outside-EU rate does. The gross-up is the larger of the two asks. The
subscription date
comes from the integration's `metadata.feeEra` (`before-2026-03`), else
`CARDTRADER_FEE_ERA`, else the current, higher rate. CardTrader shows no
account date anywhere Pokoin reads, so this is set when the seller confirms
it. Below €0.19 direct (€0.14 Zero) the 1-cent minimum applies at every EU
rate, so the tier changes nothing on cheap cards.

Rates from CardTrader's "Payments, fees and refunds" page
(static.cardtrader.com/en/pages/payments-fees-and-refunds, 2026-10-21): EU
sellers 5.0 % direct / 7.0 % Zero, minimum 1 cent, VAT added, for
subscriptions before March 2026 (guaranteed to active sellers until
2026-12-31); 5.3 % / 7.3 % after; extra-EU 6/8 % (7/10 %); 1-Day Ready 16.5 %.
`CARDTRADER_FEE_DIRECT_PCT`, `CARDTRADER_FEE_ZERO_PCT` and
`CARDTRADER_FEE_VAT_PCT` change them. Example: a €0.11 Zero ask (22 PKN) nets
€0.0978 (the 1-cent minimum plus VAT), shown as 20 PKN.

- The price check returns the net as `ctMatchedPkn` / `ctCheapestPkn` /
  `soldMedianPkn`, the asks as `ctMatchedGrossPkn` / `ctCheapestGrossPkn` /
  `soldMedianGrossPkn`, and the rule as `ctFee`. The board's tooltip names both.
- The price store keeps the asks; the commission is taken at read time, so a
  rate change needs no refill.
- The Seller API quote (Card Rails), `job price-unpriced-listings` and
  `job cardtrader-pro-floor-reprice` price Pokoin at the net. The reprice job
  still sets a linked CardTrader product to the floor itself, so the seller's
  CardTrader ask is not cut by the commission.
- A connected seller's own CardTrader products: the reconcile gives an import
  or a link the product's ask net of the commission the seller pays
  (`ct_fees::resolve_seller_channel`: 7 % for an account that can sell
  through CardTrader Zero, 5 % otherwise. The stored `/info` user has no such
  flag, so it is read from `can_sell_via_hub` on the seller's own offers in
  the market book; unknown is 7 %. On 2026-10-21 redshakkio, CardTrader user
  180405, was Zero-enabled and PeppeV, 595699, was not). Listings linked before this change are set once with
  `pokoin-api job cardtrader-net-prices --seller=<uid> [--csv=…] [--apply]`: one
  `/products/export` read, the target always computed from the CardTrader
  ask (a rerun changes nothing), compare-and-set per listing, nothing
  written to CardTrader. Only the seller's own products (`import`, `match`);
  `--origin=push` does the products Pokoin pushed instead: they keep their
  CardTrader ask and Pokoin takes its net (PeppeV, 2026-10-22: Spiderling
  stays €0.13 on CardTrader, 5 % without VAT, Pokoin 24 PKN).

## Writing to CardTrader: the fee once (2026-10-21)

A Pokoin price is already net, so it is never the CardTrader ask. Every
write to CardTrader (the push of a new product, an edit from the listing
outbox, the re-send after a create, `cardtrader-fee-once`) lists the
**gross-up**: the smallest whole-cent ask whose net, rounded to whole PKN,
is at least the Pokoin price, at the seller's own rate
(`FeeRule::gross_cents`; the channel is resolved once per push and stored on
the listing as `ctChannel`). Before this, the push listed the net as the ask
and CardTrader took its fee a second time.

Worked row, Spiderling, PeppeV (direct, 5 %), Pokoin 26 PKN:

| | cents | PKN |
| --- | --- | --- |
| CardTrader ask (gross-up) | 14 | 28 |
| commission: max(1 c, 5 % × 14 c) = 1 c, + 22 % VAT | 1.22 | 2.44 |
| the seller nets | 12.78 | 25.56 → 26 |
| the buyer pays: ask + Safeguard (€0.09 up to €0.25) | 23 | 46 |

Listing €0.13 instead (the old push) nets 11.78 c = 24 PKN: 2 PKN short.

- The board shows the net with the ask under it (`ask 28`) when they differ.
- The price check, the Seller API quote and the Card Rails price check net a
  connected seller's comps at the seller's own channel (5 % or 7 %);
  everyone else sees the 5 % pro floor and the 7 % Zero file as before.
- A Pokoin reprice while a CardTrader create is in flight is caught after
  the create links: the repriced copy leaves the product and the next
  reconcile pushes it at its new price (`detachedAfterPush` in the reconcile
  summary), so the stale ask of the create does not stay on CardTrader.
- Products listed before the fix are raised once:
  `pokoin-api job cardtrader-fee-once --seller=<uid> [--csv=…] [--apply]`.
  One `/products/export` read; each active linked listing whose ask does not
  net its Pokoin price is raised to the gross-up (never lowered; at most 5
  PUTs a second, stops at a 429). A rerun changes nothing.
- The integer core (PKN, basis points, 10⁻⁸ PKN) is proved with Verus:
  `pokoin-rust/verus/README.md`.

## The Pricer (MyPokoin → Pricer, rebuilt 2026-11-04)

The seller picks listings into **pricing groups**, and each group is priced
by one **named strategy**.

- **Strategies** (`users/{uid}.pricingStrategies`, at most 50) are named
  rules for *how* to price. They have no scope. Names are required and unique
  per seller, ignoring case. The fields are:
  - **Source and basis**: CardTrader (current offers, or the 30-day sold
    median), Pokoin (the cheapest Pokoin ask, or Pokoin's own 90-day sold
    median), Cardmarket (its price guide: trend, lowest ask, 1/7/30-day
    averages) or TCGplayer (market, lowest listing, mid, in USD converted at
    the day's ECB rate). See "Price sources" below.
  - **Switches**: same condition, language, finish, 1st edition, and "All
    exact". Only the switches the source's data can honour count; the rest
    are greyed out and stay saved. For CardTrader offers, **CardTrader Zero**
    supports `Zero · all` (cheapest Zero offer across both pro and normal
    sellers, working across all TCGs via `ctMatchZeroAll`), `Zero · pro`
    (`ctMatchZero`), and `Zero · normal` (`ctMatchZeroNormal`). All CardTrader
    Zero floors use **this condition or better** (`NM ≤ SP ≤ MP ≤ PL ≤ Poor`)
    across every TCG so an LP/MP listing never prices above a cheaper NM Zero
    offer, and exclude the connected seller's own CardTrader account id so an
    undercut rule never undercuts the seller's own listings. **Fee-exclusive**
    (on by default) prices from what the seller nets on CardTrader; off, it
    prices from the CardTrader ask. Only CardTrader numbers have fees.
  - **Action**: match, undercut or above, by % and by a fixed PKN amount.
  - **Rounding**: exact (cents), nearest, down or up to whole PKN.
  - **Never below**: a minimum that rounding never goes under. A target at or
    below 0 is skipped.
  - **Put paused listings on sale** when they get a price.
  - **Visuals (icon & color)**: optional `icon` (`auto`, `bolt`, `tag`, `trend`, `shield`, `crown`, `flame`, `sparkle`) and `color` (8 Night Space accents: `gold`, `cyan`, `emerald`, `violet`, `coral`, `amber`, `indigo`, `teal`) shown on strategy chips across the Pricer, Inventory board, and ScanDesk.
  - **Display currency**: money is stored in PKN (`1 PKN = €0.005`), while every seller-facing UI renders and accepts the seller's chosen currency (14 ECB-covered currencies: `EUR, USD, GBP, DKK, SEK, NOK, PLN, CZK, CHF, HUF, RON, BGN, CAD, AUD`). Bumping a strategy's `updatedAt` busts ScanDesk's client-side strategy price cache.

  A strategy that a group uses can't be deleted (409 `strategy_in_use`).
- **Pricing groups** (Postgres `seller_pricing_groups` and
  `seller_pricing_group_members`, `scripts/sql/138_seller_pricing_groups.sql`,
  at most 200) are named sets of listings picked on the Listings board, with
  "Add to group" on the selection bar. A listing is in at most one group:
  adding it to another group moves it, and deleting the listing takes it out.
  A group has one strategy and an optional **Reprice every day** switch.
- **Apply** (`POST /api/marketplace-pricing-groups/apply`, with `dryRun` for
  the plan shown first) prices the group's live and paused listings:
  1. It reads the same market comps as the board's price check, net of the
     seller's own CardTrader commission.
  2. It plans each listing: the comp, the strategy's target, and whether the
     listing goes on sale. Listings with no comp are counted, never guessed;
     sold-out and removed listings are skipped.
  3. It writes each change through the seller's own listing update, so a
     CardTrader-linked listing reaches CardTrader through the outbox edit at
     the gross-up.

  The group keeps a summary of its last apply (`last_applied`, with a trigger
  of `apply`, `daily` or `batch`).
- **Daily**: `pokoin-api job pricing-groups-daily [--dry-run]`
  (`deploy/systemd/pokoin-rust-job-pricing-groups-daily.timer`, 05:15 UTC,
  after the 04:30 price-store refill) applies every group with the daily
  switch on, oldest apply first. It writes by default. A failing group is
  counted and the run goes on.
- **The scan fallback is repriced nightly**: `pokoin-api job
  price-fallback-listings [--dry-run] [--seller=<uid>] [--game=…] [--csv=…]`
  (`deploy/systemd/pokoin-rust-job-price-fallback-listings.timer`, 05:30 UTC,
  after both runs above) takes every listing of every seller still sitting at
  the 2,000,000 PKN the scan desk defaults to (10,000 EUR,
  `SCAN_FALLBACK_PRICE_EUR` in `market/src/scan-pricing.js`,
  docs/SCAN_LISTING_WORKFLOW.md) with stock, live or paused, and sets it to
  the store's reference price of its facets net of the seller's own CardTrader
  commission. Nothing else covered these listings: `pricing-groups-daily`
  only works on grouped ones, `price-unpriced-listings` only on paused ones
  at 0. It writes by default; `--dry-run` only reports. With no offer of
  those facets the listing keeps the fallback, counted in `noOffer`.
  **The status never changes**: a paused listing stays paused, only its price
  moves. Each write compares-and-sets on "still at the fallback with stock",
  so a price the seller set meanwhile wins and a rerun finds nothing to do.
- **A manual price leaves the group** (2026-11-08). A new price typed by
  hand on a grouped listing (the listing edit in MyPokoin, or a Card Rails
  `update`) takes the listing out of its group in the same transaction, so
  Apply and the daily run never overwrite it.
  - Resending the same price, or a write with no price, keeps the group.
    `pricingGroupId: null` takes the listing out even at the same price.
  - A run's write holds only while the listing is still in the group, checked
    under the row lock. A listing that left is counted in `left`, not
    written.
  - The edit form sends a price only when the seller changed it, and says so
    under the price and after saving.
  - The rule is `pricer::group_move`, and its invariants PO1–PO8 are
    model-checked in `specs/tla/price-ownership`:
    - PO1 `OneOwner`;
    - PO2 `ManualPriceKept`;
    - PO3 `NoPriceNoChange`;
    - PO4 `NoPingPong`;
    - PO5 `PriceMyselfHonoured`;
    - PO6 `ListNeverRefused`;
    - PO7 `UnpricedStaysPaused`;
    - PO8 `CardRailsConverges`.
  - Connector fields and the table: docs/pricer-cardrails-contract.md.
- **One rule, three places**: `market/src/pricer.js` (web, tests in
  `pricer.test.js`), `crates/external/src/pricing.rs` (server) and the
  rounding-and-floor core `ct_fees::floor_price_rounded`, which Verus proves
  never goes under the minimum in any rounding mode
  (`pokoin-rust/verus/README.md`). The web uses the same fixed-point
  arithmetic, and both test files use the same examples.
- **Migration**: on the first read after the deploy, a strategy saved with a
  scope (game, live/paused, condition, language) becomes a group of the same
  name, holding the listings that scope took at that moment. A strategy
  without a scope keeps its rule and gets no group. Names that clashed get a
  " (2)" suffix.

Routes: `GET/POST/DELETE /api/marketplace-pricing-strategies` (strategies,
groups and board defaults), `GET/POST/DELETE /api/marketplace-pricing-groups`
(groups and moves: `{ group }`, `{ groupId, add }`, `{ remove }`), and
`POST /api/marketplace-pricing-groups/apply`. Card Rails picks a group or a
strategy per batch through the connector (docs/SELLER_API.md, "Batch
pricing").

### Price sources (2026-11-10)

Every price-check comp carries a `sources` block next to the CardTrader
offers (`ctMatch`). Each entry is keyed by the switches the source honours
(`price_check::Match::key`, letters C L F E; `""` = any copy) and holds
`grossPkn` and `pkn` (net of fees for CardTrader, equal otherwise). A feed
that fails, is not configured or is stale is left out and named in
`sourceStatus`; the rest of the comp is unchanged.

| Source | Data | Freshness | Switches |
| --- | --- | --- | --- |
| CardTrader sold | `cardtrader_sold_daily` in each game's database, last 30 days, median of the daily medians. The any-copy entry includes graded sales (as `soldMedianPkn` always did); the others leave them out. | Nightly | condition (other games: or better), language, finish, 1st edition |
| Pokoin sold | Firestore `marketplace_sales`, last 90 days, voided sales left out; EUR sales at 2 PKN per cent. Cached for 10 minutes per API process. | Live, 10-minute cache | condition, language |
| Cardmarket | Cardmarket's public price guide (`price_guide_<idGame>.json`) for every game: `pokoin-cardmarket-catalog guides --apply` (nezopt timer `pokoin-cardmarket-guides`, 02:45 UTC) stores the products our catalogs reference (`card_market_ids`) in `pokoin_marketplace.cardmarket_price_guide`, a row only when a product's values change, and one `cardmarket_price_guide_runs` row per game and day. The pricer uses a game's guide while its last run is at most 4 days old. Regular and foil columns; the lowest value when a card has several Cardmarket products. `low` is overridden by TCGNotify's ask when that feed is loaded (below). | Daily | finish |
| Cardmarket sellers (`cardmarketoffers`) | The offers we capture ourselves by walking Cardmarket through CTCMDeals: `harvest-cm-offers.js` records the cheapest professional and cheapest private offer of each facet it asks, `pokoin-cardmarket-catalog cm-offers --file <minimums.jsonl> --apply` (migration `scripts/sql/141_cardmarket_offer_minimums.sql`) keeps the newest observation of each facet in `pokoin_marketplace.cardmarket_offer_minimums`, euros at 2 PKN per cent. Bases `pro` (professional or powerseller) and `private`. The pricer uses a facet while its own `observed_at` is at most 7 days old. Coverage is only what has been scanned. | Per scan, on demand | condition, language, finish (Pokémon: reverse holo), 1st edition |
| TCGplayer | The TCGCSV store (docs/TCGCSV_PRICES.md) through `pokoin_product_links`; market, low and mid of each subtype. USD → EUR at the newest ECB rate (`fx_rates_daily`, `pokoin-api job fx-rates-daily`, 16:30 UTC), used while it is at most 10 days old; the comp shows `usdPerEur` and `rateDay`. | Daily | finish (Pokémon: reverse holo), 1st edition |

**TCGNotify over the guide's `low`.** TCGNotify (tcgnotify.com, our own
Cardmarket tracker) publishes a global `min_price` per product: the cheapest
current listing across languages, the same number the guide calls `low`. Its
`id` is the Cardmarket idProduct, so it joins the existing `card_market_ids`
crosswalk with no new mapping. `pokoin-cardmarket-catalog tcgnotify --file
<dump.json> --apply` (migration `scripts/sql/140_tcgnotify_price_guide.sql`)
stores it in `pokoin_marketplace.tcgnotify_price_guide`, change-only and keyed
by the product's own `updated_at` day, plus one `tcgnotify_price_guide_runs`
row per game and day. The pricer prefers it while that run is at most 4 days
old, independently of the guide's run, and it also covers products the guide
has never priced. Only `low` is taken: the dump's `low_price`, `high_price`
and both foil fields are zero on every row, so trend, the 1/7/30-day averages
and every foil value stay with the official guide, as does `asOf`. A missing
table, a stale run or a query error leaves the guide untouched. Games:
Pokémon, Lorcana, Riftbound. The ingest reads a dump file; a daily walker
still needs a TCGNotify credential (web session cookie or mobile JWT).

**Cardmarket's seller floor.** The guide and TCGNotify answer with one
global number per product: neither separates professional from private sellers,
and neither knows a condition or a language. The scanned offers answer the
question the price check cannot otherwise answer — what does the cheapest
professional seller want for this NM Italian copy right now, and what does a
private one want. CTCMDeals (the Cardmarket walking engine,
`worker/scripts/harvest-cm-offers.js`) opens a product's offer pages through our
own session, and `worker/lib/offerStore.js` appends, for every facet asked
(condition × language × finish × 1st edition × seller type), the cheapest offer
with the number of offers behind it and whether the page walk finished.
`pokoin-cardmarket-catalog cm-offers --file minimums.jsonl --apply` stores
those minima in `pokoin_marketplace.cardmarket_offer_minimums`, one row per
facet and seller type, keyed by the Cardmarket `idProduct` already in
`card_market_ids`; a facet is rewritten only by a newer `observed_at`.

The comp entry is `sources.cardmarketoffers`: `asOf`, then one map per seller
type, `pro` and `private`, each keyed like every other source. `""` is the
cheapest facet the scan touched at all, `"CLFE"` the cheapest facet agreeing
with the item on all four attributes, and a partial key the cheapest facet
agreeing on the switches that are on. Every value carries the facet it came
from (`condition`, `language`, `finish`, `firstEdition`), its `offers` count
and `countsComplete`, so a reader can tell what question the number answers.

"1 cent under" is that number, not a rule of its own. Read it in bulk with the
`cm-undercut` connector action (docs/pricer-cardrails-contract.md), which
answers both seller types of up to 2 000 items, of one group or of the whole
stock, for a script or for valuing a lot; or let a strategy use it — source
`cardmarketoffers`, basis `private` or `pro`, action `undercut` with
`amountPkn` 2, because 2 PKN is exactly 1 cent. The strategy then goes through
the same rounding, `minPkn` and cents core as every other basis, while the
action gives the raw number and never a 0: a 1-cent minimum is no answer. Only
what the collector has walked has a number, so a card of no Pokoin listing
answers `no_offers` — see the "Coverage" note beside that action.

Cardmarket's condition facet is the *worst* grade the query accepts, so an `NM`
facet means NM or better, and a `*` facet is an unfiltered mix: it answers a
switch that is off and never one that is on. A graded, signed or altered copy
is no scanned facet's copy, so like the other sources it keeps only `""`. The
feed has its own `sourceStatus` key, so an unmigrated table, an old scan or a
query error leaves the guide and TCGNotify untouched and says `unavailable`
instead of inventing a price. Coverage is exactly what has been harvested: a
scan asked with `--finish '*' --first-edition '*'` stores no exact finish or
edition, so those switches stay unanswered until the walk asks them or the
captured offers are regrouped by the finish and edition each row already
carries.

Cardmarket idGames (measured from the overlap of our `card_market_ids` with
each guide): Pokémon 6, Magic 1, Yu-Gi-Oh! 3, Flesh and Blood 16, Digimon 17,
Dragon Ball Super 13, Vanguard 8, One Piece 18, Lorcana 19, Star Wars
Unlimited 21, Riftbound 22, Cyberpunk 23, Gundam 24, Sorcery 25, and the
Cardmarket-only games Final Fantasy 9, Star Wars Destiny 15, Weiss Schwarz
10, Force of Will 7, World of Warcraft 2, Battle Spirits Saga 20, My Little
Pony 12, The Spoils 5. Union Arena, Palworld and Dragoborne have no
Cardmarket ids yet.

Strategies saved before these sources (`rules` below 2) keep their price: a
`sold` strategy reads with every switch off, which is the old median, and a
Pokoin `sold` strategy, which priced from CardTrader's sold median, reads as
CardTrader `sold`.

Not built, the owner's call: eBay (the sold API needs eBay's approval; page
scraping is against its terms). Cardmarket listings scraped by CTCMDeals stood
on that list until 2026-11-10, when the owner reversed the call: keeping what
the walk passes is the point, and the seller floor above is the first thing
built from it.

**Batch upload.** A Scan desk batch can pick a group or a strategy before it
loads. Unpriced cards are listed paused at 0 and priced once by `applyPricing`
after submit. A group keeps them for later applies or the daily job. See
[SCAN_CONNECT.md](SCAN_CONNECT.md) "Batch pricing" for details.

## Games other than Pokémon

The satellite game databases have no per-offer book (only the cheapest offer
per blueprint in `cardtrader_blueprint_listing_cache`), so the price check
prices them from the CardRails price file the Pokoin extension reads:
`GET https://cardrails-api.pokoin.com/v1/prices/{game}` (PKP3, built twice a
day on `nespc` by `price-book.timer`, `pokoin-scanner/native/price_book`).
`pokoin-rust/crates/external/src/price_book.rs` parses four distinct CardTrader
ask sources and applies the extension's condition-or-better rule (`pricebook.rs`
`grid`):

- **Source 7 (`SOURCE_CT_ASK` — Zero · all):** cheapest current offer of any
  **CardTrader Zero / hub** or **1-Day-Ready** seller (`pro/1DR` + `normal`
  Zero combined) in the same **language**, **finish** (foil), and **condition
  or better** (feeds `ctMatchZeroAll`, default `ctMatch`, and `cardtrader_facet_prices`).
- **Source 9 (`SOURCE_CT_ALL_ASK` — All CardTrader):** cheapest current offer
  across **all active CardTrader sellers** (Zero + non-Zero, `pro` + `normal`;
  excluding sellers on vacation, graded/signed/altered copies, and placeholder
  asks) in the same **language**, **finish**, and **condition or better**
  (feeds `ctMatchAll` when `allSellers=1` is requested by ScanDesk /
  ListingForm default suggestions; falls back to source 7 on pre-source-9 files).
- **Source 10 (`SOURCE_CT_ZERO_PRO_ASK` — Zero · pro / 1DR):** cheapest current
  offer of **professional Zero or 1-Day-Ready** sellers (feeds `ctMatchZero`
  for `Zero · pro` strategies; falls back to source 7 on pre-source-10 files).
- **Source 11 (`SOURCE_CT_ZERO_NORMAL_ASK` — Zero · normal):** cheapest current
  offer of **normal (private) Zero** sellers (neither `pro` nor `1-Day-Ready`;
  feeds `ctMatchZeroNormal` for `Zero · normal` strategies).

*(PKP3 source registry summary: `2` Pokoin cheapest ask, `3` Pokémon CT 30d NM
sold median, `4` TCGplayer market/low, `5` CT Zero + Pokoin native facet ask,
`6` Pokémon CT 30d SP–PO sold median, `7` CT Zero all-sellers facet ask, `8`
Pokémon Cardmarket EUR offer minimums / guide, `9` CT all-sellers facet ask,
`10` CT Zero pro/1DR facet ask, `11` CT Zero normal facet ask.)*

- Graded, signed and altered offers are not in the file; such a listing has
  no CardTrader price. The file does not split first edition from unlimited.
- No matching offer means no CardTrader price (`—`); the extension's sold
  median fallback is not used.
- The SPA sends one price check per game (`?game=`): card ids are per game.
  Comps carry `ctBasis: "zero"`. The API caches each game's file for an hour
  (`POKOIN_PRICE_FILE_ORIGIN` overrides the host).

## Price store (2026-10-20)

Both rules above are also kept per facet in Postgres, so a page of listings
is priced with one indexed lookup instead of the pro floor over the book or a
price-file download:

- `public.cardtrader_facet_prices` (`scripts/sql/132_cardtrader_facet_prices.sql`):
  `(game, card_id, language, condition, foil, first_edition) → min_pkn,
  offers, basis`. Pokémon rows are the professional floor (`basis = 'pro'`,
  `foil` = reverse, keyed by public card id through
  `marketplace_search_candidates.ct_id`); the other games are source 7 of
  their PKP3 file (`basis = 'zero'`). `cardtrader_facet_price_runs` has one row
  per game with its last refill.
- Refill: `pokoin-api job cardtrader-facet-prices [--game=<slug>] [--dry-run]`
  (`pokoin-rust/apps/api/src/jobs/facet_prices.rs`, `pokoin_external::facet_store`),
  timer `pokoin-rust-job-cardtrader-facet-prices.timer` at 04:30 and 18:30 UTC,
  an hour after each price-book build (the 04:30 run also follows the 23:00
  daily dump). Pokémon is one statement on the writer (4.5 s, ~320k rows on
  2026-10-20); each other game downloads its file. Every game is one
  transaction that writes only changed rows, deletes the vanished ones and
  refuses to drop more than half of a game's rows; a game without a file is
  skipped. Market prices come from the books, not from the seller webhook or
  reconcile: those only carry the seller's own products.
- Read: `price_check::read_prices` asks the store for the page's cards
  (`facet_store::LOOKUP_SQL`, one round trip with the run row) in parallel
  with the page's other queries. With no run for the game, a run older than
  3 days, or the tables not migrated, it prices live as before. Comps from the
  store carry `ctAsOf` (the refill time; the board's tooltip shows it). The
  Seller API `sold-prices` quote (Card Rails) falls back to the store for
  every game (`priceSource: "cardtrader_facet_floor"`) before the Pokémon
  tile minimum.
- `pokoin-api job price-unpriced-listings --seller=<uid> [--game=…] [--csv=…] [--apply]`
  prices a seller's listings that are paused at 0 (Card Rails could not quote
  them) from the store and puts them on sale; a dry run unless `--apply`.

A listing still shows `—` when the store (like the live rule) has no offer of
its facets: no professional (Pokémon) or CardTrader Zero (other games) copy
in its language and finish, and for Pokémon in its exact condition. Graded,
signed and altered copies never have a CardTrader comp.

## Repricing a seller

```bash
# on the Pi, with the API's environment
/srv/pokoin/rust/current job cardtrader-pro-floor-reprice --seller=<uid> --csv=/tmp/reprice.csv            # dry run
/srv/pokoin/rust/current job cardtrader-pro-floor-reprice --seller=<uid> --csv=/tmp/reprice.csv --apply    # write
```

The dry run prints how many listings have a professional offer, how many move
up or down, and the stock value before and after. `--apply`:

- updates each changed CardTrader-linked listing on CardTrader first
  (`PUT /products/:id`, at most 5 a second, stops at a 429); a failed update
  leaves the Pokoin price alone so a rerun retries it;
- then sets the Pokoin price with a compare-and-set on the price the plan read
  (a seller's own edit in the meantime wins) and queues
  `LISTING_PRICE_CHANGED` on the listing outbox (price summary, caches, seller
  API events, shop book).

The CSV lists every listing with its old and new price in PKN and EUR and its
CardTrader product id: the list a Cardmarket update works from. 1 PKN = €0.005.
