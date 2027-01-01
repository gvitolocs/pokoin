//! Native one-shot Pi timer jobs. Never invoke the retired Node backend.
mod account_dates;
mod cardtrader;
mod competitive_import;
mod competitive_links;
mod condition_audit;
mod condition_set;
mod deck_card_facts;
mod eur;
mod facet_prices;
mod fallback_prices;
mod fee_once;
mod fee_profile;
mod fx_rates;
mod group_products;
mod net_prices;
mod off_sale_audit;
mod pricing_groups;
mod referral;
mod refund_probe;
mod reprice;
mod search;
mod unpriced;
mod ux_events_retention;

use anyhow::{bail, Context, Result};
use sqlx::{postgres::PgPoolOptions, PgPool};
use std::time::Duration;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Options {
    dry_run: bool,
    since: Option<String>,
    /// `--seller=<uid>`: the one seller a seller job works on.
    seller: Option<String>,
    /// `--apply`: a job that is a dry run by default writes.
    apply: bool,
    /// `--csv=<path>`: where a job writes its CSV report.
    csv: Option<String>,
    /// `--game=<slug>`: the one game a per-game job works on.
    game: Option<String>,
    /// `--sealed-only`: the off-sale audit considers only sealed listings.
    sealed_only: bool,
    /// `--statuses=<csv>`: the off-sale statuses the audit considers.
    statuses: Option<String>,
    /// `--via-outbox`: the off-sale audit queues destroys instead of writing CardTrader.
    via_outbox: bool,
    /// `--unlink`: the off-sale audit clears `source_listing_id` on rows confirmed gone.
    unlink: bool,
    /// `--own`: the condition audit also corrects the seller's own products.
    own: bool,
    /// `--location=<text>`: the condition audit compares listings here only.
    location: Option<String>,
    /// `--pair=<ct>:<pokoin>`: the condition audit corrects only this condition pair.
    pair: Option<String>,
    /// `--override-link`: the condition audit writes a one-way link all the same.
    override_link: bool,
    /// `--max=<n>`: how many writes an `--apply` may send — the condition audit's
    /// repairs, the condition set's listing changes.
    max: Option<String>,
    /// `--location-regex=<regex>`: the listing locations a condition set changes.
    location_regex: Option<String>,
    /// `--from=<cond>` / `--to=<cond>`: the condition a listing has and the one it gets.
    from: Option<String>,
    to: Option<String>,
    /// Every argument as it arrived: the value fields above keep a first value and drop an
    /// empty one, so a job that must tell an absent option from one typed without a value
    /// (the condition audit's narrowing options) reads these.
    given: Vec<String>,
}
impl Options {
    fn parse(args: impl IntoIterator<Item = String>) -> Self {
        let args: Vec<String> = args.into_iter().collect();
        let mut options = Self {
            given: args.clone(),
            ..Self::default()
        };
        for arg in &args {
            if arg == "--dry-run" {
                options.dry_run = true;
            }
            if let Some(since) = arg.strip_prefix("--since=") {
                if options.since.is_none() {
                    options.since = Some(since.to_string());
                }
            }
            if arg == "--apply" {
                options.apply = true;
            }
            if let Some(seller) = arg.strip_prefix("--seller=").filter(|v| !v.trim().is_empty()) {
                options.seller.get_or_insert_with(|| seller.trim().to_string());
            }
            if let Some(path) = arg.strip_prefix("--csv=").filter(|v| !v.trim().is_empty()) {
                options.csv.get_or_insert_with(|| path.trim().to_string());
            }
            if let Some(game) = arg.strip_prefix("--game=").filter(|v| !v.trim().is_empty()) {
                options.game.get_or_insert_with(|| game.trim().to_string());
            }
            if arg == "--sealed-only" {
                options.sealed_only = true;
            }
            if let Some(statuses) = arg
                .strip_prefix("--statuses=")
                .filter(|v| !v.trim().is_empty())
            {
                options
                    .statuses
                    .get_or_insert_with(|| statuses.trim().to_string());
            }
            if arg == "--via-outbox" {
                options.via_outbox = true;
            }
            if arg == "--unlink" {
                options.unlink = true;
            }
            if arg == "--own" {
                options.own = true;
            }
            if let Some(location) = arg
                .strip_prefix("--location=")
                .filter(|v| !v.trim().is_empty())
            {
                options
                    .location
                    .get_or_insert_with(|| location.trim().to_string());
            }
            if let Some(pair) = arg.strip_prefix("--pair=").filter(|v| !v.trim().is_empty()) {
                options.pair.get_or_insert_with(|| pair.trim().to_string());
            }
            if arg == "--override-link" {
                options.override_link = true;
            }
            if let Some(max) = arg.strip_prefix("--max=").filter(|v| !v.trim().is_empty()) {
                options.max.get_or_insert_with(|| max.trim().to_string());
            }
            for (prefix, target) in [
                ("--location-regex=", &mut options.location_regex),
                ("--from=", &mut options.from),
                ("--to=", &mut options.to),
            ] {
                if let Some(value) = arg
                    .strip_prefix(prefix)
                    .filter(|value| !value.trim().is_empty())
                {
                    target.get_or_insert_with(|| value.trim().to_string());
                }
            }
        }
        options
    }
}
/// Check the options that name a value against the arguments as they arrived,
/// before a job reads anything: `Options` keeps a first value and drops an empty
/// one, so only the raw arguments can tell an absent option from one typed
/// without `=`, with a blank value, or twice. `names` are the options that job reads.
pub(crate) fn values_typed(given: &[String], names: &[&str]) -> Result<()> {
    for &name in names {
        let equal = format!("{name}=");
        let mut times = 0usize;
        for arg in given {
            if arg == name {
                bail!("{name} needs its value in the same argument: {name}=<text>");
            }
            let Some(value) = arg.strip_prefix(equal.as_str()) else {
                continue;
            };
            times += 1;
            if value.trim().is_empty() {
                bail!("{arg} narrows nothing: pass {name}=<text> or leave it out");
            }
        }
        if times > 1 {
            bail!("{name} was given {times} times: one value per pass, the first is the one kept");
        }
    }
    Ok(())
}
/// Invoked before any HTTP listeners are opened. Failure means non-zero exit.
pub async fn run(name: &str) -> Result<()> {
    let options = Options::parse(std::env::args().skip(1));
    match name {
        "account-dates" => account_dates::run(&options).await,
        "eur-orders-sweep" => eur::run(&options).await,
        "referral-reconcile" => referral::run(&options).await,
        "cardtrader-seller-reconcile" => cardtrader::run(&options).await,
        "cardtrader-refund-probe" => refund_probe::run(&options).await,
        "cardtrader-pro-floor-reprice" => reprice::run(&options).await,
        "cardtrader-facet-prices" => facet_prices::run(&options).await,
        "price-unpriced-listings" => unpriced::run(&options).await,
        "price-fallback-listings" => fallback_prices::run(&options).await,
        "cardtrader-net-prices" => net_prices::run(&options).await,
        "cardtrader-fee-once" => fee_once::run(&options).await,
        "cardtrader-fee-profile" => fee_profile::run(&options).await,
        "cardtrader-off-sale-audit" => off_sale_audit::run(&options).await,
        "cardtrader-condition-audit" => condition_audit::run(&options).await,
        "listing-condition-set" => condition_set::run(&options).await,
        "cardtrader-group-products" => group_products::run(&options).await,
        "pricing-groups-daily" => pricing_groups::run(&options).await,
        "fx-rates-daily" => fx_rates::run(&options).await,
        "competitive-import" => competitive_import::run(&options).await,
        "competitive-link-cards" => competitive_links::run(&options).await,
        "deck-card-facts" => deck_card_facts::run(&options).await,
        "search-delta" => search::run(&options).await,
        "search-reindex" => search::run_reindex(&options).await,
        "ux-events-retention" => ux_events_retention::run(&options).await,
        _ => bail!("Unknown native job: {name}"),
    }
}
async fn read_pool() -> Result<PgPool> {
    let url = std::env::var("MARKETPLACE_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .context("MARKETPLACE_DATABASE_URL is required")?;
    pool(&url).await
}
async fn pool(url: &str) -> Result<PgPool> {
    PgPoolOptions::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_secs(8))
        .connect(url)
        .await
        .context("marketplace database connect failed")
}
async fn writer_pool(read: &PgPool) -> Result<PgPool> {
    let read_url = std::env::var("MARKETPLACE_DATABASE_URL")
        .or_else(|_| std::env::var("DATABASE_URL"))
        .unwrap_or_default();
    match std::env::var("MARKETPLACE_WRITER_DATABASE_URL")
        .ok()
        .filter(|s| !s.trim().is_empty())
    {
        // The overflow points both URLs at the writer: one pool, not two.
        Some(url) if url.trim() != read_url.trim() => pool(&url).await,
        _ => Ok(read.clone()),
    }
}
fn accounts_firestore() -> Result<pokoin_accounts::firestore::Firestore> {
    pokoin_accounts::DomainState::from_env()
        .firestore()
        .map_err(|e| anyhow::anyhow!(e.to_string()))
}
async fn redis_connection() -> Result<redis::aio::ConnectionManager> {
    // The API's own Valkey (VALKEY_URL / REDIS_URL, else host and port), so a
    // job's seller lock is the one the API's reconcile takes.
    let url = pokoin_config::Config::from_env().valkey_url.unwrap_or_else(|| "redis://127.0.0.1:6380".into());
    let client = redis::Client::open(url)?;
    tokio::time::timeout(Duration::from_secs(5), client.get_connection_manager())
        .await
        .context("Redis connect timed out")?
        .context("Redis connect failed")
}
fn now_ms() -> i64 {
    pokoin_external::time_util::now_ms()
}
fn text(value: Option<&serde_json::Value>) -> String {
    match value {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(serde_json::Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}
fn clipped(value: &str, max: usize) -> String {
    value.chars().take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::Options;

    #[test]
    fn parse_reads_the_off_sale_audit_flags() {
        let options = Options::parse([
            "job".to_string(),
            "cardtrader-off-sale-audit".to_string(),
            "--seller=u1".to_string(),
            "--apply".to_string(),
            "--sealed-only".to_string(),
            "--statuses=inactive,paused".to_string(),
            "--via-outbox".to_string(),
            "--unlink".to_string(),
            "--csv=off-sale.csv".to_string(),
        ]);
        assert_eq!(options.seller.as_deref(), Some("u1"));
        assert!(options.apply);
        assert!(options.sealed_only);
        assert_eq!(options.statuses.as_deref(), Some("inactive,paused"));
        assert!(options.via_outbox);
        assert!(options.unlink);
        assert_eq!(options.csv.as_deref(), Some("off-sale.csv"));
    }

    #[test]
    fn parse_off_sale_audit_defaults_are_off() {
        let options = Options::parse(["job".to_string(), "cardtrader-off-sale-audit".to_string()]);
        assert!(!options.sealed_only);
        assert!(!options.via_outbox);
        assert!(!options.unlink);
        assert!(!options.apply);
        assert!(options.statuses.is_none());
        assert!(options.seller.is_none());
    }

    #[test]
    fn parse_ignores_empty_flag_values() {
        let options = Options::parse([
            "--statuses=   ".to_string(),
            "--seller=".to_string(),
            "--csv=".to_string(),
        ]);
        assert!(options.statuses.is_none());
        assert!(options.seller.is_none());
        assert!(options.csv.is_none());
    }

    #[test]
    fn parse_keeps_the_first_value_of_a_repeated_flag() {
        let options = Options::parse([
            "--statuses=inactive".to_string(),
            "--statuses=sold_out".to_string(),
            "--seller=first".to_string(),
            "--seller=second".to_string(),
        ]);
        assert_eq!(options.statuses.as_deref(), Some("inactive"));
        assert_eq!(options.seller.as_deref(), Some("first"));
    }

    #[test]
    fn parse_reads_the_condition_set_flags() {
        let options = Options::parse([
            "--seller=u1".to_string(),
            "--location-regex=^box-1-".to_string(),
            "--from=NM".to_string(),
            "--to=SP".to_string(),
            "--apply".to_string(),
            "--max=30".to_string(),
            "--max=40".to_string(),
            "--csv=out/set.csv".to_string(),
        ]);
        assert_eq!(options.location_regex.as_deref(), Some("^box-1-"));
        // Both prefixes carry their `=`, so neither option reads as the other.
        assert!(options.location.is_none(), "regex is not location");
        let plain = Options::parse(["--location=box-1-".to_string()]);
        assert!(plain.location_regex.is_none(), "location is not regex");
        assert_eq!(plain.location.as_deref(), Some("box-1-"));
        assert_eq!(options.from.as_deref(), Some("NM"));
        assert_eq!(options.to.as_deref(), Some("SP"));
        assert!(options.apply);
        assert_eq!(options.max.as_deref(), Some("30"));
        assert_eq!(options.csv.as_deref(), Some("out/set.csv"));
        let blank = Options::parse(["--max=".to_string(), "--from=  ".to_string()]);
        assert!(blank.max.is_none(), "an empty ceiling is no ceiling");
        assert!(blank.from.is_none(), "a blank grade is no grade");
    }
}
