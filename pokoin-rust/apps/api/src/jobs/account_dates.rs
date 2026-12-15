//! `job account-dates [--apply]`
//!
//! The daily sign-up count. Lists every Firebase Auth account and writes one row
//! per account into `public.marketplace_account_dates` (scripts/sql/147): the day
//! it signed up, its last sign-in, its providers, whether its address is verified
//! and whether it is disabled — so "how many accounts came from 3 November, and
//! how many of them came back" is one grouped query on our own database.
//!
//! No real user reference is stored or logged (owner's rule of 2026-12-02): the
//! listing drops uid, email, name and photo while it parses the Firebase payload
//! (`pokoin_accounts::identity::AccountDates`), the table has no key column, and
//! everything this job prints is a count.
//!
//! A dry run by default, unlike the timer jobs that write unconditionally:
//! without `--apply` it lists, counts, prints, and never opens a database
//! connection. `--apply` replaces the whole table in one transaction with one
//! shared `synced_at`. A listing that fails part-way, one that comes back empty,
//! and an unconfigured service account all exit non-zero without writing.
use super::Options;
use anyhow::{bail, Context, Result};
use pokoin_accounts::config::AccountsConfig;
use pokoin_accounts::firebase::ServiceAccount;
use pokoin_accounts::http::{ReqwestTransport, RetryPolicy, SharedTransport};
use pokoin_accounts::identity::{AccountDates, AccountListing, FirebaseAuth};
use pokoin_external::time_util::iso_from_ms;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::BTreeMap;
use std::sync::Arc;

const TABLE: &str = "public.marketplace_account_dates";

/// UTC days of sign-ups a run reports, counting back from the day it ran.
const REPORT_DAYS: usize = 14;

const DAY_MS: i64 = 86_400_000;

const DELETE_SQL: &str = "delete from public.marketplace_account_dates";

/// The whole listing in one statement: five parallel arrays, zipped by `unnest`,
/// plus the `synced_at` every row shares. The timestamps travel as the RFC3339
/// strings Firebase reports and are cast here, and a provider list arrives
/// comma-joined because `AccountDates` only keeps values with no comma in them.
const INSERT_SQL: &str = r#"
insert into public.marketplace_account_dates
    (created_at, last_sign_in_at, provider_ids, email_verified, disabled, synced_at)
select x.created_at::timestamptz,
       nullif(x.last_sign_in_at, '')::timestamptz,
       string_to_array(x.provider_ids, ','),
       x.email_verified,
       x.disabled,
       $6::timestamptz
from unnest($1::text[], $2::text[], $3::text[], $4::boolean[], $5::boolean[])
     as x(created_at, last_sign_in_at, provider_ids, email_verified, disabled)
"#;

/// The bind list of one `--apply` run. Debug-printable on purpose: that is how
/// the test below shows no account identity is anywhere near the statement.
#[derive(Debug, Clone, Default)]
pub(super) struct Params {
    created_at: Vec<String>,
    last_sign_in: Vec<String>,
    provider_ids: Vec<String>,
    email_verified: Vec<bool>,
    disabled: Vec<bool>,
    synced_at: String,
}

impl Params {
    #[cfg(test)]
    fn rows(&self) -> usize {
        self.created_at.len()
    }
}

/// One listing, reduced to the arrays of [`INSERT_SQL`] and stamped with the
/// moment the listing ran.
fn params(rows: &[AccountDates], synced_at_ms: i64) -> Params {
    let mut params = Params {
        synced_at: iso_from_ms(synced_at_ms),
        ..Default::default()
    };
    params.created_at.reserve(rows.len());
    for row in rows {
        params.created_at.push(iso_from_ms(row.created_at_ms));
        // An account that never signed in is an empty string, which the
        // statement turns back into a null column.
        params
            .last_sign_in
            .push(row.last_sign_in_ms.map(iso_from_ms).unwrap_or_default());
        params.provider_ids.push(row.provider_ids.join(","));
        params.email_verified.push(row.email_verified);
        params.disabled.push(row.disabled);
    }
    params
}

/// `YYYY-MM-DD` → sign-ups, for the last `days` UTC days ending at the day of
/// `now_ms`. A day with no sign-up is reported as zero rather than left out, so
/// the series has the length it is asked for.
fn daily_sign_ups(rows: &[AccountDates], now_ms: i64, days: usize) -> Vec<(String, usize)> {
    let mut by_day: BTreeMap<i64, usize> = BTreeMap::new();
    for row in rows {
        *by_day
            .entry(row.created_at_ms.div_euclid(DAY_MS))
            .or_default() += 1;
    }
    let today = now_ms.div_euclid(DAY_MS);
    (0..days)
        .map(|back| today - (days as i64 - 1 - back as i64))
        .map(|day| {
            (
                iso_from_ms(day * DAY_MS).chars().take(10).collect(),
                by_day.get(&day).copied().unwrap_or(0),
            )
        })
        .collect()
}

/// What a run counted. `written` is null on a dry run, where nothing was written.
fn report(listing: &AccountListing, now_ms: i64, apply: bool, written: Option<u64>) -> Value {
    let days = daily_sign_ups(&listing.accounts, now_ms, REPORT_DAYS);
    json!({
        "accounts": listing.accounts.len(),
        "skipped": listing.skipped,
        "signUps": days.iter().cloned().collect::<BTreeMap<_, _>>(),
        "apply": apply,
        "written": written,
        "table": TABLE,
    })
}

/// Listing, then counts, then the write. Every `Err` returns before `write` is
/// reached, and a run without `--apply` returns before it too, so the only path
/// into the table is a complete, non-empty listing.
pub(super) async fn sync<L, LF, W, WF>(apply: bool, now_ms: i64, list: L, write: W) -> Result<Value>
where
    L: FnOnce() -> LF,
    LF: std::future::Future<Output = Result<AccountListing>>,
    W: FnOnce(Params) -> WF,
    WF: std::future::Future<Output = Result<u64>>,
{
    let listing = list().await?;
    if listing.accounts.is_empty() {
        bail!("the Firebase account listing returned 0 accounts, so {TABLE} keeps its previous content");
    }
    if !apply {
        return Ok(report(&listing, now_ms, false, None));
    }
    let written = write(params(&listing.accounts, now_ms)).await?;
    Ok(report(&listing, now_ms, true, Some(written)))
}

/// Delete everything, insert the whole listing, one transaction: a reader sees
/// the old book or the new one, never half of either.
async fn replace(pool: &PgPool, bound: Params) -> Result<u64> {
    let Params {
        created_at,
        last_sign_in,
        provider_ids,
        email_verified,
        disabled,
        synced_at,
    } = bound;
    let mut tx = pool
        .begin()
        .await
        .context("database transaction begin failed")?;
    sqlx::query(DELETE_SQL)
        .execute(&mut *tx)
        .await
        .context("clearing the account dates table failed")?;
    let inserted = sqlx::query(INSERT_SQL)
        .bind(created_at)
        .bind(last_sign_in)
        .bind(provider_ids)
        .bind(email_verified)
        .bind(disabled)
        .bind(synced_at)
        .execute(&mut *tx)
        .await
        .context("inserting the account dates failed")?;
    tx.commit()
        .await
        .context("committing the account dates failed")?;
    Ok(inserted.rows_affected())
}

/// The admin client, or a clear message when the service account is absent — the
/// job then writes nothing.
fn identity_client() -> Result<FirebaseAuth> {
    let config = AccountsConfig::from_env();
    if !config.has_service_account() {
        bail!(
            "the Firebase service account is not configured (FIREBASE_PROJECT_ID, \
             FIREBASE_CLIENT_EMAIL, FIREBASE_PRIVATE_KEY), so {TABLE} keeps its previous content"
        );
    }
    let transport: SharedTransport = Arc::new(ReqwestTransport::new(config.http_timeout));
    let account = ServiceAccount::new(&config, transport.clone())
        .map_err(|error| anyhow::anyhow!("the Firebase service account is unusable: {error}"))?;
    Ok(FirebaseAuth::new(
        &config,
        transport,
        Arc::new(account),
        RetryPolicy::default(),
    ))
}

pub(super) async fn run(options: &Options) -> Result<()> {
    let client = identity_client()?;
    let now = super::now_ms();
    let report = sync(
        options.apply,
        now,
        move || async move {
            client
                .list_account_dates()
                .await
                .map_err(|error| anyhow::anyhow!("the Firebase account listing failed: {error}"))
        },
        move |bound| async move {
            let read = super::read_pool().await?;
            let writer = super::writer_pool(&read).await?;
            replace(&writer, bound).await
        },
    )
    .await?;
    println!("account dates sync complete {report}");
    Ok(())
}
