//! `job listing-condition-set --seller=<uid> --location-regex=<regex> --from=<cond> --to=<cond> [--apply] [--max=<n>] [--csv=<path>]`
//!
//! A seller stores their boxes in `location` and their grade in `condition`:
//! when the grade of one box was wrong on the way in, every listing of
//! `box-1-*` has to move from Near Mint to Slightly Played. The seller does that
//! in MyPokoin with the bulk edit; this job is the same write for one seller, on
//! the same code — `PATCH /api/marketplace-listings?action=bulk`, reached through
//! [`pokoin_commerce::handlers::listings::operator_patch_listings`] — so the row
//! update with its compare, the listing event, the pricing-group guard, the
//! outbox, the cache invalidation, the sync kick and the CardTrader facet push
//! under the seller's own link rule happen there and not a second way here.
//!
//! A dry run unless `--apply`, and the patch it sends is `{"condition": <to>}`
//! and nothing else: no price, no quantity, no status, no location. A condition
//! patch names no price and no group, so a grouped listing keeps its group and
//! the next reprice runs over it as usual. An apply runs under the seller's
//! reconcile lock (one that is held says `stoppedBy: busy`), changes at most
//! `--max` listings (200) and nothing at all when more match or when the scan hit
//! its bound (`over_max`, `over_scan`), and ends itself before the service
//! timeout would (`time_budget`). One listing is one request, and it is asked of
//! the writer again directly before that request — the plan came off the read
//! pool minutes earlier — so a listing the seller delisted, sold or graded
//! differently in the meantime is counted in `skipped` instead of written over.
//! The re-ask and the `UPDATE` are two statements, so the seller's own write can
//! still take the last copy between them: the damage is one listing carrying the
//! new grade while it is out of stock — a row the seller sees and edits, never a
//! quantity, a price or another seller's card.
//! The request CardTrader answers with its rate limit ends the pass
//! (`rate_limited`); a rerun continues where it stopped, because a listing
//! already at `--to` leaves the selection. Every read and every write is bound
//! to `--seller`.
use super::{clipped, text, Options};
use anyhow::{bail, Context, Result};
use pokoin_commerce::handlers::listings::operator_patch_listings;
use pokoin_external::cardtrader::client::HTTP_ERROR_PREFIX;
use pokoin_external::price_check::condition_key;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How many locations the summary names.
const LOCATION_LIMIT: usize = 60;

/// How many matched listings, and how many failures, the summary shows.
const SAMPLE_LIMIT: usize = 20;

/// How many listings an apply pass may change when `--max` says nothing else.
const DEFAULT_MAX: usize = 200;

/// The read asks for one more than this. A scan that came back fuller than this
/// is no longer the whole selection, and a truncated plan must not be written
/// from, so the pass says `over_scan` and changes nothing.
const SCAN_LIMIT: usize = 2000;

/// How long one pass takes before it reports `time_budget` instead of waiting to
/// be killed by the service timeout in the middle of a write.
const PASS_SECONDS: u64 = 900;

/// How long the reconcile lock is held per hold; renewed with every request.
const LOCK_SECONDS: u64 = 900;

/// The grades Pokoin stores. `condition_key` leaves any other word standing as
/// it is, so a word outside this list is a typo, refused before anything is read.
const KNOWN: [&str; 5] = ["NM", "SP", "MP", "PL", "Poor"];

/// The options that name a value: each one typed without `=`, blank, or twice is a
/// command nobody finished, so `super::values_typed` stops the job on it.
const VALUE_OPTIONS: [&str; 4] = ["--location-regex", "--from", "--to", "--max"];

/// The seller's live listings in the locations the regex gives; the regex is
/// bound, never inlined. The condition is compared in Rust with `condition_key`,
/// so one grade spelled four ways is one `--from`.
const LISTINGS_SQL: &str = r#"
  select listing.id::text as id, listing.card_name, listing.set_name, listing.collector_number,
         listing.language, listing.location, listing.condition,
         listing.price_pkn::float8 as price_pkn
  from public.marketplace_user_listings as listing
  where listing.seller_uid = $1
    and listing.status = 'active'
    and listing.quantity_available > 0
    and listing.location ~ $2
  order by listing.location, listing.card_name, listing.id
  limit $3
"#;

/// What one listing still is, asked of the writer directly before its request.
/// Bound to the seller, so a row that comes back was theirs.
const STILL_SQL: &str = r#"
  select listing.status, listing.condition, listing.quantity_available
  from public.marketplace_user_listings as listing
  where listing.id = $1::uuid and listing.seller_uid = $2
"#;

/// What the operator asked for, once the checks that need no database pass.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub seller: String,
    pub regex: String,
    /// The `condition_key` of `--from`.
    pub from: String,
    /// The `condition_key` of `--to`.
    pub to: String,
    pub apply: bool,
    pub max: usize,
}

/// `--max=<n>`: the ceiling of an apply pass, 200 when the operator names none.
pub fn ceiling(raw: Option<&str>) -> Result<usize> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_MAX);
    };
    let max: usize = raw
        .trim()
        .parse()
        .with_context(|| format!("--max=<n> wants a whole number of listings, not {raw:?}"))?;
    if max == 0 {
        bail!("--max=<n> wants at least 1 listing");
    }
    Ok(max)
}

/// The four required options, each typed whole and once (`super::values_typed`).
/// `--from` and `--to` each mean one grade through `condition_key`, and they must
/// mean two different known ones.
pub fn asked_for(options: &Options) -> Result<Job> {
    super::values_typed(&options.given, &VALUE_OPTIONS)?;
    let seller = options
        .seller
        .clone()
        .context("--seller=<uid> is required")?;
    let regex = options
        .location_regex
        .clone()
        .context("--location-regex=<regex> is required")?;
    let raw_from = options.from.clone().context("--from=<cond> is required")?;
    let raw_to = options.to.clone().context("--to=<cond> is required")?;
    let from = condition_key(&raw_from);
    let to = condition_key(&raw_to);
    for (name, key) in [("--from", &from), ("--to", &to)] {
        if !KNOWN.contains(&key.as_str()) {
            bail!("{name}={key} is no Pokoin condition (NM, SP, MP, PL, Poor)");
        }
    }
    if from == to {
        bail!("--from={raw_from} and --to={raw_to} both mean {to}: nothing to change");
    }
    Ok(Job {
        seller,
        regex,
        from,
        to,
        apply: options.apply,
        max: ceiling(options.max.as_deref())?,
    })
}

/// Does this row carry the grade `from`? A row with no grade at all is nobody's
/// `--from`: `condition_key` turns an empty string into an empty key, and
/// `asked_for` never lets a pass start from an empty one.
fn is_from(row: &Value, from: &str) -> bool {
    let key = condition_key(&text(row.get("condition")));
    !key.is_empty() && key == from
}

/// The listings this job means: of the matched rows, the ones whose stored
/// condition means `from`.
pub fn selected(rows: &[Value], from: &str) -> Vec<Value> {
    rows.iter()
        .filter(|row| is_from(row, from))
        .cloned()
        .collect()
}

/// What becomes of one listing when its turn comes.
#[derive(Debug, PartialEq, Eq)]
pub enum Turn {
    /// The save path is asked for it.
    Send,
    /// Counted under this `skipped` reason and never written.
    Skip(&'static str),
}

/// The second look, taken off the writer directly before this listing's own
/// request: still the seller's, still on sale, still a copy left, still `--from`.
pub fn turn_of(row: Option<&Value>, from: &str) -> Turn {
    match row {
        None => Turn::Skip("not_owner"),
        Some(row) if row["status"] != "active" => Turn::Skip("not_active"),
        Some(row) if copies(row) <= 0 => Turn::Skip("sold_out"),
        Some(row) if !is_from(row, from) => Turn::Skip("other_condition"),
        Some(_) => Turn::Send,
    }
}

/// How many copies the writer counts for this row. A row whose quantity is not a
/// number has none: nothing is written to a listing that cannot be read.
fn copies(row: &Value) -> i64 {
    row["quantity_available"].as_i64().unwrap_or(0)
}

/// Why an apply writes nothing before its first request: more matched than
/// `--max`, or a scan that came back fuller than `scan_limit`, which makes the
/// selection unknown. A scan of exactly the bound is the whole story.
pub fn refused(
    scanned: usize,
    matched: usize,
    max: usize,
    scan_limit: usize,
) -> Option<&'static str> {
    if matched > max {
        return Some("over_max");
    }
    (scanned > scan_limit).then_some("over_scan")
}

/// Has the pass spent its time? It stops between listings, never during one.
pub fn out_of_time(spent: Duration, budget: Duration) -> bool {
    spent >= budget
}

/// Locations by how many matched listings they hold, biggest first, at most
/// `limit` of them.
pub fn by_location(rows: &[Value], limit: usize) -> Vec<(String, usize)> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for row in rows {
        *counts.entry(text(row.get("location"))).or_default() += 1;
    }
    let mut entries: Vec<(String, usize)> = counts.into_iter().collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    entries.truncate(limit);
    entries
}

/// Did CardTrader answer this failure with its rate limit? That is the one
/// failure a pass stops for: the rest belong to the listing itself. The failed
/// entry carries the code CardTrader answered with, so no sentence is read.
pub fn rate_limited(failed: &Value) -> bool {
    let limited = format!("{HTTP_ERROR_PREFIX}429");
    failed
        .as_array()
        .into_iter()
        .flatten()
        .any(|entry| entry["code"].as_str().is_some_and(|code| code == limited))
}

/// How many listings this answer says left the CardTrader product its live
/// siblings share: the answer names them, because no PUT tells the caller.
fn left_shared(answer: &Value) -> i64 {
    answer["leftSharedProduct"].as_array().map_or(0, Vec::len) as i64
}

/// How many listings this answer says left a pricing group.
fn left_groups(answer: &Value) -> i64 {
    answer["leftPricingGroups"].as_array().map_or(0, Vec::len) as i64
}

fn bump(summary: &mut Value, key: &str, n: i64) {
    summary[key] = json!(summary[key].as_i64().unwrap_or(0) + n);
}

fn bump_in(summary: &mut Value, map: &str, key: &str) {
    let entry = &mut summary[map][key];
    *entry = json!(entry.as_i64().unwrap_or(0) + 1);
}

/// One listing's failure, at most `SAMPLE_LIMIT` of them kept.
fn note_failure(summary: &mut Value, id: &str, message: &str) {
    if let Some(errors) = summary["errors"].as_array_mut() {
        if errors.len() < SAMPLE_LIMIT {
            errors.push(json!({"listingId": id, "error": clipped(message, 300)}));
        }
    }
}

fn csv_cell(value: &str) -> String {
    if value.contains([',', '"', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_string()
    }
}

/// The lock the CardTrader reconcile takes around a seller's product writes: one
/// writer of those products at a time, so this pass shares it with the audits.
struct Lock {
    redis: redis::aio::ConnectionManager,
    key: String,
    owner: String,
}

impl Lock {
    /// `Ok(None)`: another pass holds it, so this one writes nothing.
    async fn acquire(seller: &str) -> Result<Option<Self>> {
        let mut redis = super::redis_connection()
            .await
            .context("the reconcile lock needs Valkey/Redis")?;
        let key = pokoin_external::redis::lock_key("ct-reconcile", seller);
        // Random, the way the reconcile's owner is: two hosts can share a pid, and
        // the one that does must not be able to release the other's lock.
        let owner = format!(
            "condition-set-{}",
            pokoin_external::scan_connect::random_secret(16)
        );
        let set: Option<String> = redis::cmd("SET")
            .arg(&key)
            .arg(&owner)
            .arg("NX")
            .arg("EX")
            .arg(LOCK_SECONDS)
            .query_async(&mut redis)
            .await?;
        Ok(set.map(|_| Self { redis, key, owner }))
    }

    async fn renew(&mut self) -> Result<()> {
        let script = redis::Script::new(
            r#"if redis.call("get", KEYS[1]) == ARGV[1] then return redis.call("expire", KEYS[1], ARGV[2]) else return 0 end"#,
        );
        let kept: i64 = script
            .key(&self.key)
            .arg(&self.owner)
            .arg(LOCK_SECONDS)
            .invoke_async(&mut self.redis)
            .await?;
        if kept != 1 {
            bail!("lost the reconcile lock; stopping");
        }
        Ok(())
    }

    async fn release(mut self) {
        let script = redis::Script::new(
            r#"if redis.call("get", KEYS[1]) == ARGV[1] then return redis.call("del", KEYS[1]) else return 0 end"#,
        );
        let _: Result<i64, _> = script
            .key(&self.key)
            .arg(&self.owner)
            .invoke_async(&mut self.redis)
            .await;
    }
}

/// The state the save path runs on: the commerce state of the running API,
/// built here from the job's own pools and credentials (same wiring as
/// `apps/api/src/main.rs`), so the save needs nothing the API does not have.
async fn save_state(
    external: &pokoin_external::DomainState,
) -> Result<pokoin_commerce::DomainState> {
    let read = external.db.read("pokemon").await?;
    let write = external.db.writer()?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .context("the save path's http client failed")?;
    Ok(pokoin_commerce::DomainState::with_pools(
        pokoin_commerce::CommerceConfig::from_env(),
        read,
        write,
        super::redis_connection().await.ok(),
        Arc::new(pokoin_commerce::auth::FirebaseVerifier::new(
            std::env::var("FIREBASE_PROJECT_ID").unwrap_or_default(),
            http.clone(),
        )),
        pokoin_commerce::FirestoreClient::from_env(http).ok(),
    ))
}

/// Send the selection through the seller's bulk save, one listing per request,
/// each asked of the writer again and each under the lock, until CardTrader
/// answers with its rate limit or the pass runs out of its own time.
async fn write_pass(
    external: &pokoin_external::DomainState,
    state: &pokoin_commerce::DomainState,
    job: &Job,
    plan: &[&str],
    summary: &mut Value,
    lock: &mut Lock,
) -> Result<()> {
    let patch = json!({ "condition": job.to });
    let budget = Duration::from_secs(PASS_SECONDS);
    let started = Instant::now();
    for id in plan {
        if out_of_time(started.elapsed(), budget) {
            summary["stoppedBy"] = json!("time_budget");
            return Ok(());
        }
        lock.renew().await?;
        let live = external
            .db
            .write("pokemon", STILL_SQL, &[json!(id), json!(&job.seller)])
            .await
            .with_context(|| format!("re-asking listing {id} failed"))?;
        if let Turn::Skip(reason) = turn_of(live.first(), &job.from) {
            bump_in(summary, "skipped", reason);
            continue;
        }
        bump(summary, "requests", 1);
        let sent = operator_patch_listings(state, &job.seller, &[id.to_string()], &patch).await;
        let answer = match sent {
            Err(error) => bail!("the bulk save refused {id}: {}", error.message),
            Ok(answer) => answer,
        };
        bump(
            summary,
            "changed",
            answer["updated"].as_array().map_or(0, Vec::len) as i64,
        );
        bump(summary, "leftSharedProduct", left_shared(&answer));
        bump(summary, "leftPricingGroups", left_groups(&answer));
        let failed = answer["failed"].as_array().cloned().unwrap_or_default();
        bump(summary, "failed", failed.len() as i64);
        for entry in &failed {
            note_failure(summary, &text(entry.get("id")), &text(entry.get("error")));
        }
        if rate_limited(&answer["failed"]) {
            summary["stoppedBy"] = json!("rate_limited");
            return Ok(());
        }
    }
    Ok(())
}

/// Build the save state first, then take the seller's reconcile lock and run the
/// pass under it; a lock another pass holds means this one writes nothing. Every
/// way out of the lock releases it before the pass's own result is returned.
async fn apply(
    external: &pokoin_external::DomainState,
    job: &Job,
    matched: &[Value],
    summary: &mut Value,
) -> Result<()> {
    let state = save_state(external).await?;
    let Some(mut lock) = Lock::acquire(&job.seller).await? else {
        summary["stoppedBy"] = json!("busy");
        return Ok(());
    };
    let plan: Vec<&str> = matched
        .iter()
        .filter_map(|row| row["id"].as_str())
        .collect();
    let pass = write_pass(external, &state, job, &plan, summary, &mut lock).await;
    lock.release().await;
    pass
}

/// An existing report is never written over, and neither is one this job cannot
/// prove absent: the operator names a new file before anything is read.
fn refuses_overwrite(path: Option<&str>) -> Result<()> {
    let Some(path) = path else {
        return Ok(());
    };
    match std::fs::symlink_metadata(path) {
        Ok(_) => bail!("--csv={path} exists; nothing was read or written. Name a new file."),
        // A path this job cannot look at might exist, so it is refused too: only a
        // clear "not found" says there is no report standing in the way.
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            bail!("--csv={path} cannot be looked at ({error}); name a new file.")
        }
        Err(_) => Ok(()),
    }
}

pub(super) async fn run(options: &Options) -> Result<()> {
    let job = asked_for(options)?;
    refuses_overwrite(options.csv.as_deref())?;
    let state = pokoin_external::DomainState::from_env(2).await?;
    let rows = state
        .db
        .query(
            "pokemon",
            LISTINGS_SQL,
            &[
                json!(&job.seller),
                json!(&job.regex),
                json!((SCAN_LIMIT + 1) as i64),
            ],
        )
        .await
        .context("the listing read failed; is --location-regex a valid regular expression?")?;
    let matched = selected(&rows, &job.from);

    let mut summary = json!({
        "seller": job.seller, "apply": job.apply, "regex": job.regex,
        "from": job.from, "to": job.to, "scanned": rows.len(), "matched": matched.len(),
        "byLocation": {}, "sample": [], "max": job.max, "scanLimit": SCAN_LIMIT,
        "requests": 0, "changed": 0, "failed": 0, "skipped": {},
        "leftSharedProduct": 0, "leftPricingGroups": 0,
        "stoppedBy": "done", "errors": [],
    });
    for (location, count) in by_location(&matched, LOCATION_LIMIT) {
        summary["byLocation"][location] = json!(count);
    }
    summary["sample"] = json!(matched
        .iter()
        .take(SAMPLE_LIMIT)
        .map(|row| json!({
            "cardName": text(row.get("card_name")), "set": text(row.get("set_name")),
            "number": text(row.get("collector_number")), "language": text(row.get("language")),
            "location": text(row.get("location")), "price": row["price_pkn"].clone(),
        }))
        .collect::<Vec<_>>());
    let refusal = refused(rows.len(), matched.len(), job.max, SCAN_LIMIT);
    if let Some(reason) = refusal {
        summary["stoppedBy"] = json!(reason);
        if reason == "over_scan" {
            summary["advice"] = json!("narrow --location-regex");
        }
    }

    if let Some(path) = &options.csv {
        let mut out = String::from(
            "id,card,set,number,language,location,old_condition,new_condition,price\n",
        );
        for row in &matched {
            out.push_str(
                &[
                    csv_cell(&text(row.get("id"))),
                    csv_cell(&text(row.get("card_name"))),
                    csv_cell(&text(row.get("set_name"))),
                    csv_cell(&text(row.get("collector_number"))),
                    csv_cell(&text(row.get("language"))),
                    csv_cell(&text(row.get("location"))),
                    csv_cell(&text(row.get("condition"))),
                    csv_cell(&job.to),
                    csv_cell(&text(row.get("price_pkn"))),
                ]
                .join(","),
            );
            out.push('\n');
        }
        std::fs::write(path, out).with_context(|| format!("writing {path}"))?;
        summary["csv"] = json!(path);
    }

    // Only an apply that was not refused and has something to change reaches the
    // save path.
    if job.apply && refusal.is_none() && !matched.is_empty() {
        if let Err(error) = apply(&state, &job, &matched, &mut summary).await {
            summary["stoppedBy"] = json!("error");
            summary["error"] = json!(clipped(&error.to_string(), 300));
            println!("listing condition set {summary}");
            return Err(error);
        }
    }
    println!("listing condition set {summary}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        asked_for, by_location, ceiling, out_of_time, rate_limited, refused, selected, turn_of,
        Job, Turn, DEFAULT_MAX, LOCATION_LIMIT, SAMPLE_LIMIT,
    };
    use pokoin_external::cardtrader::client::HTTP_ERROR_PREFIX;
    use pokoin_external::price_check::condition_key;
    use serde_json::{json, Value};
    use std::time::Duration;

    fn options(args: &[&str]) -> super::Options {
        super::Options::parse(
            std::iter::once("job".to_string())
                .chain(std::iter::once("listing-condition-set".to_string()))
                .chain(args.iter().map(|arg| arg.to_string())),
        )
    }

    const FULL: &[&str] = &[
        "--seller=u1",
        "--location-regex=^box-1-",
        "--from=NM",
        "--to=SP",
    ];

    #[test]
    fn every_option_is_required() {
        for flag in ["--seller", "--location-regex", "--from", "--to"] {
            let args: Vec<&str> = FULL
                .iter()
                .filter(|arg| !arg.starts_with(flag))
                .copied()
                .collect();
            let error = asked_for(&options(&args)).unwrap_err().to_string();
            assert!(error.starts_with(flag), "{flag}: {error}");
        }
    }

    /// A value option has to be typed whole and once: bare, blank or repeated it is
    /// a command nobody finished, and the job must not run on its default instead.
    #[test]
    fn a_value_option_must_be_typed_whole_once() {
        let whole = [
            "--seller=u1",
            "--location-regex=^box",
            "--from=NM",
            "--to=SP",
        ];
        for broken in [
            ["--max", "5"].as_slice(),
            ["--max="].as_slice(),
            ["--from=NM", "--from=SP"].as_slice(),
            ["--location-regex"].as_slice(),
            ["--to=  "].as_slice(),
        ] {
            let args: Vec<&str> = whole.iter().chain(broken.iter()).copied().collect();
            let name = broken[0].split('=').next().unwrap_or_default();
            let error = asked_for(&options(&args)).unwrap_err().to_string();
            assert!(error.starts_with(name), "{args:?}: {error}");
        }
        let job = asked_for(&options(&[
            "--seller=u1",
            "--location-regex=^box",
            "--from=NM",
            "--to=SP",
            "--max=5",
        ]))
        .expect("typed whole, once");
        assert_eq!(job.max, 5);
    }

    #[test]
    fn an_unknown_grade_is_refused_for_both_ends() {
        let from = asked_for(&options(&[
            "--seller=u1",
            "--location-regex=^box",
            "--from=Mint Condition",
            "--to=SP",
        ]))
        .unwrap_err()
        .to_string();
        assert_eq!(
            from,
            "--from=MINT CONDITION is no Pokoin condition (NM, SP, MP, PL, Poor)"
        );
        let to = asked_for(&options(&[
            "--seller=u1",
            "--location-regex=^box",
            "--from=NM",
            "--to=sharp",
        ]))
        .unwrap_err()
        .to_string();
        assert_eq!(
            to,
            "--to=SHARP is no Pokoin condition (NM, SP, MP, PL, Poor)"
        );
    }

    #[test]
    fn two_spellings_of_one_grade_change_nothing() {
        let error = asked_for(&options(&[
            "--seller=u1",
            "--location-regex=^box",
            "--from=Near Mint",
            "--to=Mint",
        ]))
        .unwrap_err()
        .to_string();
        assert!(error.contains("both mean NM"), "{error}");
    }

    #[test]
    fn the_words_of_a_grade_are_the_same_grade() {
        // Excellent and EX are Slightly Played, so they pair with NM, not with SP.
        for spelling in ["Excellent", "EX", "lightly played"] {
            let to = format!("--to={spelling}");
            let job = asked_for(&options(&[
                "--seller=u1",
                "--location-regex=^box",
                "--from=NM",
                to.as_str(),
            ]))
            .unwrap();
            assert_eq!(job.to, "SP", "{spelling}");
        }
        assert_eq!(condition_key("DMG"), "Poor");
        let job = asked_for(&options(&[
            "--seller=u1",
            "--location-regex=^box",
            "--from=damaged",
            "--to=PLD",
        ]))
        .unwrap();
        assert_eq!(
            job,
            Job {
                seller: "u1".into(),
                regex: "^box".into(),
                from: "Poor".into(),
                to: "PL".into(),
                apply: false,
                max: DEFAULT_MAX,
            }
        );
    }

    #[test]
    fn apply_and_the_ceiling_come_from_the_flags() {
        let job = asked_for(&options(&[
            FULL[0], FULL[1], FULL[2], FULL[3], "--apply", "--max=10",
        ]))
        .unwrap();
        assert!(job.apply);
        assert_eq!(job.max, 10);
        let dry = asked_for(&options(FULL)).unwrap();
        assert!(!dry.apply);
        assert_eq!(dry.max, DEFAULT_MAX);
    }

    #[test]
    fn max_defaults_and_refuses_a_useless_ceiling() {
        assert_eq!(ceiling(None).unwrap(), DEFAULT_MAX);
        assert_eq!(ceiling(Some(" 25 ")).unwrap(), 25);
        assert!(ceiling(Some("0"))
            .unwrap_err()
            .to_string()
            .contains("at least 1"));
        assert!(ceiling(Some("many"))
            .unwrap_err()
            .to_string()
            .contains("whole number"));
    }

    #[test]
    fn an_apply_refuses_a_selection_it_cannot_see_wholly() {
        assert_eq!(refused(10, 200, 200, 2000), None);
        assert_eq!(refused(10, 201, 200, 2000), Some("over_max"));
        assert_eq!(refused(4, 5, 5, 90), None);
        // A scan that came back fuller than its bound hides listings behind it, so
        // nothing is written from it; exactly the bound is the whole selection.
        assert_eq!(refused(90, 5, 200, 90), None);
        assert_eq!(refused(91, 5, 200, 90), Some("over_scan"));
        // `--max` is the operator's own number, so it is reported first.
        assert_eq!(refused(91, 201, 200, 90), Some("over_max"));
    }

    #[test]
    fn a_pass_ends_on_its_own_clock() {
        let budget = Duration::from_secs(60);
        assert!(!out_of_time(Duration::ZERO, budget));
        assert!(!out_of_time(Duration::from_secs(59), budget));
        assert!(out_of_time(Duration::from_secs(60), budget));
        assert!(out_of_time(Duration::from_secs(120), budget));
    }

    fn listing(location: &str, condition: &str) -> Value {
        json!({ "location": location, "condition": condition })
    }

    #[test]
    fn the_selection_is_one_grade_of_the_matched_rows() {
        let rows = [
            listing("box-1-a", "Near Mint"),
            listing("box-1-b", "NM"),
            listing("box-1-c", "Mint"),
            listing("box-1-d", "Slightly Played"),
            listing("box-1-e", ""),
        ];
        let picked = selected(&rows, "NM");
        let places: Vec<&str> = picked
            .iter()
            .map(|row| row["location"].as_str().unwrap_or_default())
            .collect();
        assert_eq!(places, ["box-1-a", "box-1-b", "box-1-c"]);
        // A listing of another grade is not it, and neither is one with no grade
        // stored: an ungraded row belongs to no `--from`.
        assert_eq!(selected(&rows, "SP").len(), 1);
        assert_eq!(selected(&rows, "").len(), 0);
    }

    /// The writer's second look at one listing.
    fn still(status: &str, condition: &str, copies: i64) -> Value {
        json!({
            "status": status,
            "condition": condition,
            "quantity_available": copies,
        })
    }

    #[test]
    fn a_listing_is_judged_when_its_turn_comes() {
        assert_eq!(turn_of(None, "NM"), Turn::Skip("not_owner"));
        let gone = still("sold", "NM", 3);
        assert_eq!(turn_of(Some(&gone), "NM"), Turn::Skip("not_active"));
        // Still on sale, still this grade, and no copy left to grade.
        let sold_out = still("active", "NM", 0);
        assert_eq!(turn_of(Some(&sold_out), "NM"), Turn::Skip("sold_out"));
        let recgraded = still("active", "Played", 2);
        assert_eq!(
            turn_of(Some(&recgraded), "NM"),
            Turn::Skip("other_condition")
        );
        let ungraded = still("active", "", 2);
        assert_eq!(
            turn_of(Some(&ungraded), "NM"),
            Turn::Skip("other_condition")
        );
        let ready = still("active", "Near Mint", 1);
        assert_eq!(turn_of(Some(&ready), "NM"), Turn::Send);
    }

    #[test]
    fn by_location_names_the_biggest_locations_first() {
        let mut rows = vec![listing("b", "NM"); 3];
        rows.extend(vec![listing("a", "NM"); 5]);
        rows.extend(vec![listing("c", "NM"); 5]);
        assert_eq!(
            by_location(&rows, 2),
            vec![("a".to_string(), 5), ("c".to_string(), 5)]
        );
        assert_eq!(by_location(&[], 4), Vec::<(String, usize)>::new());
    }

    #[test]
    fn by_location_is_capped() {
        let rows: Vec<Value> = (0..(LOCATION_LIMIT + 10))
            .map(|n| listing(&format!("box-{n}"), "NM"))
            .collect();
        assert_eq!(by_location(&rows, LOCATION_LIMIT).len(), LOCATION_LIMIT);
    }

    #[test]
    fn only_the_rate_limit_stops_a_pass() {
        let limited = format!("{HTTP_ERROR_PREFIX}429");
        let entries = json!([
            {"id": "x", "code": limited, "error": "CardTrader refused the change."},
            {"id": "y", "code": "cardtrader_refused", "error": "HTTP 429 in its words"},
            {"id": "z", "code": "insufficient_quantity", "error": "Not enough quantity."},
        ]);
        // The code CardTrader answered with is all that stops a pass: a sentence
        // that merely quotes 429 is not a rate limit.
        assert!(rate_limited(&json!([entries[0].clone()])));
        assert!(!rate_limited(&json!([entries[1].clone()])));
        assert!(!rate_limited(&json!([entries[2].clone()])));
        assert!(!rate_limited(&json!([])));
        assert!(!rate_limited(&Value::Null));
    }

    #[test]
    fn a_departure_the_answer_names_is_counted() {
        let answer = json!({
            "updated": [{"id": "a"}, {"id": "b"}],
            "leftSharedProduct": ["a"],
            "leftPricingGroups": [{"id": "a", "groupId": "box-1"}],
        });
        assert_eq!(super::left_shared(&answer), 1);
        assert_eq!(super::left_groups(&answer), 1);
        // The mark is the answer's list of ids, never a key on a listing row.
        assert_eq!(super::left_shared(&answer["updated"]), 0);
        assert_eq!(super::left_groups(&Value::Null), 0);
    }

    #[test]
    fn an_existing_report_is_never_written_over() {
        // The working directory is there on every machine, so the refusal needs no
        // file of its own; an absent name is the half that has to pass.
        let refused = super::refuses_overwrite(Some("."));
        let said = refused.unwrap_err().to_string();
        assert!(said.contains("--csv=. exists"), "{said}");
        assert!(super::refuses_overwrite(None).is_ok());
        assert!(super::refuses_overwrite(Some("absent.csv")).is_ok());
        // A path that cannot be looked at is no proof of an absent report: here a
        // file asked to hold one, which is an error that is not "not found".
        let blocked = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml/report.csv");
        let why = super::refuses_overwrite(Some(blocked)).unwrap_err();
        assert!(why.to_string().contains("cannot be looked at"), "{blocked}");
    }

    #[test]
    fn failures_are_kept_up_to_the_sample_limit() {
        let mut summary = json!({ "errors": [] });
        for n in 0..(SAMPLE_LIMIT + 5) {
            super::note_failure(&mut summary, &n.to_string(), &"x".repeat(400));
        }
        let errors = summary["errors"].as_array().unwrap();
        assert_eq!(errors.len(), SAMPLE_LIMIT);
        assert_eq!(errors[0]["listingId"], "0");
        assert_eq!(errors[0]["error"].as_str().unwrap().chars().count(), 300);
    }
}
