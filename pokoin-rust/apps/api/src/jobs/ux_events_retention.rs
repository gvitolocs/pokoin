//! `job ux-events-retention [--apply]`
//!
//! `marketplace_ux_events` (scripts/sql/148) is a reporting table with no contract
//! on its size: every journey step of every visitor lands in it, on a host whose
//! disk is nearly full. This is the other half of that decision. Rows older than 90
//! days go, and whatever is left above 5,000,000 rows goes oldest first, however
//! young it is.
//!
//! A dry run by default, like `account-dates`: without `--apply` the job never
//! opens a writer pool, so the mode is a property of the connections it holds and
//! not of a flag the code could forget to check. `--apply` deletes in batches of
//! 10,000 rows, so the first run against a table nobody ever pruned is many short
//! transactions rather than one lock that outlives the timer — and a run the unit's
//! stop deadline cuts is finished by the next one. The counts that size those
//! batches are read on the writer too: a replica that lags still counts the rows the
//! age pass just removed, which would make the cap pass cut young rows for nothing.
//!
//! Both passes print counts and nothing else: no session id, no path, no step. The
//! cap pass logs at error level as well, because a table that has to be truncated
//! for size is a table whose storage rate was set wrong.
use super::Options;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::future::Future;

const TABLE: &str = "public.marketplace_ux_events";

/// Days of journey steps the table keeps. A journey report reads a visitor's own
/// steps and a season of funnels; neither needs a year of every page view.
const RETENTION_DAYS: i64 = 90;

/// Rows the table may hold. Above it the oldest go whatever their age, because the
/// disk is not negotiable and the rate limit can be.
const ROW_CAP: u64 = 5_000_000;

/// Rows one delete statement takes, so no single statement holds the table.
const BATCH_ROWS: u64 = 10_000;

/// Whether the table exists on this database: the nightly timer must be able to run
/// before the migration does, and say so rather than fail.
const PRESENT_SQL: &str = "select to_regclass('public.marketplace_ux_events') is not null";

const AGED_COUNT_SQL: &str = r#"
select count(*) from public.marketplace_ux_events
where occurred_at < now() - $1::int * interval '1 day'
"#;

const TOTAL_COUNT_SQL: &str = "select count(*) from public.marketplace_ux_events";

/// One batch by primary key: the sub-select walks `marketplace_ux_events_occurred_idx`
/// for `$2` rows and the delete is that many `id` lookups.
const AGED_CUT_SQL: &str = r#"
delete from public.marketplace_ux_events
where id in (
    select id from public.marketplace_ux_events
    where occurred_at < now() - $1::int * interval '1 day'
    order by occurred_at, id
    limit $2::bigint
)
"#;

/// The cap pass has no window to select on: it takes the oldest rows there are.
const OLDEST_CUT_SQL: &str = r#"
delete from public.marketplace_ux_events
where id in (
    select id from public.marketplace_ux_events
    order by occurred_at, id
    limit $1::bigint
)
"#;

/// Which of the two passes a delete belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cut {
    /// past the retention window
    Aged,
    /// above the row cap, oldest first
    Oldest,
}

/// The numbers a run applies. Production reads the constants; a test shrinks them so
/// a batch loop and a cap are worth a dozen rows.
#[derive(Clone, Copy, Debug)]
pub(super) struct Rules {
    days: i64,
    cap: u64,
    batch: u64,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            days: RETENTION_DAYS,
            cap: ROW_CAP,
            batch: BATCH_ROWS,
        }
    }
}

impl Rules {
    #[cfg(test)]
    fn new(days: i64, cap: u64, batch: u64) -> Self {
        Self { days, cap, batch }
    }
}

/// The run against a table seam: `aged` and `total` are the two counts, `cut`
/// deletes at most `want` rows of one pass and returns how many went. A dry run
/// never reaches `cut`, so the mode, the batching and the cap are decided here and
/// none of it needs a database.
pub(super) async fn prune<A, AF, T, TF, C, CF>(
    rules: Rules,
    apply: bool,
    aged: A,
    total: T,
    cut: C,
) -> Result<Value>
where
    A: Fn() -> AF,
    AF: Future<Output = Result<u64>>,
    T: Fn() -> TF,
    TF: Future<Output = Result<u64>>,
    C: Fn(Cut, u64) -> CF,
    CF: Future<Output = Result<u64>>,
{
    let aged_rows = aged().await?;
    if !apply {
        // The cap is measured after the age pass, so a dry run projects it: what
        // the table would hold once `aged` rows are gone.
        let over = total()
            .await?
            .saturating_sub(aged_rows)
            .saturating_sub(rules.cap);
        return Ok(report(rules, apply, aged_rows, over, 0, 0));
    }
    let aged_deleted = drain(rules, Cut::Aged, aged_rows, &cut).await?;
    let over = total().await?.saturating_sub(rules.cap);
    if over == 0 {
        return Ok(report(rules, apply, aged_rows, over, aged_deleted, 0));
    }
    // Loudly, and before the work rather than after it: rows are going that age
    // alone would have kept, which means the storage rate was set above what the
    // disk can hold.
    tracing::error!(
        table = TABLE,
        over,
        cap = rules.cap,
        retention_days = rules.days,
        "journey events past the row cap, deleting the oldest"
    );
    let cap_deleted = drain(rules, Cut::Oldest, over, &cut).await?;
    Ok(report(
        rules,
        apply,
        aged_rows,
        over,
        aged_deleted,
        cap_deleted,
    ))
}

/// `want` rows of one pass, `batch` at a time. A batch that comes back short ends
/// the pass by arithmetic; one that comes back empty ends it because the rows are
/// already gone — the other host's timer, or a hand-run of the same job.
async fn drain<C, CF>(rules: Rules, kind: Cut, want: u64, cut: &C) -> Result<u64>
where
    C: Fn(Cut, u64) -> CF,
    CF: Future<Output = Result<u64>>,
{
    let mut gone = 0;
    while gone < want {
        let deleted = cut(kind, (want - gone).min(rules.batch)).await?;
        if deleted == 0 {
            break;
        }
        gone += deleted;
    }
    Ok(gone)
}

/// What a run did, in counts only.
fn report(
    rules: Rules,
    apply: bool,
    aged: u64,
    over: u64,
    aged_deleted: u64,
    cap_deleted: u64,
) -> Value {
    json!({
        "table": TABLE,
        "apply": apply,
        "retentionDays": rules.days,
        "rowCap": rules.cap,
        "batch": rules.batch,
        "aged": aged,
        "overCap": over,
        "agedDeleted": aged_deleted,
        "capDeleted": cap_deleted,
    })
}

/// Which pool the counts that decide a delete are read on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CountSource {
    /// `--apply`: the pool the deletes run on
    Writer,
    /// a dry run: whichever pool the unit was given
    Replica,
}

/// A run that deletes counts rows on the connection it deletes from. On a lagging
/// replica `total_count` still holds the rows the age pass has just removed, so
/// `over` reads too large and the cap pass cuts young rows that no longer needed
/// cutting; a dry run deletes nothing and may read wherever it likes.
pub(super) fn count_source(apply: bool) -> CountSource {
    match apply {
        true => CountSource::Writer,
        false => CountSource::Replica,
    }
}

async fn aged_count(db: &PgPool, days: i64) -> Result<u64> {
    let rows: i64 = sqlx::query_scalar(AGED_COUNT_SQL)
        .bind(days)
        .fetch_one(db)
        .await
        .context("counting the aged journey events failed")?;
    Ok(rows.max(0) as u64)
}

async fn total_count(db: &PgPool) -> Result<u64> {
    let rows: i64 = sqlx::query_scalar(TOTAL_COUNT_SQL)
        .fetch_one(db)
        .await
        .context("counting the journey events failed")?;
    Ok(rows.max(0) as u64)
}

async fn cut(db: &PgPool, rules: Rules, kind: Cut, want: u64) -> Result<u64> {
    let want = i64::try_from(want).unwrap_or(i64::MAX);
    let deleted = match kind {
        Cut::Aged => {
            sqlx::query(AGED_CUT_SQL)
                .bind(rules.days)
                .bind(want)
                .execute(db)
                .await
        }
        Cut::Oldest => sqlx::query(OLDEST_CUT_SQL).bind(want).execute(db).await,
    }
    .context("deleting a batch of journey events failed")?;
    Ok(deleted.rows_affected())
}

pub(super) async fn run(options: &Options) -> Result<()> {
    let rules = Rules::default();
    let read = super::read_pool().await?;
    let present: bool = sqlx::query_scalar(PRESENT_SQL)
        .fetch_one(&read)
        .await
        .context("looking for the journey events table failed")?;
    if !present {
        println!("ux events retention: {TABLE} is not applied yet, nothing pruned");
        return Ok(());
    }
    // The writer is only ever taken with `--apply`, so a dry run has no connection
    // that could delete anything.
    let writer = match options.apply {
        true => Some(super::writer_pool(&read).await?),
        false => None,
    };
    // With `--apply` the counts that decide a delete are read on the pool the
    // deletes run on, and a dry run keeps the replica it was given.
    let deciding = match count_source(options.apply) {
        CountSource::Writer => writer.clone().expect("an apply run opened its writer"),
        CountSource::Replica => read.clone(),
    };
    let counts = deciding.clone();
    let totals = deciding.clone();
    let summary = prune(
        rules,
        options.apply,
        move || {
            let db = counts.clone();
            async move { aged_count(&db, rules.days).await }
        },
        move || {
            let db = totals.clone();
            async move { total_count(&db).await }
        },
        move |kind, want| {
            let db = writer.clone();
            async move {
                let db = db.context("ux-events-retention deletes only with --apply")?;
                cut(&db, rules, kind, want).await
            }
        },
    )
    .await?;
    println!("ux events retention {summary}");
    Ok(())
}
