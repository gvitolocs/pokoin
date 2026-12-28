# TCGplayer daily prices

The source is TCGCSV's daily dump of every TCGplayer category, in USD. TCGCSV
publishes one dump per day at about 20:05 UTC and carries its timestamp in
`last-updated.txt`. It serves only the newest day, but its dated archives are
served again and hold every day back to 2024-02-08, so a day that was never
pulled can be imported with the tool described below.

The pull is a system unit on the Oracle host. `tcgcsv-daily.timer`
(`OnCalendar=*-*-* 10..23:40:00 Europe/Copenhagen`, one tick every hour from
10:40 to 23:40 Copenhagen) fires `tcgcsv-daily.service`, which runs
`/home/ubuntu/tcgprices/current/oracle_daily_update.py`. `current` is a symlink
into `/home/ubuntu/tcgprices/releases/`; since 2026-11-19 it points at release
`20261119-publication-gate-2`. The host runs Python 3.10 and a release's tests
are run on the host before the symlink is switched. The source repository is
`tcgprices` on nezopt (`/home/nez/mnt/mybook/Projects/tcgprices`, no remote);
full operational instructions are in that project's README.md.

The downloaded snapshot is copied to nezopt
(`/home/nez/mnt/mybook/tcgprices/tcgcsv/snapshots/`) and imported there into the
`tcgprices` database (container `tcgprices-postgres-15t`). The pipeline
archives complete TCGCSV snapshots, imports every price row and refreshes
explicit CardTrader TCGplayer links from all local Pokoin game catalogs.
Neither CardTrader prices nor public IDs change. The API reads the views
`all_daily_prices` and `latest_prices`
(`pokoin-rust/crates/catalog-api/src/sales/tcgcsv.rs`).

## The gate: when a day's prices appear

Every tick answers `idle`, `probe` or `download`. It is idle while the last
transferred snapshot is younger than 20 hours; after that it probes
`last-updated.txt` once per tick and downloads only when the upstream stamp is
newer than the stamp of the last transferred snapshot. The gate keys on the
publication, not on the previous run.

Publication at about 20:05 UTC is followed by the first tick at 20:40 UTC
(21:40 Copenhagen in winter, 22:40 in summer). Download and import take about
45 minutes, so day D's prices are on the site at about 21:30 UTC on day D.
Before 2026-11-19 the job pulled at most once per 24 hours from the last check,
so the pull drifted an hour later every day — 10:10 to 15:10 Copenhagen in ten
days — and a day's prices appeared the next afternoon.

## When a pull fails

A failed download does not move the gate; it is retried at the next hourly tick,
at most 3 download attempts per publication. A snapshot that was downloaded but
cannot be transferred or imported is retried at most 6 times per stage and then
set aside, so the next publication is still fetched. Corrupt state files are
moved aside as `<name>.corrupt-<stamp>`. The journal
(`journalctl -u tcgcsv-daily.service` on the Oracle host) and
`/home/ubuntu/tcgprices/state/oracle-status.json` carry the failing stage, the
attempt number and the error's type and message.

## Missing days

2026-11-12 and 2026-11-15 are held as daily snapshots today. The pulls of
2026-11-13 and 2026-11-16 failed and, under the old gate, the next run fetched
the next day instead. The
cause was a race in the downloader: worker threads changed a set's record while
the main thread was writing the manifest (`dictionary changed size during
iteration`). It was fixed on 2026-11-19 — workers return their result and only
the main thread writes the manifest. The only days since 2026-09-16 without a
daily snapshot were 2026-12-16 and 2026-12-17, and those were filled from the
archives.

## Alerts (not working)

The job's notices go through `notify_flareon.py` on nezopt. Since about
2026-10-21 that notifier cannot deliver: it depended on a container that no
longer exists. 48 notices are queued and undelivered. This is open as finding
PRICE-10.

## Checking freshness by hand

Read-only, in the `tcgprices` database, the newest day is
`select max(day) from all_daily_prices where category_id = 3`. On the Oracle
host, `systemctl list-timers tcgcsv-daily.timer` names the next tick, and
`journalctl -u tcgcsv-daily.service` with
`/home/ubuntu/tcgprices/state/oracle-status.json` show the last runs. The card
page's graph thins long ranges to one point per week, so the last plotted
TCGplayer point can be a few days before the newest day in the table: that is
the graph, not the feed.

## Configuration and readers

Configure `TCGCSV_DATABASE_URL` for the separate `tcgprices` database using the
restricted `tcgcsv_pokoin_reader` account through the private Nezopt/Pi tunnel.
The mode-600 connection file is on Nezopt at
`/home/nez/mnt/mybook/tcgprices/postgres/pokoin-reader.env`. Do not commit it.
`TCGCSV_DATABASE_SSL=0` is for the localhost SSH-tunnel connection only.

`marketplace-price-check` adds `tcgplayer` (all quotes for mapped products and
variants) and `tcgplayerStatus` to each existing item. Existing fields retain
their previous behavior. The `tcgplayer` quotes stay in USD. Since 2026-11-07
the comp's `sources.tcgplayer` block also converts them for the pricer, at
the newest ECB rate (`fx_rates_daily`), and only a strategy whose source the
seller set to TCGplayer uses it (docs/PRICING.md "Price sources").
Condition/language are explicitly unspecified.
Inventory shows the available market-price range and each variant/timestamp.
Failure of this independent feed leaves existing price sources available.

Authenticated `GET /api/marketplace-tcgplayer-history?cardId=248668&from=2024-02-08&to=2026-09-30`
returns all observed days and subtypes for that public card in the request's
game context. Missing days stay missing. Historical coverage is Pokemon EN
from February 8, 2024 and Pokemon JP from December 11, 2024 to September 15,
2026. All games have the September 30 snapshot; September 16–29 are absent.
Other-game history accumulates from future successful daily snapshots.

The initial run created 270,359 explicit links across 25 inspected databases;
16 games have matched quotes. Catalogs without IDs remain unmapped and their
original price rows remain in the separate source store. No fuzzy identity
matching, fabricated condition prices or synthetic sales are introduced.
Pokémon printings CardTrader leaves unlinked are filled by the Rust
set + collector-number + name matcher, tagged `match_source = 'pokoin-matcher'`
(99.9% agreement with CardTrader on a blind holdout); see
[TCGPLAYER_MATCH.md](TCGPLAYER_MATCH.md).

Validation: six API/helper tests, compiled inventory JSX, real read-only latest
and historical database queries for Mew (2 variants, 1,858 observations), and
rejected reader UPDATE. The history handlers are native Rust
(`pokoin-rust/crates/catalog-api/src/sales`; price check in `crates/external`). Deploy the API with `scripts/deploy-pokoin-rust.sh`
and the SPA with `scripts/deploy-web.sh` from the exact pushed `origin/main` commit.

The existing card desk and its CardTrader inferred-sale graph retain their
layout and source contract from `docs/MARKET.md`. Imported listing asks and
TCGplayer quotes are available separately to Poko and the MyPokoin pricer.
Source variants remain separate and missing daily observations stay missing.
Listing asks never enter the sold-price calculations.

Pi reads the separate price database through the private reader SSH tunnel.
`scripts/nezopt-k3s.sh sync` rewrites that localhost connection to the private
Docker address `172.31.250.11:5432` for overflow pods, preserving the restricted
reader account. Both API paths need a live read-only quote query after deploy.

## Public card-desk price history

`GET /api/marketplace-card-price-history?cardId=824942&from=2024-02-08&to=2026-10-02`
is a public, bounded (maximum 10 years), read-only endpoint for one exact public
printing. It resolves `marketplace_search_candidates.card_id` to `ct_id`; it
never derives an identity with arithmetic or blends same-artwork languages.
Each independent source has `available`, `empty`, `unavailable` or `unconfigured`
status; a TCGCSV outage leaves CardTrader analytics available.

`cardtrader.days` exposes only **lowest listed ask PKN**, with listing/copy/seller
counts, from the existing `cardtrader_blueprint_daily_analytics` dump rollup.
That legacy rollup copies the cheapest cache into all four price columns: its
`median_price_pkn` is not a measured median and must not be displayed as one.
Quote `day` is the actual `refreshed_at` UTC date. `dumpDay` preserves the rollup's
previous-day pipeline bucket, and `sourceTimestamp` preserves its exact refresh.
These are blueprint-wide asks, not condition/language-specific or transactions.
No values are inserted into `marketplace_price_observations` or sold history.
For CT 412471 / public 824942, actual refresh dates September 30, October 1 and
October 2 contain lowest asks 13128, 12128 and 11128 PKN respectively.

`tcgplayer.series` preserves separate product/category/subtype groups and exact
USD decimal strings. It reuses the existing explicit product crosswalk and
`all_daily_prices`; missing days remain missing and one observation stays one
point. Existing `marketplace-card-sales` behavior is unchanged. The authenticated
TCGplayer inventory history route remains available independently.

`pokoin.days` is Pokoin's own market: the cheapest live native listing at the end
of every UTC day, `{day, lowestAskPkn, listingCount}`, read with one statement
from `marketplace_user_listings_events` through the existing
`marketplace_user_listing_events_card_day_idx`. It is an ask, never a sale, and
joins no sold calculation. A database without that table answers
`pokoin.status = "empty"`, the same degradation the other legs use (PH-02
`table_presence`), with no failed statement.

`?fields=graph` trims the answer to what the desk plots — one number per source
per day, the one TCGplayer series `reverse` picks and the Cardmarket trend of
that same facet — and thins a span over 400 days to one point per ISO week,
marked `"bucket": "week"`. Without the parameter the full shape above is
unchanged.

That one TCGplayer entry gains two fields when its market price stopped before
the source did: `lastObservedDay`, the last day TCGplayer answered the series at
all, and `lastListing` — `{day, lowPkn}` — the ask of the newest such later day
whose `lowPrice` is above zero and converts through the same rate its
`marketPkn` used: a dead quote on the last of them passes the word to the older
day that has one, and no other part of that day is sent, because the desk plots
PKN alone. A series priced through its last day carries neither field, and so
does one with no priced day at all: a line the graph cannot draw has nothing to
carry. `days` is what it always was: only the priced days. The desk draws the
line flat to `lastObservedDay` and quotes `lastListing` under it, naming the day
of the quote whenever the hover is on another, so an ended price and an ended
source are not the same picture.

Deploy through `scripts/deploy-pokoin-rust.sh` from the exact integrated
`origin/main` commit. TCGCSV reader configuration is optional to the CardTrader feed.

The inventory pricer also resolves CardTrader identities through the exact public
candidate mapping. Its listed-ask and sold-median queries use mapped blueprint
IDs, then re-key their outputs by the requested public ID; numeric division and
raw public-ID/blueprint collisions never choose a different printing. Native
listings and TCGplayer links retain their own public-card identities.

The inventory pricer adds `cardtraderListed` for each item: up to 30 observed
UTC days of the existing dump's lowest asks, source refresh timestamp, assigned
dump day and listing/copy/seller counts. One bulk mapped-blueprint query supplies
all requested cards. These are aggregate asks across facets, not a replacement
for condition-matched live offers or sold medians. Missing analytics leave those
existing comps unchanged; automated pricing must never silently use USD quotes
(a TCGplayer strategy is the seller's explicit choice, converted at a dated
ECB rate) or treat aggregate dump asks as condition-specific realized sales.

## The graph series table

The card page's "All" graph — `fields=graph` on
`/api/marketplace-card-price-history` — reads the TCGplayer line from
`tcg_graph_series` instead of `all_daily_prices`. One row per
`(product_id, category_id, subtype)` carries every observed day up to
`built_through` (the single row of `tcg_graph_series_state`) as a
`market_cents` array starting at `first_day`: a null element is a day the view
has no row for, `-1` is a day whose market price is null, any other value is
the price in cents. A series row may carry no subtype, because 834,980 source
rows have none, and the merged order sorts that null last the way `ORDER BY`
does. Days after `built_through` still come from the view. The
API keeps `built_through` in process memory for 10 minutes and falls back to
the view for the whole range — one warning at most per minute — when the state
row or either table is missing or the series query fails, so a request never
fails because of the new table. Every other reader — the full price-history
response, the authenticated TCGplayer history route and the accounts price
reads — keeps reading `all_daily_prices`.

### Keeping it current

The table is kept current every day, in place. `call tcg_graph_series_advance()`
re-reads the days after `built_through`, the last three built days for late
corrections, and any month a history import changed. It writes only the series
whose content changes, checks a sample against the price view before it
commits, and is one transaction. Its result is defined as equal to what a full
rebuild through the same day gives, and the price project's test file checks
that case by case. A history import needs no rebuild by hand afterwards: a
trigger on the import record (`history_month_imports`) notes the imported month
in a queue (`tcg_graph_series_dirty`), and the next daily run takes it in. When
the queue covers more than 62 days — a bulk import of many months — the daily
run leaves it, says a rebuild is needed, and still brings the newest days up to
date; the freshness check below then fails until
`call tcg_graph_series_rebuild()` has been run. That rebuild stays as the repair
tool. Rebuild and daily run take the same lock, so they never run at once; the
second one fails at once with a message.

The daily run is the user timer `tcg-graph-advance.timer` on the database host
(`nespc`), firing daily at 22:05 UTC: after the day's prices have arrived
(about 20:05 UTC, live about 21:30) and before the 23:00 UTC CardTrader run. The
service calls the advance and then `call tcg_graph_series_assert_fresh()`, which
fails the unit, and so mails, when the table is more than 2 days behind its
source, when a queued month has waited more than 36 hours, or when no run has
looked at the table within 36 hours.
`select * from tcg_graph_series_health()` returns one row — `built_through`,
`source_through`, `days_behind`, `dirty_ranges`, `oldest_dirty_at`, `built_at` —
from stored values only, so it is cheap to poll.

Measured on production on 2026-12-28: the first run took in 28 November to
27 December (30 days, 19.2 million rows) in 6 min 43 s, and a daily run of three
days with nothing changed takes about 2 min 20 s. The table then held 707,449
series and 508 million points, built through 2026-12-27. The API needed no
change: it already reads the series up to `built_through` and the days after it
from the view.

## History from the dated archives

The daily pull only ever sees the newest publication, so a day it missed is gone
from the feed. TCGCSV's dated archives are the way back: one solid 7z per day,
`prices-YYYY-MM-DD.ppmd.7z` (PPMD, 2 to 5 MB, 50 to 110 MB unpacked), one for every day
from 2024-02-08 up to the present, each holding
`YYYY-MM-DD/<categoryId>/<groupId>/prices`. `pokoin-tcgcsv-archive`
(`pokoin-rust/apps/tcgcsv-archive`) reads those days and writes text — a report, or the
one `psql` transaction that imports a month. It opens no network connection, no database
connection and reads no credentials. It never unpacks anything itself: it runs the external
`7z` twice per day, once as `7z l -slt` to learn what the archive holds and once as
`7z x -y -o<dir>` into a folder of its own under `--work`, and it compares that folder with
the listing before it reads a row — one top-level entry, named for the day the archive is
named for, holding exactly the files the listing named. A member of that listing counts as a
file when the first word of its `Attributes` line has no `D`, which is how the 7-Zip the tool
has been run with writes it: 26.00 and 26.06. With another version the first thing to do is
`inspect` a few days and read what it reports. An extraction that ended 0 with half a tree is
a refused day, not a short one. The folder leaves with the run, also when the day inside it
could not be read; a folder that cannot be removed is said on standard
error with the path to delete by hand, and the run does not end clean. `--seven-zip` names
the program when `7z` is not the one on `PATH`.

Inspect before importing anything. It writes one JSON report and no SQL:

```bash
pokoin-tcgcsv-archive inspect --archives /home/nes/data/tcgprices/tcgcsv/archive \
    --from 2024-02-08 --to 2024-02-29 \
    --work /home/nes/data/tcgprices/tcgcsv/archive-work \
    --report /home/nes/data/tcgprices/tcgcsv/archive-work/report.json
```

For each day of the span the report carries the archive's file name, byte size and
SHA-256, the number of `prices` files, and rows and groups per category, with the totals
per category and overall. A day the folder does not hold is listed as `missing`; a day that
failed is listed with its error and the run goes on, ending non-zero so nobody reads a
clean report out of a month that was not clean. Days are processed in date order, and the
same files give the same report on every run — the report holds no timestamp of the run
that made it. Without `--from` and `--to` the span is the input's own first and last day,
and a span of more than 4000 days is refused as a report nobody reads.
`--unpacked` reads a folder of already unpacked day trees instead of archives, which is
what the tests use, so they need no `7z`.

Names are read strictly, in both inputs. An archive-shaped name that is not a real date —
`prices-2024-02-8.ppmd.7z`, or `prices-2024-02-16.ppmd.7z.part` left by a stopped
download — refuses the run instead of going unnoticed, and a `--unpacked` root holds
nothing but day folders. Category and group folders are plain digits with no leading zero,
and a symbolic link anywhere in a tree is refused: none of that is something a dated dump
holds.

Then one month at a time, piped straight into the database:

```bash
set -o pipefail
pokoin-tcgcsv-archive sql --archives /home/nes/data/tcgprices/tcgcsv/archive \
    --month 2024-03 --work /home/nes/data/tcgprices/tcgcsv/archive-work |
    psql -X -d tcgprices
```

Most months need no bounds, because the archives hold every day of them. The first and the
last month of the archive do: February 2024 is run as `--month 2024-02 --from 2024-02-08`,
and December 2026 as `--month 2026-12 --to 2026-12-26`. `set -o pipefail` belongs before the
pipe: a month the tool refuses writes no script at all, and `psql` handed an empty stream
exits 0, so without it a refusal reads as a finished import.

`sql` writes the whole month's script to standard output and nothing else — progress
goes to standard error. It reads and checks the entire month into a spool file before its
first byte, so a month that is refused anywhere leaves no half script behind, and what it
does write is one `BEGIN; … COMMIT;`, so a pipe that stops halfway commits nothing.
`--from` and `--to` narrow which days of the month are read, and the run refuses a span
whose calendar days the input does not hold: an import row that claims a month with holes
in it would tell `all_daily_prices` those days are covered. Months and days are taken
between the years 2000 and 2100.

The script asks for its own safety instead of leaving it to the flags on the command line.
It opens with `\set ON_ERROR_STOP on`, `SET client_encoding = 'UTF8'`, `BEGIN` and
`SET LOCAL lock_timeout = '15s'`: a month it refuses is an error and a non-zero `psql`
exit, never a month that looks imported, and the partition and its indexes wait only
briefly for a lock the site's readers hold rather than queueing the database behind the
import. In order, inside it:

- the month's partition `historical_prices_YYYY_MM` and its two indexes are created unless
  they are there already;
- the rows go into a temporary staging table through one `COPY … FROM STDIN;` — a statement
  that ends, so `psql` enters copy mode and reads the lines after it as data — in date,
  category, group, file order;
- the distinct `(observed_on, category_id)` pairs of those rows are marked with the reason
  each is left out: `history` when some `history_month_imports` row of any source covers
  that day and category in its `report -> 'daily_coverage'`, and `snapshot` when
  `snapshot_categories` lists that category for that day, which is where the daily snapshots
  are — the snapshot's day is the first ten characters of its `snapshot_timestamp`. A pair
  the snapshots hold is never imported, without anyone having to name its day;
- a pair that survives both lists is refused outright when `historical_prices` already holds
  rows for it. That table has no unique constraint, so a second copy of a month would land
  beside the first and give the card page two points for one day; the script notices it
  instead, and names the first few pairs;
- the rows whose pair is left are inserted, and the import row is built in SQL out of what
  that insert returned, so what `report -> 'daily_coverage'` counts is what landed and
  nothing else. It carries the month's `archive_signature` (SHA-256 over the month's day
  names and archive hashes, in date order). A month that inserted nothing writes no import
  row and says so with a `NOTICE`, which leaves it open to be run again: a month in which
  every day and category is already held is committed all the same, its partition and its
  two indexes made if they are not there, which takes the lock that creation needs on
  `historical_prices`;
- `COMMIT`, then `ANALYZE` on the partition, then one `SELECT` that says what the database
  did: rows inserted, days that got rows, and the pairs left out under each of the two
  reasons.

That last statement is the number to record. The run's own stderr says what it *read*: for
`2024-02` it said 8,028,423 rows while the database took 7,208,083 of them, because category
3 on all 22 of those days was already held as `pokefolio-data`.

A non-zero exit is not always a month that stayed out: the transaction commits before the
`ANALYZE` and before that summary line, so either of those two can fail on a month that is
in. If the summary row was not printed, look for the month's row in `history_month_imports`
before running anything again — when it is there, the month is in.

`--source` is the second half of the import row's key and defaults to `tcgcsv-archive`; a
name is 1 to 40 characters of `a-z`, `0-9` and `-`, so nothing of it can end a SQL literal,
and every string the script writes goes through one quoting function. The existing
`pokefolio-data` rows are left alone. Never run two sources for the same month at the same
time: the check that the rows are not already there reads committed rows only, so two runs
started together both pass it and both write their pairs.

The rehearsal is done by hand, not in CI. Before the first production run of a month range
the lead runs one month whole into a scratch database that holds the same tables —
`… sql … | psql -X -d tcgprices_scratch`, or the same pipe over ssh — and compares its
summary row with the rows `inspect` counted for that month minus the ones the database
already holds. `pokoin-rust/apps/tcgcsv-archive/tests/psql.rs` is that rehearsal as a test,
over a small invented month: `POKOIN_TCGCSV_TEST_PSQL` holds the command line it runs its
scripts through, and without that variable set the test asks for no database and passes.

A month that has gone in is not importable again from the same source, and deleting its row
of `history_month_imports` no longer opens it: the guard that reads the rows themselves is
the one that answers. Replacing a month means removing its rows from that partition first,
which is database work and not this tool's.

It has been used. On 2026-12-27 the 1,053 archive days from 2024-02-08 to 2026-12-26 were
read — 491,047,122 price rows over 91 categories — and the import added to the database what
it did not hold, month by month, under the source `tcgcsv-archive`: 397,835,323 rows.

An import reaches the readers of `all_daily_prices` the moment its transaction
commits, because that view is a union over `historical_prices`. The view decides
which snapshot days history already covers from a small table,
`history_day_coverage` — one row per covered day, category and source, kept by a
trigger on the import record — and not from the import reports; counting three
days of the view went from 195 s to 15 s on production. The card page's "All"
graph is the one reader that does not see an imported month at its commit: it
reads `tcg_graph_series`, which the daily advance takes in from the queue, and a
month range of more than 62 days needs the rebuild, as said under "Keeping it
current".
