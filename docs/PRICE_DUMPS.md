# Price dumps: every market feed in one place

Where each price feed comes from, which host runs it, when, where the data lands and how a
failure is reported. Updated `2026-12-16` after the `nespc` cutover and moving the Cardmarket
page-dump relay behind Cloudflare Tunnel `pokoin-relay` (`https://relay.pokoin.com`). The detail
for each feed stays in its own document, linked in the last column.

## Map

| Feed | What it holds | Runs on | Unit | Schedule | Data lands in | Failure alert | Detail |
|---|---|---|---|---|---|---|---|
| CardTrader listings | Raw listing book of every expansion of every live game | `nespc` (user unit) | `pokoin-all-cardtrader-daily.timer` | daily 23:00 UTC | `/home/nes/data/pokoin-catalog-refresh/daily/<UTC date>/listing-books/`, then each game's price caches | `pokoin-ops hc-ping` at start and end (drop-in `alerts.conf`) | [CARDTRADER_DAILY_DUMP.md](CARDTRADER_DAILY_DUMP.md) |
| CardTrader market refresh | Listing snapshots and inferred sales in the marketplace writer | Oracle `pokoin-marketplace` (system unit) | `pokoin-cardtrader-daily-market-refresh.timer` | daily 01:00 UTC | `pokoin_marketplace` on `nespc`, through `pokoin-oracle-dump-pg-tunnel.service` | not read for this document | project `ct-pkn_pricedump` |
| TCGplayer (TCGCSV) | Every product and price row of all TCGplayer categories, USD; TCGCSV publishes one dump per day at about 20:05 UTC and serves only the newest day (dated archives suspended 2026-09-16) | Oracle `pokoin-marketplace` downloads; `nespc` imports | `tcgcsv-daily.timer` (Oracle), tunnel `tcgcsv-oracle-storage-tunnel.service` (`nespc`) | hourly tick 10:40–23:40 Europe/Copenhagen (`OnCalendar=*-*-* 10..23:40:00`); downloads only once `last-updated.txt` is newer than the last transfer, so day D is on the site at about 21:30 UTC on day D | snapshots on `nespc`, database `tcgprices` (container `tcgprices-postgres-15t`, localhost 27432) | `tcgcsv-notify-failure.service` | [TCGCSV_PRICES.md](TCGCSV_PRICES.md), project `tcgprices` |
| Cardmarket price guide | Cardmarket's public guide: one global low/avg/trend per product, every game (22 games) | `nespc` (user unit) | `pokoin-cardmarket-guides.timer` | daily 02:45 UTC | `pokoin_marketplace.cardmarket_price_guide` | mail, `OnFailure=pokoin-notify@%n.service` | [PRICING.md](PRICING.md) "Price sources" |
| Cardmarket page-dump relay & parser | Receives browser/extension Cardmarket product page captures over Cloudflare Tunnel **`https://relay.pokoin.com`** (`pokoin-relay`), rejects challenge pages, archives gzipped dumps, and exports `minimums.jsonl` + `daily-minimums-YYYY-MM-DD.jsonl` | `nespc` (user units, `/srv/pokoin`) | `cm-dump-receiver.service` (`127.0.0.1:18890`), `pokoin-relay-tunnel.service`, `cm-dump-parse.timer` | receiver + tunnel always on; parser every 5 min | `/srv/pokoin/cm-page-dumps/{inbox,archive,rejected}` → `/srv/pokoin/deploy/cm-price-engine/data/{cm_offers/minimums.jsonl,queue/daily/}` | `OnFailure=pokoin-notify@%n.service`; `expected-active.txt` | Lucina note `pokoin-cm-dumps-and-logs-runbook` |
| Cardmarket seller prices | Cheapest professional and cheapest private offer per product, language and condition | `nespc` (user units) | `pokoin-cm-price-ingest.timer`, `pokoin-cm-price-publish.timer` | load hourly; publish Monday 03:00 UTC | schema `cm_prices` in `pokoin_marketplace`; readers use the view `cm_prices.current_minimums` | mail, `OnFailure=pokoin-notify@%n.service` | project `cm-price-engine` |
| Cardmarket watchlist | Priority products for per-condition capture, capped at 1,200: one JSON line per `idProduct` with reason and rank; served via authenticated `GET https://relay.pokoin.com/watchlist` | `nespc` (user unit) | `pokoin-cm-watchlist.timer` | daily 02:40 UTC, ahead of the guide load | `/srv/pokoin/deploy/cardmarket/watchlist/watchlist.jsonl` | mail, `OnFailure=pokoin-notify@%n.service` | [site-side.md](../reports/cm-conditions/site-side.md) §6 W2 |
| Cardmarket offer minima, per day | Daily per-condition offer floors parsed from captured page dumps (`daily-minimums-YYYY-MM-DD.jsonl`), loaded by `pokoin-cardmarket-catalog cm-daily --file <that file> --apply` | `nespc` (user unit) | `pokoin-cm-daily-load.timer` + `.service` | daily 03:20 UTC plus up to 10 min of jitter, after the watchlist and guides | `pokoin_marketplace.cardmarket_offer_daily` (migration 145), read on `nespc` & `pi-home` replica; `GET /api/marketplace-card-price-history` serves it as the card-desk graph's `cardmarketOffers` leg | mail, `OnFailure=pokoin-notify@%n.service` | [site-side.md](../reports/cm-conditions/site-side.md) §4 (schema), §6 W1/W3 |
| eBay | not built | — | — | — | — | — | [PRICING.md](PRICING.md) lists it as the owner's call |

## State

Read live on `nespc` on `2026-12-16`:

- **Cardmarket price guide**: running daily across all 22 games (`2026-12-16 02:48 UTC`, Pokémon `66,741` products / `21,943` changed).
- **Cardmarket page-dump relay (`https://relay.pokoin.com`)**: `cm-dump-receiver.service` (`127.0.0.1:18890`) is exposed via role Cloudflare Tunnel `pokoin-relay` (`pokoin-relay-tunnel.service`, token in `/srv/pokoin/secrets/relay-tunnel.token`). The temporary `cm-dumps.pokoin.com` DNS record and tunnel ingress were retired on `2026-12-16` — always use **`https://relay.pokoin.com`** (`GET /healthz`, auth `GET /stats`, auth `GET /watchlist`, auth `POST /ingest/cm-page-dump` with `X-Dump-Token` or `Authorization: Bearer`).
  - `pokoin-cm-watchlist.timer` writes `1,200` priority products daily to `/srv/pokoin/deploy/cardmarket/watchlist/watchlist.jsonl`.
  - No browser/extension capture producer is wired to POST dumps yet, so `cm_prices.current_minimums` remains on Snapshot 2 (`2026-11-12`, `9,174` facets / `846` products). `public.cardmarket_offer_daily` held about `717,000` rows, read on production on `2026-12-28`.
- **Cardmarket pricer fallback**: the older table `pokoin_marketplace.cardmarket_offer_minimums` (loaded by `pokoin-cardmarket-catalog cm-offers`) is merged with `cm_prices.current_minimums` in `fetch_cm_floors` (`pokoin-rust/crates/external/src/price_sources.rs`).
- **TCGplayer**: newest day is `select max(day) from all_daily_prices where category_id = 3` in the `tcgprices` database on `nespc`.
- **CardTrader listings**: running nightly on `nespc` via `pokoin-all-cardtrader-daily.timer`.
- **Observability**: run `ssh nespc pokoin-logs cm` or `ssh nespc pokoin-logs tunnels` to inspect the relay receiver, offline parser, and Cloudflare/SSH tunnels.

## Conventions a new feed should follow

- A `pokoin-*` unit beside the others (`~/.config/systemd/user` on nezopt for user jobs), installed
  under `~/pokoin-deploy/<name>/`, never run from a working checkout that other sessions edit.
- Database logins read at run time (container login or a mode-600 env file); nothing secret in a unit.
- `OnFailure=pokoin-notify@%n.service` for mail, and a `pokoin-ops hc-ping` drop-in when the job must
  also alert on NOT running.
- Raw source data is kept (snapshots, listing books, the walk's `minimums.jsonl`); derived tables are
  rebuilt from it. Missing days stay missing: no value is invented or carried forward.
- Each feed has its own source status in the pricer, so one stale or failed feed never changes
  another feed's price.

## Gaps

- Alerts differ: TCGplayer reports through Telegram, the others through mail or hc-ping. The
  TCGplayer notifier (`notify_flareon.py` on nezopt) has not been able to deliver since about
  2026-10-21; 48 notices are queued and undelivered (finding PRICE-10).
- The `pokoin-cm-price-*` units and `pokoin-cm-watchlist.timer` are not in
  `~/.config/pokoin/expected-active.txt`, so a Cardmarket day in which one of them never runs is
  silent: only a run that *starts and fails* raises the `OnFailure` mail.
- No dashboard reads all feeds; `dumpdashboard` (mybook) was not checked against this list.
