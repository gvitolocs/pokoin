//! The feeds behind the price graphs (`sentinel --role nezopt`): whether each source still holds a
//! day that is current.
//!
//! A nightly job can run and write nothing, or its timer can fail to fire, and the only sign is a
//! line on a chart that quietly stops. Each source is asked for its newest day and warns when that
//! day sits older than the source may be. Nothing here writes or restarts anything: the mail names
//! the job, and a person runs it.
//!
//! A source that cannot be read is not a fresh source, but it is no finding either: a container
//! that is down would otherwise page for a graph it never had the chance to update. That source
//! reports itself incomplete instead, which leaves an alert already out for its key neither
//! cleared nor repeated, and the sources that did answer are still evaluated.
//!
//! Every read is one row, shaped to survive a 5-minute cadence against tables of tens of millions
//! of rows: `order by <day> desc limit 1`, answered by an index that leads with that day, under a
//! three-second statement timeout so a read that cannot use an index stops instead of running.
//! One of those keys is not defined in this repository: the ask feed reads
//! `cardtrader_blueprint_daily_analytics`, whose only creation here is the satellites' copy of the
//! other games, keyed by blueprint first, while the Pokémon database on production leads with
//! `observed_day`, where this read was measured on 2026-12-28: 6 ms as a backward index-only scan.
//! The sold feed instead reads the once-per-night ledger this repository does define
//! (`cardtrader_sold_daily_owner`), because the sold table itself leads with `blueprint_id`.

use crate::env;
use crate::sentinel::{Cfg, CheckOut, Finding, Sev};
use crate::sys;
use chrono::NaiveDate;
use std::time::Duration;

/// The prefix every report of this group carries.
const PREFIX: &str = "feed";
/// A stale graph mails on the second run that sees it, like the slow checks whose writers these
/// feeds belong to (writer, replication, slot, cdn, host-backup): one run of a stale day is a job
/// that has not run yet today, two in a row is a line that has stopped.
const CONFIRM: u32 = 2;
/// One probe's whole `docker exec` budget: the three-second statement timeout is the Postgres half
/// of it, the rest is docker and psql starting up.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
/// The graph table may trail the price database by this many days.
const GRAPH_DAYS_BEHIND: i64 = 2;
/// Import ranges may wait this long for the advance that takes them in.
const PENDING_MAX_HOURS: i64 = 36;
/// The options every probe runs under: a statement that cannot use an index stops in three seconds,
/// no read waits out a lock, and days and timestamps print in the one shape this module reads.
/// PGOPTIONS holds all four settings, so the whole of it travels to `docker exec` as one argument.
const PROBE_OPTIONS: &str = "PGOPTIONS=-c statement_timeout=3000 -c lock_timeout=1000 \
    -c DateStyle=ISO,MDY -c TimeZone=UTC";

/// One watched source: what it feeds, the read that answers it, the job that writes it, and how old
/// it may be.
#[derive(Clone, Copy)]
struct Feed {
    key: &'static str,
    /// In words, for the mail, naming the relation the read answered.
    what: &'static str,
    /// The one-row read of its newest day. The two price-database sources share one call, and only
    /// `WRITER_FEEDS` are read from the writer.
    probe: &'static str,
    /// The unit, cronjob or script that writes the source, as the docs and the manifest name it.
    job: &'static str,
    /// Whole UTC days the newest day may be behind today.
    allowed_days: i64,
}

/// The lowest-ask line of the card desk graph. This key is not defined in this repository: the file
/// here that creates the table builds the satellites' copies of the other games, keyed
/// `(blueprint_id, day)` (scripts/sql/162_cardtrader_daily_analytics_all_games.sql:45), which this
/// read does not touch. On the production Pokémon database the primary key is
/// `(observed_day, blueprint_id)`, and a second index leads with `observed_day desc`, where this
/// statement was measured on 2026-12-28: 6 ms as a backward index-only scan.
const SQL_ASK: &str = "select observed_day from cardtrader_blueprint_daily_analytics \
    order by observed_day desc limit 1";
const CARDTRADER_ASK: Feed = Feed {
    key: "feed.cardtrader-ask",
    what: "CardTrader lowest-ask days (cardtrader_blueprint_daily_analytics)",
    probe: SQL_ASK,
    job: "pokoin-all-cardtrader-daily, analytics stage (docs/CARDTRADER_DAILY_DUMP.md)",
    allowed_days: 2,
};
/// The newest sold night, from the ledger `pokoin-cardtrader-sold` adds one row to per night it
/// prices, in the same transaction as the sold rows of that night: `observed_day` is the whole key
/// (scripts/sql/153_cardtrader_sold_engine_ownership.sql:67), scanned backwards to its last row.
/// `cardtrader_sold_daily` cannot answer this cheaply, because its key leads with `blueprint_id`
/// (scripts/sql/131_cardtrader_sold_daily_all_games.sql:35). The ledger follows the engine, so a
/// warning here says that writer stopped rather than that the graph did.
const SQL_SOLD: &str =
    "select observed_day from cardtrader_sold_daily_owner order by observed_day desc limit 1";
const CARDTRADER_SOLD: Feed = Feed {
    key: "feed.cardtrader-sold",
    what: "CardTrader sold days (cardtrader_sold_daily_owner)",
    probe: SQL_SOLD,
    job: "pokoin-cardtrader-sold (docs/CARDTRADER_DAILY_DUMP.md)",
    allowed_days: 2,
};
/// The newest guide run of the game these graphs are for: `cardmarket_price_guide_runs_pkey` is
/// `(game, day)` (scripts/sql/139_pricer_sources.sql:56), so one game's days already stand in order
/// and the read stops at the last of them.
const SQL_GUIDE: &str = "select day from cardmarket_price_guide_runs where game = 'pokemon' \
    order by day desc limit 1";
const CARDMARKET_GUIDE: Feed = Feed {
    key: "feed.cardmarket-guide",
    what: "Cardmarket trend line (cardmarket_price_guide_runs)",
    probe: SQL_GUIDE,
    job: "pokoin-cardmarket-guides.timer (docs/PRICE_DUMPS.md)",
    allowed_days: 1,
};
/// The newest day of offer floors: `cardmarket_offer_daily_day_idx` leads with `day`
/// (scripts/sql/145_cardmarket_offer_daily.sql:102), so the read is that index's last entry.
const SQL_OFFERS: &str = "select day from cardmarket_offer_daily order by day desc limit 1";
const CARDMARKET_OFFERS: Feed = Feed {
    key: "feed.cardmarket-offers",
    what: "Cardmarket offers line (cardmarket_offer_daily)",
    probe: SQL_OFFERS,
    job: "pokoin-cm-daily-load.timer (docs/PRICE_DUMPS.md)",
    allowed_days: 2,
};
/// The newest EUR/USD day: `fx_rates_daily_pair_day_idx` leads with `(base, quote, day desc)`
/// (scripts/sql/139_pricer_sources.sql:66), so the newest day of the pair is that index's first
/// entry. The table's own key starts with `day` (same file, line 62) and would not answer this.
const SQL_FX: &str = "select day from fx_rates_daily where base = 'EUR' and quote = 'USD' \
    order by day desc limit 1";
const FX: Feed = Feed {
    key: "feed.fx",
    what: "EUR/USD rates (fx_rates_daily)",
    probe: SQL_FX,
    job: "the fx-rates-daily cronjob (infra/k3s/pokoin-overflow.yaml:1541)",
    allowed_days: 5,
};
/// The one call of the price database that answers both of its sources: the health row of the
/// graph series, which the price project keeps up to date as it imports and advances.
const SQL_TCG: &str = "select built_through, source_through, days_behind, dirty_ranges, \
    oldest_dirty_at, built_at from public.tcg_graph_series_health()";
/// The newest day the daily TCGplayer snapshot carries: `source_through` of that health row.
const TCG_SNAPSHOT: Feed = Feed {
    key: "feed.tcg-snapshot",
    what: "TCGplayer daily prices (tcg_graph_series_health.source_through)",
    probe: SQL_TCG,
    job: "tcgcsv-daily.timer (docs/TCGCSV_PRICES.md)",
    allowed_days: 2,
};
/// How far the graph table trails those prices: `days_behind` of the same row, and the ranges
/// that still wait for the advance which takes them in.
const TCG_GRAPH: Feed = Feed {
    key: "feed.tcg-graph",
    what: "TCGplayer graph table (tcg_graph_series)",
    probe: SQL_TCG,
    job: "tcg-graph-advance.timer on the database host",
    allowed_days: GRAPH_DAYS_BEHIND,
};

/// The sources read from the marketplace writer, in the order they are probed and reported.
const WRITER_FEEDS: [Feed; 5] = [
    CARDTRADER_ASK,
    CARDTRADER_SOLD,
    CARDMARKET_GUIDE,
    CARDMARKET_OFFERS,
    FX,
];

/// Every source of the group, in the order of the table the checks are named for.
const ALL_FEEDS: [Feed; 7] = [
    CARDTRADER_ASK,
    CARDTRADER_SOLD,
    CARDMARKET_GUIDE,
    CARDMARKET_OFFERS,
    FX,
    TCG_SNAPSHOT,
    TCG_GRAPH,
];

/// The price database: the second Postgres container of this host, holding the TCGplayer prices the
/// graph table is built from.
pub struct PriceDb {
    pub container: String,
    pub user: String,
    pub db: String,
}

impl PriceDb {
    pub fn from_env() -> PriceDb {
        PriceDb {
            container: env::get_or("POKOIN_TCGCSV_CONTAINER", "tcgprices-postgres-15t"),
            user: env::get_or("POKOIN_TCGCSV_USER", "tcgprices"),
            db: env::get_or("POKOIN_TCGCSV_DB", "tcgprices"),
        }
    }
}

/// What one `tcg_graph_series_health()` call answered, as far as its columns could be read. A
/// column this module cannot read is `None`, and the source that needed it then says nothing.
struct Tcg {
    /// The newest day the daily snapshot holds (`source_through`).
    source_through: Option<NaiveDate>,
    /// How far the graph table trails that day (`days_behind`).
    days_behind: Option<i64>,
    /// How many import ranges wait for the advance (`dirty_ranges`); `None` when the cell is no
    /// number, which leaves the graph source unjudged instead of counted as none.
    pending: Option<i64>,
    /// How many whole hours it has been waiting (`oldest_dirty_at`).
    pending_hours: Option<i64>,
}

/// What a run's reads answered, so that the reporting is pure and can be tested with days.
struct Reads {
    /// The newest day of each source of `WRITER_FEEDS`, in that order.
    days: Vec<Option<NaiveDate>>,
    /// The health row of the price database.
    tcg: Option<Tcg>,
}

/// The feeds group of one sentinel run: five reads of the marketplace writer and one call of the
/// price database, each cheap enough to belong in a 5-minute check.
pub fn checks(cfg: &Cfg, price: &PriceDb, now: i64) -> Vec<CheckOut> {
    let Some(today) = utc_day(now) else {
        return unreadable();
    };
    let mut days = Vec::with_capacity(WRITER_FEEDS.len());
    for feed in &WRITER_FEEDS {
        days.push(probe_day(feed, cfg));
    }
    let reads = Reads {
        days,
        tcg: tcg_health(price, now),
    };
    reports(today, &reads)
}

/// One report per source, in the order of the table: its finding when the source has a newest day,
/// and an incomplete report when it does not, so that a key whose read failed keeps its own state
/// and no other key is held up by it.
fn reports(today: NaiveDate, reads: &Reads) -> Vec<CheckOut> {
    let mut outs = Vec::with_capacity(ALL_FEEDS.len());
    for (n, feed) in WRITER_FEEDS.iter().enumerate() {
        let day = reads.days.get(n).copied().flatten();
        let got = eval_day(feed, day, today);
        outs.push(report(got));
    }
    let through = reads.tcg.as_ref().and_then(|t| t.source_through);
    let snapshot = eval_day(&TCG_SNAPSHOT, through, today);
    outs.push(report(snapshot));
    let graph = reads.tcg.as_ref().and_then(eval_graph);
    outs.push(report(graph));
    outs
}

/// The whole group unreadable, for a run that cannot even name today.
fn unreadable() -> Vec<CheckOut> {
    ALL_FEEDS.iter().map(|_| report(None)).collect()
}

/// A source's report: its finding, or nothing at all and the report incomplete. The key of a source
/// that could not be read then holds its previous state instead of being taken for cleared.
fn report(got: Option<Finding>) -> CheckOut {
    let complete = got.is_some();
    let findings = got.into_iter().collect();
    CheckOut {
        prefix: PREFIX,
        findings,
        complete,
    }
}

/// One source and one newest day: a warning when that day is older than the source may be, a plain
/// line when it is inside the allowance, and nothing at all when there is no day to judge. `today`
/// is an input, so a test fixes the date and the arithmetic stays whole UTC days.
fn eval_day(feed: &Feed, newest: Option<NaiveDate>, today: NaiveDate) -> Option<Finding> {
    let day = newest?;
    let age = today.signed_duration_since(day).num_days();
    let allowed = feed.allowed_days;
    let what = feed.what;
    if age > allowed {
        let job = feed.job;
        let stale = format!("{what}: newest day {day} is {age} d old (max {allowed})");
        let detail = format!("{stale}; the job that writes it is {job}");
        return Some(Finding::new(feed.key, Sev::Warn, detail, CONFIRM));
    }
    let fresh = format!("{what}: {day}, {age} d old");
    Some(Finding::new(feed.key, Sev::Ok, fresh, CONFIRM))
}

/// The graph table: no further behind its source than [`GRAPH_DAYS_BEHIND`] days, and no import
/// range waiting longer than [`PENDING_MAX_HOURS`] hours. A row that names no `days_behind` or no
/// `dirty_ranges` count, or counts ranges with no readable time for them, judges nothing: `None`.
fn eval_graph(tcg: &Tcg) -> Option<Finding> {
    let behind = tcg.days_behind?;
    let ranges = tcg.pending?;
    let max = GRAPH_DAYS_BEHIND;
    let limit = PENDING_MAX_HOURS;
    let mut hours = 0;
    if ranges > 0 {
        hours = tcg.pending_hours?;
    }
    let what = TCG_GRAPH.what;
    let job = TCG_GRAPH.job;
    if behind <= max && hours <= limit {
        let fresh = format!("{what}: {behind} d behind the source (max {max})");
        return Some(Finding::new(TCG_GRAPH.key, Sev::Ok, fresh, CONFIRM));
    }
    let mut why: Vec<String> = Vec::new();
    if behind > max {
        why.push(format!("{behind} d behind the source (max {max})"));
    }
    if hours > limit {
        let noun = if ranges == 1 { "range" } else { "ranges" };
        why.push(format!(
            "{ranges} import {noun} pending, the oldest {hours} h (max {limit})"
        ));
    }
    let list = why.join("; ");
    let head = format!("{what}: {list}");
    let detail = format!("{head}; the job that writes it is {job}");
    Some(Finding::new(TCG_GRAPH.key, Sev::Warn, detail, CONFIRM))
}

/// The whole UTC day a run's unix seconds fall on; `None` only for a timestamp that is no day.
fn utc_day(now: i64) -> Option<NaiveDate> {
    let at = chrono::DateTime::from_timestamp(now, 0)?;
    Some(at.date_naive())
}

/// What one marketplace source answered: its newest day, or `None` when the read could not be had.
fn probe_day(feed: &Feed, cfg: &Cfg) -> Option<NaiveDate> {
    read_day(&cfg.writer, &cfg.pg_user, &cfg.pg_db, feed.probe)
}

/// The newest day of one probe, being the single cell of the one row it returns.
fn read_day(container: &str, user: &str, db: &str, sql: &str) -> Option<NaiveDate> {
    let row = psql_row(container, user, db, sql)?;
    let cell = row.first()?;
    day(cell)
}

/// One `docker exec … psql` read under the probe options: the first row it answered, tab-split, or
/// `None` when docker or psql failed, when the read outlived [`PROBE_TIMEOUT`], or when it answered
/// nothing at all.
fn psql_row(container: &str, user: &str, db: &str, sql: &str) -> Option<Vec<String>> {
    let mut args: Vec<&str> = vec!["exec", "-e", PROBE_OPTIONS, container];
    args.extend(["psql", "-X", "-q", "-A", "-t", "-F", "\t"]);
    args.extend(["-U", user, "-d", db, "-c", sql]);
    let out = sys::output_timeout("docker", &args, PROBE_TIMEOUT).ok()?;
    sys::rows(&out).into_iter().next()
}

/// The health row of the price database, from the one call that answers both of its sources. A
/// container or function that is missing answers nothing, and both sources then report themselves
/// unreadable; the marketplace sources keep their own reads.
fn tcg_health(price: &PriceDb, now: i64) -> Option<Tcg> {
    let row = psql_row(&price.container, &price.user, &price.db, SQL_TCG)?;
    health_row(&row, now)
}

/// The six cells of a health row. A cell that is not the shape this module reads is `None`, and the
/// source that needed it is then unjudged rather than judged quiet: `dirty_ranges` is a count, and
/// `oldest_dirty_at` is a time only when that count is above zero.
fn health_row(row: &[String], now: i64) -> Option<Tcg> {
    if row.len() < 6 {
        return None;
    }
    Some(Tcg {
        source_through: day(&row[1]),
        days_behind: row[2].parse().ok(),
        pending: row[3].parse().ok(),
        pending_hours: hours_before(&row[4], now),
    })
}

/// A psql date cell as a day: `None` for a NULL, an empty answer, or anything that is not the
/// `YYYY-MM-DD` that `DateStyle=ISO` prints.
fn day(value: &str) -> Option<NaiveDate> {
    let year = value.get(0..4)?.parse().ok()?;
    let month = value.get(5..7)?.parse().ok()?;
    let dom = value.get(8..10)?.parse().ok()?;
    NaiveDate::from_ymd_opt(year, month, dom)
}

/// How many whole hours before `now` a timestamptz cell is; `None` when it is a NULL, an empty
/// answer, or not a timestamp at all.
fn hours_before(value: &str, now: i64) -> Option<i64> {
    let at = epoch_seconds(value)?;
    Some((now - at) / 3600)
}

/// The UTC epoch seconds of a Postgres timestamp cell. `TimeZone=UTC` is forced on the read, so the
/// cell is `YYYY-MM-DD HH:MM:SS[.ffffff]+00`; its own offset is taken from the cell anyway, so a
/// setting that drifted cannot silently move a pending range by hours.
fn epoch_seconds(value: &str) -> Option<i64> {
    let cell = value.trim();
    let (date, clock) = cell.split_once([' ', 'T'])?;
    let year = date.get(0..4)?.parse().ok()?;
    let month = date.get(5..7)?.parse().ok()?;
    let dom = date.get(8..10)?.parse().ok()?;
    let hour = clock.get(0..2)?.parse().ok()?;
    let minute = clock.get(3..5)?.parse().ok()?;
    let second = clock.get(6..8)?.parse().ok()?;
    let first = NaiveDate::from_ymd_opt(year, month, dom)?;
    let naive = first.and_hms_opt(hour, minute, second)?;
    let rest = clock.get(8..).unwrap_or("");
    let offset = offset_seconds(rest)?;
    Some(naive.and_utc().timestamp() - offset)
}

/// How far a timestamptz cell's wall clock runs ahead of UTC: `+00`, `+05:30`, `-0730`. A cell that
/// names no offset is the forced UTC, so it runs by no offset at all.
fn offset_seconds(rest: &str) -> Option<i64> {
    let Some(at) = rest.find(['+', '-']) else {
        return Some(0);
    };
    let tail = rest[at + 1..].replace(':', "");
    let flat = tail.chars().take(4).collect::<String>();
    let padded = format!("{flat:0<4}");
    let hours: i64 = padded.get(0..2)?.parse().ok()?;
    let minutes: i64 = padded.get(2..4)?.parse().ok()?;
    let offset = hours * 3600 + minutes * 60;
    if rest.as_bytes()[at] == b'-' {
        return Some(-offset);
    }
    Some(offset)
}

#[cfg(test)]
mod feeds_tests {
    use super::*;

    fn ymd(year: i32, month: u32, day: u32) -> NaiveDate {
        let got = NaiveDate::from_ymd_opt(year, month, day);
        got.expect("a real day")
    }

    fn today() -> NaiveDate {
        ymd(2026, 12, 28)
    }

    /// The day `n` whole days before the watched today.
    fn ago(n: i64) -> NaiveDate {
        today() - chrono::TimeDelta::days(n)
    }

    /// A health row: `behind` days behind its source, with `ranges` import ranges waiting `hours`.
    fn health(behind: i64, ranges: i64, hours: Option<i64>) -> Tcg {
        Tcg {
            source_through: Some(ago(1)),
            days_behind: Some(behind),
            pending: Some(ranges),
            pending_hours: hours,
        }
    }

    /// One `tcg_graph_series_health()` answer as psql prints it: the six cells, tab-separated.
    fn cells(row: [&str; 6]) -> Vec<String> {
        row.iter().map(|cell| cell.to_string()).collect()
    }

    #[test]
    fn a_newest_day_exactly_at_the_allowance_is_quiet() {
        for feed in &ALL_FEEDS {
            let got = eval_day(feed, Some(ago(feed.allowed_days)), today());
            let finding = got.expect("a line for the snapshot");
            assert_eq!(finding.key, feed.key);
            assert_eq!(finding.sev, Sev::Ok, "{}", finding.detail);
            assert_eq!(finding.confirm, CONFIRM);
        }
    }

    #[test]
    fn one_day_past_the_allowance_warns_once_with_the_numbers() {
        for feed in &ALL_FEEDS {
            let age = feed.allowed_days + 1;
            let got = eval_day(feed, Some(ago(age)), today());
            let finding = got.expect("a finding");
            assert_eq!(finding.key, feed.key);
            assert_eq!(finding.sev, Sev::Warn, "{}", finding.detail);
            assert!(finding.detail.contains(feed.what), "{}", finding.detail);
            let age_text = age.to_string();
            assert!(finding.detail.contains(&age_text), "{}", finding.detail);
            let allowed = feed.allowed_days.to_string();
            let max = format!("(max {allowed})");
            assert!(finding.detail.contains(&max), "{}", finding.detail);
            assert!(finding.detail.contains(feed.job), "{}", finding.detail);
        }
    }

    #[test]
    fn a_source_that_answered_nothing_says_nothing() {
        for feed in &ALL_FEEDS {
            assert!(eval_day(feed, None, today()).is_none(), "{}", feed.key);
        }
    }

    #[test]
    fn the_graph_table_allows_two_days_behind_its_source() {
        let behind = eval_graph(&health(2, 0, None)).expect("a finding");
        assert_eq!(behind.key, "feed.tcg-graph");
        assert_eq!(behind.sev, Sev::Ok, "{}", behind.detail);
        let late = eval_graph(&health(3, 0, None)).expect("a finding");
        assert_eq!(late.sev, Sev::Warn, "{}", late.detail);
        assert!(late.detail.contains("3 d behind"), "{}", late.detail);
        assert!(late.detail.contains("(max 2)"), "{}", late.detail);
        assert!(late.detail.contains(TCG_GRAPH.job), "{}", late.detail);
    }

    #[test]
    fn the_count_of_pending_ranges_is_judged_and_zero_is_nothing_waiting() {
        let quiet = eval_graph(&health(0, 0, None)).expect("a finding");
        assert_eq!(quiet.sev, Sev::Ok, "{}", quiet.detail);
        let idle = eval_graph(&health(0, 0, Some(999))).expect("a finding");
        assert_eq!(idle.sev, Sev::Ok, "{}", idle.detail);
        let quick = eval_graph(&health(0, 3, Some(35))).expect("a finding");
        assert_eq!(quick.sev, Sev::Ok, "{}", quick.detail);
        let slow = eval_graph(&health(0, 3, Some(37))).expect("a finding");
        assert_eq!(slow.sev, Sev::Warn, "{}", slow.detail);
        let text = &slow.detail;
        assert!(text.contains("3 import ranges pending"), "{text}");
        assert!(text.contains("the oldest 37 h (max 36)"), "{text}");
        assert!(text.contains(TCG_GRAPH.job), "{text}");
    }

    #[test]
    fn a_dirty_count_that_is_not_a_number_judges_nothing() {
        let row = cells(["2026-12-27", "2026-12-27", "2", "unknown", "", ""]);
        let read = health_row(&row, 0).expect("the six cells");
        assert_eq!(read.pending, None, "the count was no number");
        assert_eq!(read.days_behind, Some(2), "the lag still was read");
        assert!(eval_graph(&read).is_none());
    }

    #[test]
    fn one_graph_finding_names_both_problems_at_once() {
        let both = eval_graph(&health(4, 1, Some(40))).expect("a finding");
        let text = &both.detail;
        assert!(text.contains("4 d behind"), "{text}");
        assert!(text.contains("1 import range pending"), "{text}");
        assert!(text.contains("the oldest 40 h"), "{text}");
    }

    #[test]
    fn a_health_row_that_cannot_be_read_judges_nothing() {
        let no_days = Tcg {
            days_behind: None,
            ..health(0, 0, None)
        };
        assert!(eval_graph(&no_days).is_none());
        let uncounted = Tcg {
            pending: None,
            ..health(0, 0, None)
        };
        assert!(eval_graph(&uncounted).is_none());
        let untimestamped = Tcg {
            pending_hours: None,
            ..health(0, 2, Some(40))
        };
        assert!(eval_graph(&untimestamped).is_none());
    }

    #[test]
    fn the_ask_source_is_judged_like_the_other_day_sources() {
        let at_max = eval_day(&CARDTRADER_ASK, Some(ago(2)), today()).expect("a line");
        assert_eq!(at_max.key, "feed.cardtrader-ask");
        assert_eq!(at_max.sev, Sev::Ok, "{}", at_max.detail);
        let late = eval_day(&CARDTRADER_ASK, Some(ago(3)), today()).expect("a finding");
        assert_eq!(late.sev, Sev::Warn, "{}", late.detail);
        let text = &late.detail;
        assert!(text.contains("2026-12-25"), "{text}");
        assert!(text.contains("(max 2)"), "{text}");
        assert!(text.contains(CARDTRADER_ASK.job), "{text}");
    }

    #[test]
    fn no_source_is_left_without_a_read() {
        for feed in &ALL_FEEDS {
            assert!(!feed.probe.is_empty(), "{}", feed.key);
        }
    }

    #[test]
    fn a_failed_price_database_call_leaves_the_marketplace_sources_evaluated() {
        let fresh = Some(ago(1));
        let reads = Reads {
            days: vec![fresh, fresh, fresh, fresh, fresh],
            tcg: None,
        };
        let outs = reports(today(), &reads);
        assert_eq!(outs.len(), ALL_FEEDS.len());
        let read = outs.iter().filter(|o| o.complete).count();
        assert_eq!(read, 5, "the five sources that were read report");
        for out in outs.iter().filter(|o| o.complete) {
            assert_eq!(out.findings.len(), 1);
            assert_eq!(out.findings[0].sev, Sev::Ok);
        }
        let held = outs.iter().filter(|o| !o.complete).count();
        assert_eq!(held, 2, "the two price ones");
    }

    #[test]
    fn a_day_that_is_not_a_day_is_no_newest_day() {
        assert!(day("").is_none());
        assert!(day("   ").is_none());
        assert!(day("2026-12").is_none());
        assert!(day("yesterday").is_none());
        assert_eq!(day("2026-12-27"), Some(ymd(2026, 12, 27)));
    }

    #[test]
    fn new_year_and_new_month_are_counted_in_whole_days() {
        let new_year = ymd(2026, 1, 1);
        let fx_ok = eval_day(&FX, Some(ymd(2025, 12, 27)), new_year);
        assert_eq!(fx_ok.expect("a finding").sev, Sev::Ok);
        let fx_late = eval_day(&FX, Some(ymd(2025, 12, 26)), new_year);
        assert_eq!(fx_late.expect("a finding").sev, Sev::Warn);
        let sold_ok = eval_day(&CARDTRADER_SOLD, Some(ymd(2025, 12, 30)), new_year);
        assert_eq!(sold_ok.expect("a finding").sev, Sev::Ok);
        let month_end = ymd(2026, 3, 1);
        let guide_ok = eval_day(&CARDMARKET_GUIDE, Some(ymd(2026, 2, 28)), month_end);
        assert_eq!(guide_ok.expect("a finding").sev, Sev::Ok);
        let guide_late = eval_day(&CARDMARKET_GUIDE, Some(ymd(2026, 2, 27)), month_end);
        assert_eq!(guide_late.expect("a finding").sev, Sev::Warn);
    }

    #[test]
    fn a_timestamp_is_read_whatever_shape_of_offset_it_carries() {
        let utc_cell = "2026-12-27 09:14:22.123456+00";
        let at = epoch_seconds(utc_cell).expect("a timestamp");
        let hours = hours_before(utc_cell, at + 37 * 3600);
        assert_eq!(hours, Some(37));
        let east_cell = "2026-12-27 09:14:22+05:30";
        let east = epoch_seconds(east_cell).expect("a timestamp");
        assert_eq!(east, at - 19800);
        let west_cell = "2026-12-27 09:14:22-0700";
        let west = epoch_seconds(west_cell).expect("a timestamp");
        assert_eq!(west, at + 25200);
        assert!(epoch_seconds("").is_none());
        assert!(epoch_seconds("2026-12-27").is_none());
    }

    #[test]
    fn a_dirty_count_of_zero_is_read_as_none_waiting() {
        let row = cells(["2026-12-27", "2026-12-27", "2", "0", "", ""]);
        let read = health_row(&row, 0).expect("the six cells");
        assert_eq!(read.pending, Some(0));
        assert_eq!(eval_graph(&read).expect("a finding").sev, Sev::Ok);
    }
}
