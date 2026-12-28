# Price dumps: every market feed in one place

Where each price feed comes from, which host runs it, when, where the data lands and how a
failure is reported. Updated `2026-12-28` after migrating Cardmarket collection to the Rust
`cm-fleet` hub + worker pipeline and removing the retired Node collector and clearance-solve units.
The detail for each feed stays in its own document, linked in the last column.

## Map

| Feed | What it holds | Runs on | Unit | Schedule | Data lands in | Failure alert | Detail |
|---|---|---|---|---|---|---|---|
| CardTrader listings | Raw listing book of every expansion of every live game | `nespc` (user unit) | `pokoin-all-cardtrader-daily.timer` | daily 23:00 UTC | `/home/nes/data/pokoin-catalog-refresh/daily/<UTC date>/listing-books/`, then each game's price caches | `pokoin-ops hc-ping` at start and end (drop-in `alerts.conf`), and mail on a failed run; since 2026-12-28 the run also fails when a night's books are not a full import for a game it owed, named per game in the summary and in that night's `dump-check.json` | [CARDTRADER_DAILY_DUMP.md](CARDTRADER_DAILY_DUMP.md) |
| CardTrader market refresh | Listing snapshots and inferred sales in the marketplace writer | Oracle `pokoin-marketplace` (system unit) | `pokoin-cardtrader-daily-market-refresh.timer` | daily 01:00 UTC | `pokoin_marketplace` on `nespc`, through `pokoin-oracle-dump-pg-tunnel.service` | not read for this document | project `ct-pkn_pricedump` |
| TCGplayer (TCGCSV) | Every product and price row of all TCGplayer categories, USD; TCGCSV publishes one dump per day at about 20:05 UTC and serves only the newest day (dated archives suspended 2026-09-16) | Oracle `pokoin-marketplace` downloads; `nespc` imports | `tcgcsv-daily.timer` (Oracle), tunnel `tcgcsv-oracle-storage-tunnel.service` (`nespc`) | hourly tick 10:40–23:40 Europe/Copenhagen (`OnCalendar=*-*-* 10..23:40:00`); downloads only once `last-updated.txt` is newer than the last transfer, so day D is on the site at about 21:30 UTC on day D | snapshots on `nespc`, database `tcgprices` (container `tcgprices-postgres-15t`, localhost 27432) | `tcgcsv-notify-failure.service` | [TCGCSV_PRICES.md](TCGCSV_PRICES.md), project `tcgprices` |
| Cardmarket price guide | Cardmarket's public guide: one global low/avg/trend per product, every game (22 games) | `nespc` (user unit) | `pokoin-cardmarket-guides.timer` | daily 02:45 UTC | `pokoin_marketplace.cardmarket_price_guide` | mail, `OnFailure=pokoin-notify@%n.service` | [PRICING.md](PRICING.md) "Price sources" |
| Cardmarket fleet hub & worker (`cm-fleet`) | Rust hub + worker fleet leasing priority Cardmarket products via `https://relay.pokoin.com`, driving real Chrome CDP (`pokoin-cm-chrome.service`, `:19228`), upserting live per-facet pro/private floors directly into Postgres and appending daily JSONL | `nespc` (user units) + remote workers | `cm-dump-receiver.service` (`pokoin-cm-hub`, `127.0.0.1:18890`), `pokoin-relay-tunnel.service`, `pokoin-cm-worker.service`, `pokoin-cm-chrome.service` | always on (`cm-dump-parse.timer` every 5 min as fallback HTML inbox parser; `cm-probe-helper.service` on `:18891` as 0-worker fallback) | direct upsert into `pokoin_marketplace.cardmarket_offer_minimums` + `/home/nes/pokoin-deploy/cm-price-engine/data/{cm_offers/minimums.jsonl,queue/daily/daily-minimums-YYYY-MM-DD.jsonl}` | `OnFailure=pokoin-notify@%n.service`; `expected-active.txt` | `cm-fleet/README.md` |
| Cardmarket weekly snapshot | Weekly snapshot view (`cm_prices.current_minimums`) built from `minimums.jsonl` (`run-engine.sh ingest --apply && publish --apply`) | `nespc` (user unit) | `pokoin-cm-price-publish.timer` | Monday 03:00 UTC | schema `cm_prices` in `pokoin_marketplace`; readers use `cm_prices.current_minimums` merged with `cardmarket_offer_minimums` | mail, `OnFailure=pokoin-notify@%n.service` | project `cm-price-engine` |
| Cardmarket watchlist | Multi-TCG priority products for per-condition capture (3,000 rows: one JSON line per `idProduct` with reason and rank), hot-reloaded every 5 min by `pokoin-cm-hub` and served via auth `GET https://relay.pokoin.com/watchlist` | `nespc` (user unit) | `pokoin-cm-watchlist.timer` | every 6 h (drop-in `20-dynamic-6h.conf`) | `/srv/pokoin/deploy/cardmarket/watchlist/watchlist.jsonl` | mail, `OnFailure=pokoin-notify@%n.service` | [site-side.md](../reports/cm-conditions/site-side.md) §6 W2 |
| Cardmarket offer minima, per day | Daily per-condition offer floors written with `"asked": true` into `daily-minimums-YYYY-MM-DD.jsonl` and loaded by `pokoin-cardmarket-catalog cm-daily --file <that file> --apply` | `nespc` (user unit) | `pokoin-cm-daily-load.timer` + `.service` | daily 03:20 UTC plus up to 10 min of jitter, after the watchlist and guides | `pokoin_marketplace.cardmarket_offer_daily` (migration 145), read on `nespc` & `pi-home` replica; `GET /api/marketplace-card-price-history` serves it as the card-desk graph's `cardmarketOffers` leg | mail, `OnFailure=pokoin-notify@%n.service` | [site-side.md](../reports/cm-conditions/site-side.md) §4 (schema), §6 W1/W3 |
| eBay | not built | — | — | — | — | — | [PRICING.md](PRICING.md) lists it as the owner's call |

## State

Read live on `nespc` on `2026-12-28`:

- **Cardmarket price guide**: running daily across all 22 games (`max(day) = 2026-12-28`).
- **Cardmarket fleet (`cm-fleet`, `https://relay.pokoin.com`)**: `cm-dump-receiver.service` runs `/home/nes/pokoin-deploy/cm-fleet/pokoin-cm-hub` on `127.0.0.1:18890`, exposed via Cloudflare Tunnel `pokoin-relay` (`pokoin-relay-tunnel.service`, token in `/srv/pokoin/secrets/relay-tunnel.token`). Always use **`https://relay.pokoin.com`** (`GET /healthz`, auth `GET /stats`, auth `GET /watchlist`, auth `POST /fleet/lease`, auth `POST /fleet/submit`, auth `POST /ingest/cm-page-dump`).
  - **Parent-First Facet-Coverage Scheduler** (`cm-fleet/src/bin/hub.rs`): leases at most one in-flight task per `id_product`, runs wildcard (`*`) before same-tier language siblings, and automatically marks siblings satisfied when `counts_complete=true` or both `NM pro` and `NM private` are observed on page 1 — eliminating duplicate per-card visits. Exponential backoff (`5m → 30m → 6h → 24h`) applies on `parse_empty`; `invalid_product` backs off all siblings for 24 h. Watchlist, needs, and `cm_products.json` hot-reload every 5 min.
  - **Live database state (2026-12-28)**:
    - `public.cardmarket_offer_minimums`: `1,640,438` facet rows across `9,022` products (updating continuously).
    - `public.cardmarket_offer_daily`: `744,110` rows across `10` days (`max(day) = 2026-12-27`).
    - `cm_prices.current_minimums`: Snapshot `4` (`28,669` facets / `1,124` products, published Monday `2026-12-28 03:03 UTC`).
    - Watchlist: `3,000` priority multi-TCG products refreshed every 6 h.
  - **Retired & deleted (2026-12-28)**: the legacy Node collector (`pokoin-cm-price-collector.service`), hourly `pokoin-cm-price-ingest.timer`, `pokoin-cm-rearm.*`, `pokoin-cm-clearance-keep.*`, `pokoin-cm-clearance-recover.*`, transient `cm-rec-*` units, and `/home/nes/cm-clearance-solve/` were stopped and deleted because they competed with `pokoin-cm-worker.service` on the same Chrome session.
- **Cardmarket pricer merge**: `fetch_cm_floors` (`pokoin-rust/crates/external/src/price_sources.rs`) merges live `pokoin_marketplace.cardmarket_offer_minimums` with weekly `cm_prices.current_minimums` (keeping the newer observation per facet).
- **TCGplayer**: newest day is `select max(day) from all_daily_prices where category_id = 3` in the `tcgprices` database on `nespc`; the graph table `tcg_graph_series` is brought up to date in place by the `nespc` user timer `tcg-graph-advance.timer` at 22:05 UTC and `call tcg_graph_series_rebuild()` is only the repair tool ([TCGCSV_PRICES.md](TCGCSV_PRICES.md), "Keeping it current").
- **CardTrader listings**: running nightly on `nespc` via `pokoin-all-cardtrader-daily.timer` (`POKOIN_AI_PYTHON=/home/nes/.venv-catalog/bin/python`).
- **Observability**: run `ssh nespc pokoin-logs cm` or `ssh nespc pokoin-logs tunnels` to inspect the hub, worker, offline parser, and Cloudflare/SSH tunnels.

## Conventions a new feed should follow

- A `pokoin-*` unit beside the others (`~/.config/systemd/user` on `nespc` for always-on user jobs — never on `nezopt`, which is on-demand only), installed under `~/pokoin-deploy/<name>/`, never run from a working checkout that other sessions edit.
- Database logins read at run time (container login or a mode-600 env file); nothing secret in a unit.
- `OnFailure=pokoin-notify@%n.service` for mail, and a `pokoin-ops hc-ping` drop-in when the job must also alert on NOT running.
- Raw source data is kept (snapshots, listing books, `minimums.jsonl`, `daily-minimums-YYYY-MM-DD.jsonl`); derived tables are rebuilt from it. Missing days stay missing: no value is invented or carried forward.
- Each feed has its own source status in the pricer, so one stale or failed feed never changes another feed's price.

## Gaps

- Alerts differ: TCGplayer reports through Telegram, the others through mail or hc-ping. The TCGplayer notifier (`notify_flareon.py`) has not been able to deliver since about 2026-10-21; 48 notices are queued and undelivered (finding PRICE-10). What every feed here now shares is `pokoin-ops sentinel --role nezopt`, which asks each graph source for its newest day and warns past its allowed age — the TCGplayer snapshot and graph table among them (`tools/pokoin-ops/src/feeds.rs`) — while a stale `tcg_graph_series` also fails the advance's own freshness assert, which mails.
- Core Cardmarket daemons (`cm-dump-receiver.service`, `pokoin-cm-worker.service`, `pokoin-cm-chrome.service`, `pokoin-relay-tunnel.service`) are monitored in `~/.config/pokoin/expected-active.txt`, while one-shot timers (`pokoin-cm-watchlist.timer`, `pokoin-cm-daily-load.timer`, `pokoin-cm-price-publish.timer`) still rely on `OnFailure` mail rather than dead-man pings.
- No single dashboard reads all feeds yet.
