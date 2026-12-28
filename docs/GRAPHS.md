# Graphs — every chart the site draws, the series behind it, what keeps it current

**Last checked: 2026-12-28.** Nine graphs draw a stored series on Pokoin, and they read it through
five endpoints. This page is the index: which component draws which line, which table
holds the series, what writes that table and when, and what the line shows when its writer is
late. Each pipeline has its own page, named in the last section. The two settings of the nightly
runner here were read off production on 2026-12-28 and say so; [docs/PRICE_DUMPS.md](PRICE_DUMPS.md)
holds the live row counts of the tables this page names.

## The graphs

| Graph | Drawn by | Series built by | Request |
|---|---|---|---|
| Card-page price history, five lines | `solid/src/components/desk/SoldPriceGraph.jsx` | `priceSourceSeries` in `market/src/price-history.js` | `GET /api/marketplace-card-price-history` |
| The sold days under those lines | `solid/src/components/desk/SoldPriceGraph.jsx` | `market/src/sold-sales.js` on the reply's `series` and `rows` | `GET /api/marketplace-card-sales` |
| Price-drop sparkline in a Poko chat message | `solid/src/components/PokoPriceDropAlertCard.jsx` | `market/src/price-drop-insights.js` on the same lines | `GET /api/marketplace-card-price-history` |
| Seller dashboard collection history | `solid/src/components/dashboard/CollectionHistoryPanel.jsx`, mounted by `solid/src/components/dashboard/SellerDashboardView.jsx` | `market/src/portfolio-history-cache.js` | `GET /api/marketplace-portfolio-history` |
| One graph per collection segment | `solid/src/components/dashboard/SegmentTable.jsx` | `market/src/portfolio-segments.js` | that same history answer, split in the browser |
| Top movers tiles | `solid/src/components/dashboard/TopMoversPanel.jsx` | `market/src/portfolio-movers.js` | `GET /api/marketplace-portfolio-movers` |
| Nav-hover assets sparkline | `solid/src/components/NavPreviews.jsx`, mounted by `solid/src/components/Chrome.jsx` | `market/src/portfolio-sparkline.js` | `GET /api/marketplace-portfolio-history` |
| News dashboard bars | `news/assets/news-dashboard.js` | the reply's `daily` | `GET /api/news-stats` |
| News article charts | `news/lib/charts.mjs`, called by `news/lib/blocks.mjs` | the series stored on the article | none |

### The card-page graph

One component draws it, and the price-history request is what feeds it:
`fetchCardPriceHistory` in `market/src/price-history.js` asks
`/api/marketplace-card-price-history?cardId=&from=&to&fields=graph`, always with the
`cmCondition`/`cmLanguage` of the picked facet and with `pkCondition`, `pkLanguage` and
`reverse=1` when those are picked. `solid/src/pages/Card.jsx` asks once per card, window and
facet: a cached window paints the first frame and the request goes out anyway, and an answer of
nothing is not cached.

Five named lines, each with its own rule for a day it has no price for
(`market/src/price-history.js`, drawn by `solid/src/components/desk/SoldPriceGraph.jsx`):

| Line | Legend word | `gapDays` | A day with no price of its own |
|---|---|---|---|
| `cardtrader_ask` | "CT lowest ask", dashed | 3 | the nearest day is quoted and named as the last known one |
| `tcgplayer` | "TCGplayer", or "TCGplayer · GRADE" when a picked grade was priced | 10 | the same; and when the price stopped while the source kept answering, the last point is carried flat and dotted to `lastObservedDay` |
| `cardmarket` | "Cardmarket trend" | 99 | the last published value is carried forward |
| `cardmarket_offers` | "Cardmarket · NM · EN" — named for the facet it was read for | 2 | nothing is quoted for it; a line with no days is not drawn at all |
| `pokoin` | "Pokoin" | 3 | the nearest day is quoted; the line is drawn only when the answer's grade and language equal the pick |

Two days more than `gapDays` apart are not drawn as a price move: the run breaks and a dotted
bridge joins the two ends (`soldGraphGapSegments` in `market/src/sold-graph.js`, drawn by
`solid/src/components/desk/SoldPriceGraph.jsx`). A weekly answer widens every `gapDays` by 7
(`graphGapDays`). The sold days are the other half of the same component and come from a second
request: `fetchCardSales` with `slices=1` (`market/src/api.js`), the days parsed by
`market/src/sold-sales.js`, one palette per language in `market/src/sold-graph.js`. The component's
empty paragraph is its own words — "No sold-card analytics yet for this printing." — unless the
desk has a more specific label, and a sales request that failed falls back to the browser's last
copy of the slices and labels the empty graph "Sold prices unavailable."
(`solid/src/components/desk/SoldPriceGraph.jsx`, `solid/src/pages/Card.jsx`).

The sold line has one opening rule and one honesty rule. The desk plots what its chips
pick, and with no pick of the visitor's it opens on Near Mint in the printing's own
language with the finish chips as `soldGraphView.flags` has them — unless that
combination has no sold day in the last 30 days while another combination of the same
card does: `soldOpeningFacet` (`market/src/sold-sales.js`) then moves the chips to the
one that differs in the fewest parts, the toggle before the language before the grade
and the newest sale day breaking a tie. It runs once per card, on the slices the desk
first has, and never over a pick, so a line that ended weeks ago cannot be the whole
graph. The price next to it says how old it is: `soldMarketNote`
(`market/src/card-desk.js`) reads `±n.n% vs the sale N days earlier` while the sale
behind it is a week old or newer, and after that `sold 06/11` — the word and the day
in the graph's own date style — with no percent beside it.

The window is one of 1m / 3m / 1y / all and defaults to 3m; the first day the desk will read
back to is 2024-02-08 (`market/src/price-history.js`). The graph is mounted for every visitor and
the sold days come to it from the cache first, but the five fetched lines, the "now" point and the
range control are Silver's: without that account `priceSourceSeries` is not asked, the cheapest
live listing is not passed, and pressing a range button does nothing
(`solid/src/pages/Card.jsx`). A cached history answer is given 1.5 s to arrive before the graph is
drawn at all (`GRAPH_HISTORY_WAIT_MS`).

### The price-drop sparkline

`solid/src/components/PokoPriceDropAlertCard.jsx` is a Poko chat bubble card, mounted by
`solid/src/components/ChatDock.jsx` and `solid/src/pages/Messages.jsx`. Its alert rows come
from `/api/marketplace-price-drop-alerts` (`fetchPriceDropAlerts` in `market/src/api.js`, sent
`cache: 'no-store'`). Opening a row issues one history request at the 3m range with the alert's
condition and language as both facets (`fetchCardPriceHistory`), and the chart is drawn from
whatever that answer holds: `buildDropChartStats` in `market/src/price-drop-insights.js` ranks
the five lines and takes the first one with at least two days inside the window; when none has
two, it draws the top-ranked line's own days instead. It reports the window's low, high and trend.
`buildSparklineGeometry` turns those days into a 280×86 curve with an area fill and a horizontal
line at the old and the new price (`solid/src/components/PokoPriceDropAlertCard.jsx`), and the card
switches between a 30-day and a 90-day window.

### The seller dashboard history, the segments, the movers, the sparkline

`CollectionHistoryPanel.jsx` draws the account's stored days: one smooth curve of each day's
`totalPkn`, a stepped underlay of the same days while the window is 400 days or less, an optional
liquidity band of the currency total under `assets.currencyPkn`, an end dot, a today line and a
hover crosshair. Its range buttons (1M to MAX) choose the window out of the days that are already
loaded and tell the segment table and the movers sheet which window to price; the series itself is
read once per user through `loadPortfolioHistory`
(`market/src/portfolio-history-cache.js`).

`SegmentTable.jsx` draws two graphs out of that same answer, split in the browser by
`market/src/portfolio-segments.js`: a sparkline of each segment's `valuePkn` days (`sparkPoints`,
`smoothPath`) and a segment-against-collection chart of percent change on one shared scale
(`versusPaths`), which answers nothing until one of the two series has a value.

`TopMoversPanel.jsx` draws the movers answer, one tile per card with a 120×34 sparkline
(`moverSpark`). The window is the graph's own preset — 30 days when nothing was picked — and
`days=max` prices the whole stored history instead of a day count; the endpoint returns 6 tiles
by default and at most 12, and a printing worth under 100 PKN at the end of the window is not a
mover (`market/src/portfolio-movers.js`,
`pokoin-rust/crates/accounts/src/handlers/portfolio.rs`,
`pokoin-rust/crates/accounts/src/domain/portfolio_history.rs`).

`market/src/portfolio-sparkline.js` is the nav hover's assets curve
(`solid/src/components/NavPreviews.jsx`): `sparklineGeometry` takes the last 30 stored days
(`previewHistoryMonth` in `market/src/portfolio-history.js`) into a 260×92 path and answers nothing
from fewer than two days. The same panel data is what `solid/src/pages/SellerHome.jsx` shows through
`solid/src/components/dashboard/SellerDashboardView.jsx`.

### The news graphs

`news/assets/news-dashboard.js` takes its endpoint from a `data-stats-api` attribute on its section
(`news/lib/pages.mjs`, the URL in `news/lib/site.mjs`) and appends `?days=`, with the visitor's
bearer token. It draws one bar per day from the reply's `daily` — an `<svg>` labelled "Views per
day", one `<rect>` per day, and a figure caption naming the window's first and last day — for 7, 30,
90 or 365 days, 30 by default. A visitor the API answers 401 or 403 sees an "Admins only." note and
no chart.
News **article** charts draw nothing live: the series is stored on the article record
(`record.market.charts`), rendered by `renderChart` in `news/lib/charts.mjs` through
`news/lib/blocks.mjs`. Three series is the ceiling, fewer than two x-values draws nothing, and a
bar chart's axis always starts at zero while a line may use a tight range.

## The series behind each request

### GET /api/marketplace-card-price-history

Six reads run at once for one answer (`card_price_history` in
`pokoin-rust/crates/catalog-api/src/sales/routes.rs`); the series live in these tables, and
this is what bounds each read.

| Line | Table | What bounds the read |
|---|---|---|
| CT lowest ask | `cardtrader_blueprint_daily_analytics` | the card's blueprint set, `observed_day` between `from − 1` and `to`, `min_price_pkn > 0` and `listing_count > 0` |
| Cardmarket trend | `cardmarket_price_guide` with `cardmarket_price_guide_runs` | the game's run days between `from` and `to`, and for each one the newest guide row at or before it — a change-only table, so that row can predate `from` |
| Cardmarket offers | `public.cardmarket_offer_daily` | the product id, `day` between the bounds, one condition and language; a non-reverse printing is read as first edition. How many rows the table holds, and how many days, is in [docs/PRICE_DUMPS.md](PRICE_DUMPS.md) |
| Pokoin | `marketplace_user_listing_events`, joined to `marketplace_user_listings` for the grade, language and rarity the events do not store | the card's own events: the last one before `from` per facet, then every one inside the window |
| TCGplayer | `tcgprices` (external database): `tcg_graph_series` and `tcg_graph_series_state`, falling back to the view `all_daily_prices` | the series table carries no day bound — the product's whole series is read and cut at `built_through`; only the fallback view is read between the bounds |
| FX | `fx_rates_daily` | the EUR→USD rates on or before `to`, oldest first, no lower bound |

The day window itself is set before any of that: a missing `from` starts at 2024-02-08, `to` is
today, a span over 3660 days, a `from` before 2024-01-01 and a `cardId` over 18 digits are
rejected (`parse_range` in `pokoin-rust/crates/catalog-api/src/sales/routes.rs`). A `fields=graph`
answer spanning more than 400 days comes back as weekly points (`GRAPH_WEEK_SPAN_DAYS` and
`thin_weekly` in `pokoin-rust/crates/catalog-api/src/sales/history_sources.rs`).

What is cached on this request:

| Layer | What it holds |
|---|---|
| Response header | `public, max-age=20, s-maxage=120`; `no-store` when any leg answered `unavailable` or `unconfigured` |
| In the API process | whether `cardtrader_blueprint_daily_analytics`, `cardmarket_offer_daily`, the two guide tables, `marketplace_user_listing_events` and `fx_rates_daily` exist at all, probed with `to_regclass` and reused for 10 minutes |
| The external database | one pooled connection for history reads with a 15 s statement timeout; `built_through` read at most once every 10 minutes; the fallback warns at most once a minute |
| The browser | `pokoin.cardPriceHistory.v3.` plus the facet, 32 answers in memory and 40 in `localStorage`, TTL 15 days (`market/src/price-history-cache.js`) |
| The edge | not one of `STALE_ERROR_PATHS`, so a failed origin is not answered from a stored copy (`pokoin-rust/crates/edge/src/edge.rs`) |

### GET /api/marketplace-card-sales

The desk asks `?cardId=&slices=1` for the graph, and that request carries the card id alone; the
facet parameters `condition`, `language`, `reverse`, `firstEdition` and `graded` go on the other
request of the same route, and a card id that is not digits is answered locally without a request
(`fetchCardSales` in `market/src/api.js`). `slices=1` answers series and rollups only
(`card_sales` in `pokoin-rust/crates/catalog-api/src/sales/routes.rs`).

| Series | Table | What bounds the read |
|---|---|---|
| The graph's days, `series` and `rows`, the per-language medians, `byCondition` / `byLanguage` | `cardtrader_sold_daily` in the card's game database | the card's blueprint set and the picked facet, ordered by day: every day the table holds, with no date bound. The 120 default and 500 cap belong to the sales list, not to the series |
| The same days when that table is missing or empty | `marketplace_price_observations` | the same blueprint set, `source = 'cardtrader_removed_sale'`, `price_pkn > 0` and the sold-once rule, one `percentile_cont(0.5)` per day, again with no date bound |

`Cache-Control: public, max-age=20, s-maxage=120` for the Pokémon game, and an answer that says
`soldData: "unavailable"` when the read failed. The browser keeps it under
`pokoin.cardSales.v12.`, one key per card, 32 answers in memory, TTL 15 days, and the desk writes
that copy from the slices it read and falls back to it when the request fails
(`market/src/sold-sales-cache.js`, `solid/src/pages/Card.jsx`). The path is one of the edge's `STALE_ERROR_PATHS`
(`pokoin-rust/crates/edge/src/edge.rs`, [docs/RUST_RUNTIME.md](RUST_RUNTIME.md)).

### GET /api/marketplace-portfolio-history, and ?refresh=1

This series is not in Postgres. It is one Firestore document, `portfolio_history/<uid>`
(`pokoin-rust/crates/accounts/src/handlers/portfolio.rs`), and the prices inside it come from
`cardtrader_sold_daily`, read with an upper day and no lower one (`SOLD_BY_BLUEPRINT_SQL` in
`pokoin-rust/crates/accounts/src/domain/portfolio_history.rs`). The days it stores are keyed at
three resolutions: every calendar day for the most recent 400, Mondays plus every holding, wallet
and freeze date between 400 days and 3 years, and the 1st of each month out to 20 years
(`series_keyframe_dates`, `HISTORY_DAYS`, `WEEKLY_WINDOW_DAYS`, `MAX_HISTORY_DAYS`). The document
has a segment budget of 600,000 bytes because Firestore refuses a document past 1 MiB, and what
does not fit is dropped with `segmentsTruncated`.

Every response is `Cache-Control: private, no-store`, errors included. A stored series younger
than 15 minutes answers immediately and is recomputed behind the reply; older than that, the
recompute is awaited for the first reader and per-uid work is deduped so one uid has one refresh
in flight; `?refresh=1` skips the 15-minute window (`portfolio_history_inner`,
`spawn_history_refresh`). The browser sends one request per SPA life per user, keeps a
`pokoin.portfolioHistory.v1` `localStorage` copy accepted for 30 days, and asks twice more at 5 s
and 10 s while the painted series ends before today (`market/src/portfolio-history-cache.js`);
`fetchPortfolioHistory` sends `cache: 'no-store'` (`market/src/api.js`).

`GET /api/marketplace-portfolio-movers?days=` stores nothing of its own: it prices the window from
the same read model the history series uses — the seller's holdings and the Pokémon sold book —
and answers empty movers when there is no book to rank
(`portfolio_movers_inner`, `pokoin-rust/crates/accounts/src/handlers/portfolio.rs`). It is
`private, no-store` as well.

### GET /api/news-stats

Six aggregate statements over one table, `public.news_events`, on the API read pool
(`pokoin-rust/crates/admin-api/src/analytics/news_stats.rs`): articles, read depth, active time,
daily views, positions and overall totals. The window is `?days=`, default 30, clamped to
1..=365 (`clean_days`). The answer is `Cache-Control: private, no-store` and a caller who is not
an admin gets 401 or 403 (`caller_is_admin`). `news_events` rows are the reader beacons:
`POST /api/news-event` inserts one row per event
(`pokoin-rust/crates/admin-api/src/analytics/news_event.rs`,
`scripts/sql/111_news_events.sql`).

## Upkeep

| Series | Written by | Where and when it runs | New days or recompute |
|---|---|---|---|
| `cardtrader_blueprint_daily_analytics` | `refresh_cardtrader_blueprint_daily_analytics(day)`, called through `docker exec … psql` by the `analytics` stage of `scripts/run-all-cardtrader-daily.sh`, then the same function in each satellite database that has it | `nespc` user unit `pokoin-all-cardtrader-daily.timer`, 23:00 UTC; the stage runs only when `POKOIN_DAILY_ANALYTICS` is on, and its day is the run root's date, else yesterday. The stage is off in the script and on on the server (measured 2026-12-28) | recomputes: the day's rows are dropped and rebuilt from `cardtrader_blueprint_listing_cache` and `cardtrader_blueprint_population_daily` (`scripts/sql/161_daily_analytics_from_listing_cache.sql`) |
| `cardtrader_sold_daily` | two jobs. `pokoin-cardtrader-sold`, run by the `sold`, `sold-magic` and `sold-pokemon` stages of the same runner, and the Oracle-side `pokoin-cardtrader-daily-market-refresh` | the runner at 23:00 UTC, the Oracle job at 01:00 UTC; the ownership table `cardtrader_sold_daily_owner` decides who owns a day (`pokoin-rust/apps/cardtrader-sold/src/db.rs`, migration 153). The Pokémon sold stage is off in the script and set to start 2026-12-03 on the server (measured 2026-12-28) | recomputes: a night deletes its days and writes them again, 16 nights are replayed and the first 4 only warm the live book, so a day stops changing once it leaves the 10-day correction window (`pokoin-rust/apps/cardtrader-sold/src/run.rs`, `docs/CARDTRADER_DAILY_DUMP.md`) |
| `marketplace_price_observations` | `refresh_cardtrader_market_listing_snapshots`, which archives a listing that vanished from the book as an inferred sale under `source = 'cardtrader_removed_sale'` | the Oracle `pokoin-cardtrader-daily-market-refresh` unit, daily at 01:00 UTC (`docs/PRICE_DUMPS.md`, `tools/pokoin-ops/src/hc.rs`) | adds rows; a night inside the 10-day correction window re-attributes what it archived, and the sanitizer scripts under `scripts/sql/` rewrite past days (`scripts/sql/163_keep_quantity_decreased_sales.sql`) |
| `cardmarket_price_guide`, `cardmarket_price_guide_runs` | `pokoin-cardmarket-catalog guides --apply` in `pokoin-cardmarket-guides.service` | `nespc` user timer, 02:45 UTC plus up to 10 minutes of jitter | adds rows: a price is recorded only when it differs from the previous guide, and one run row per game and day (`pokoin-rust/apps/cardmarket-catalog/src/db.rs`) |
| `cardmarket_offer_daily` | `pokoin-cardmarket-catalog cm-daily --file … --apply`, twice: yesterday's file then today's | `nespc` user timer `pokoin-cm-daily-load.timer`, 03:20 UTC plus up to 10 minutes of jitter, `Persistent=true` | upserts per facet and keeps the newest observation, so replaying a rewritten file cannot roll a day back (`pokoin-rust/apps/cardmarket-catalog/src/db.rs`) |
| `marketplace_user_listing_events` | `marketplace_user_listings_audit()`, a trigger on `marketplace_user_listings` | live, on every listing insert, update or delete | appends one event row per change (`scripts/sql/listing-pipeline.sql`) |
| `fx_rates_daily` | `pokoin-api job fx-rates-daily` | the `fx-rates-daily` CronJob on the overflow cluster, `30 16 * * *` (`infra/k3s/pokoin-overflow.yaml`) | upserts a 90-day ECB pull keyed on `(day, base, quote)` (`pokoin-rust/apps/api/src/jobs/fx_rates.rs`) |
| `news_events` | `POST /api/news-event` | live, while a reader scrolls | appends one row per beacon |
| Firestore `portfolio_history/<uid>` | the API itself | only when that user loads the dashboard, the seller home or the nav preview | recomputes the whole stored window for that uid |
| `tcgprices` `tcg_graph_series`, `tcg_graph_series_state`, `all_daily_prices` | the TCGplayer CSV pipeline; the series table is advanced in place by `call tcg_graph_series_advance()` | `nespc` user timer `tcg-graph-advance.timer`, daily at 22:05 UTC, after the day's prices have arrived (about 21:30 UTC) and before the 23:00 UTC CardTrader run; the whole rebuild (`call tcg_graph_series_rebuild()`) stays the repair tool. The rest: [docs/TCGCSV_PRICES.md](TCGCSV_PRICES.md) "Keeping it current" | advances in place: the days after `built_through`, the last three built days, and the months an import queued in `tcg_graph_series_dirty` |

## Lateness

| Series | When its writer is late, the graph shows | Alert |
|---|---|---|
| `cardtrader_blueprint_daily_analytics` | The ask line ends one or more days before the window's end; a hover past its last day quotes the nearest ask as the last known one. If the table does not exist the leg answers `empty`, the line has no days, and no line is drawn; if the query fails the leg answers `unavailable` and the whole response turns `no-store`, so a cached copy is not refreshed either | `pokoin-ops hc-ping` at the start and the end of the nightly runner (`deploy/ops/nezopt-user/pokoin-all-cardtrader-daily.service.d-alerts.conf`), checked as `nezopt-all-cardtrader-daily` — daily period, 13 h of grace (`tools/pokoin-ops/src/hc.rs`), plus `feed.cardtrader-ask` — newest `observed_day` at most 2 days old (`tools/pokoin-ops/src/feeds.rs`) |
| `cardtrader_sold_daily` | The sold days stop at the last written day, and the newest two days fill in over the following nights (3 complete absences). A read that fails leaves the desk on the browser's copy of the slices, and with no copy to fall back on the graph is empty under "Sold prices unavailable." | the same runner ping, plus `oracle-cardtrader-daily-market-refresh` — daily period, 36 h of grace (`tools/pokoin-ops/src/hc.rs`), and `feed.cardtrader-sold` — newest day of `cardtrader_sold_daily_owner` at most 2 days old (`tools/pokoin-ops/src/feeds.rs`) |
| `cardmarket_price_guide` | Nothing changes on the graph: a product whose price did not move has no new row on a good day either, and the trend line carries its last published value across the window. A missing table answers `empty` and drops the line | `pokoin-cardmarket-guides.service` is `OnFailure=pokoin-notify@%n.service`, so a failed run mails; a run that never started does not. `feed.cardmarket-guide` — newest `cardmarket_price_guide_runs` day of the game at most 1 day old (`tools/pokoin-ops/src/feeds.rs`) |
| `cardmarket_offer_daily` | Days go missing and the line breaks: `gapDays` 2 with no carry means a day the table has no rows for quotes nothing, and a series with no days is not drawn at all | `pokoin-cm-daily-load.service` is `OnFailure=pokoin-notify@%n.service` and the unit itself fails when a file it needs is missing; `Persistent=true` makes a missed timer run late rather than not at all. `feed.cardmarket-offers` — newest `cardmarket_offer_daily` day at most 2 days old (`tools/pokoin-ops/src/feeds.rs`) |
| `marketplace_user_listing_events` | Nothing is late: the trigger writes on the listing write itself. A card with no events up to the window's end has no Pokoin line at all, and a listing that was deleted since has an unknown facet, so a faceted pick leaves it out while an un-faceted one still counts it | `tools/pokoin-ops/src/hc.rs` and `tools/pokoin-ops/src/feeds.rs` register no check for it |
| `fx_rates_daily` | Invisible: the read takes the last rate on or before the window's end with no lower bound, so the conversion carries on at an old rate. The pricer's own rule for the same table is 10 days (`docs/PRICING.md`) | the failed-CronJob push: a k3s Job that fails warns within an hour (`docs/BACKUPS_AND_ALERTS.md`); `pokoin-ops` registers no dead-man ping for it (`tools/pokoin-ops/src/hc.rs`), but `feed.fx` — newest EUR/USD day of `fx_rates_daily` at most 5 days old (`tools/pokoin-ops/src/feeds.rs`) |
| `tcgprices` | The series is read up to `built_through` and the days after it come from the view, so an advance that did not run shows as a longer tail from another table; a failed series read answers the whole range from the view, with at most one warning a minute | `feed.tcg-graph` — the graph table at most 2 days behind its source and no import range queued longer than 36 h — and `feed.tcg-snapshot` — its `source_through` at most 2 days old — both read from `tcg_graph_series_health()` (`tools/pokoin-ops/src/feeds.rs`), and `tcg-graph-advance.service` fails on `tcg_graph_series_assert_fresh()`, which mails. No hc.rs slug watches it (`tools/pokoin-ops/src/hc.rs`) |
| Firestore `portfolio_history/<uid>` | The stored days stop at the day it was last computed for. `no-store` on every response means the browser's 30-day `localStorage` copy is what survives an outage, and a window nobody opens is never recomputed | nothing is scheduled, so nothing can fail: an API that cannot recompute leaves the panel on its empty state (`solid/src/components/dashboard/CollectionHistoryPanel.jsx`) |
| `news_events` | A day with no beacons is simply not a bar: `daily` holds only the days that have rows, and no rows at all leaves the figure saying "No data yet for this period." | `tools/pokoin-ops/src/hc.rs` registers no check for the beacon |

The checks above are the ones `pokoin-ops` knows about: every dead-man slug, its period and its
grace are constants in `tools/pokoin-ops/src/hc.rs`, created by `pokoin-ops hc-provision`
([docs/BACKUPS_AND_ALERTS.md](BACKUPS_AND_ALERTS.md)). A failed unit mails through
`pokoin-notify@.service`, which also hits that unit's dead-man `/fail` as a second path, and the
Secretary push reports a failed k3s Job in `pokoin-overflow` within an hour. Beside the pings,
`pokoin-ops sentinel --role nezopt` asks most of the sources above for their newest day
(`tools/pokoin-ops/src/feeds.rs`): the ask line, the sold days, the guides, the offer minima,
EUR/USD, and the TCGplayer snapshot and graph table, each under the age its row names. One stale run
is only reported on the second run that sees it, and a source that cannot be read says so instead of
clearing its own key. What nothing watches is `marketplace_user_listing_events`, the Firestore
`portfolio_history` days and `news_events`: the first two are written as the site is used, and the
last is a beacon. The three Cardmarket timers and the nightly runner have no slug of their own
beyond the runner's: what watches them is `OnFailure=` mail, those feed keys, and the sentinel's list
of units that should be running — the repository's copy for this host is
`deploy/ops/nezopt-user/expected-active.nespc.txt`, and it names the Cardmarket worker and the
dump relay, not the guides or offer-load timers.

## Where each source is documented

- [docs/CARDTRADER_DAILY_DUMP.md](CARDTRADER_DAILY_DUMP.md) — "Sold graph": the nightly runner,
  its stages and defaults, the roll table, the 16-night replay, the correction window and the
  ownership handover.
- [docs/TCGCSV_PRICES.md](TCGCSV_PRICES.md) — "The graph series table": the series and the view,
  `built_through`, the fallback, and how a rebuild is run.
- [docs/PRICE_DUMPS.md](PRICE_DUMPS.md) — the Cardmarket guides and the offer-minima load: their
  units, their timers and what state each table is in.
- [docs/PRICING.md](PRICING.md) — "Price sources": the feeds the *pricer* reads, including the
  sellers table `cardmarket_offer_minimums`, which is not what the card graph's offers line reads.
- [docs/MARKET.md](MARKET.md) — "Listing pipeline" for the events the Pokoin line reads, and
  "Segment graphs" for how the segment answer is built.
- [docs/PORTFOLIO_SEGMENTS.md](PORTFOLIO_SEGMENTS.md) — the stored document's budget, freezing,
  and when a day's segments can miss its total.
- [docs/GAMES.md](GAMES.md) — which game database a card's sold graph reads.
- [docs/NEWS_PUBLICATION.md](NEWS_PUBLICATION.md) — the reader beacon, `news_events`, and the
  admin-only stats endpoint.
- [docs/BACKUPS_AND_ALERTS.md](BACKUPS_AND_ALERTS.md) — the dead-man pings, the notify unit, the
  sentinel and the Secretary push.
- [docs/RUST_RUNTIME.md](RUST_RUNTIME.md) — the edge cache and the routes it may answer from a
  stale copy.
- [docs/NEZOPT_OVERFLOW.md](NEZOPT_OVERFLOW.md) and [docs/API.md](API.md) — where these jobs run
  and which route serves what.
