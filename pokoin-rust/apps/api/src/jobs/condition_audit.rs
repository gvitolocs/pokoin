//! `job cardtrader-condition-audit --seller=<uid> [--apply] [--csv=<path>]`
//!
//! A Pokoin listing and the CardTrader product made from it must say the same
//! condition. A listing stored as Poor stood on CardTrader as Near Mint until
//! `push::pokemon_properties` mapped it, so a product made before that carries
//! a word Pokoin would never send, and nothing re-sends a condition unless the
//! seller saves the listing again (`listing_sync::push_saved_facets`). This job
//! is the manual pass over that invariant: one `/products/export` read says
//! what a product carries on CardTrader, and the listing side is the one
//! mapping the push uses — the job never carries a mapping of its own.
//!
//! A dry run unless `--apply`, and it writes nothing to the Pokoin database:
//! the listing already holds the right condition. Any connected seller is
//! audited: a link that keeps Pokoin off CardTrader (`writes: false`,
//! `writeRefusal`) runs to the end and is reported, and even `--apply` sends
//! nothing for it. Only a product Pokoin made (a `push` link row) is corrected,
//! with the body a condition fix needs and nothing more (`push::condition_body`
//! over `PUT /products/:id`: the condition property alone, `error_mode`
//! strict), so a language or a printing flag the seller set on CardTrader
//! survives it; an `import` or `match` product is the seller's own and is
//! reported only. Two words of one condition are not a mismatch: they are
//! counted `sameMeaning` and never written. A product a live sibling is still
//! selling is never refaceted (`siblings`), a listing is asked of the database
//! again directly before its write (`skipped.changed`), one pass at a time
//! holds the reconcile lock of the seller (`stoppedBy: busy` otherwise), a write
//! is refused when the export had rows it could not read, and the pass is at
//! most 5 writes a second, stopping at the first 429 (a rerun continues); a 404
//! is `gone` and is never retried.
use super::{clipped, text, Options};
use anyhow::{bail, Context, Result};
use pokoin_commerce::listing_sync::EditOutcome;
use pokoin_external::cardtrader::sync_core::{self, ProductsExport};
use pokoin_external::cardtrader::{integration, link, push};
use pokoin_external::price_check::condition_key;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// At most five CardTrader writes a second (`cardtrader-fee-once`).
const CT_MIN_INTERVAL: Duration = Duration::from_millis(200);

/// How long the reconcile lock of this seller is held without renewing it.
const LOCK_SECONDS: u64 = 900;

/// How many mismatches the summary shows.
const SAMPLE_LIMIT: usize = 20;

/// The link origin of a product Pokoin made: the only one Pokoin corrects.
const ORIGIN_PUSH: &str = "push";

/// Reported for a mismatched product with no link row: nothing says who made it.
const ORIGIN_NONE: &str = "none";

/// The seller's live listings that stand on a CardTrader product.
/// `has_active_sibling` is the save's sibling rule (`SIBLINGS_SQL`): another
/// live listing sells the same product.
const LISTINGS_SQL: &str = r#"
  select listing.id::text as id, listing.card_name, listing.set_name, listing.collector_number,
         listing.condition, listing.language, listing.source_listing_id,
         coalesce(nullif(listing.marketplace_game, ''), 'pokemon') as game,
         listing.graded, listing.signed, listing.altered, listing.reverse,
         listing.first_edition, listing.foil_state,
         exists (select 1 from public.marketplace_user_listings as sib
                 where sib.seller_uid = listing.seller_uid
                   and sib.source_listing_id = listing.source_listing_id
                   and sib.id <> listing.id and sib.status = 'active') as has_active_sibling
  from public.marketplace_user_listings as listing
  where listing.seller_uid = $1
    and listing.status = 'active'
    and listing.quantity_available > 0
    and listing.source_listing_id ~ '^ct:[0-9]+$'
  order by listing.card_name, listing.id
"#;

/// One link origin per product of one seller (`push`, `import`, `match`).
const LINK_ORIGINS_SQL: &str =
    "select ct_product_id as product_id, origin from public.marketplace_cardtrader_product_links where seller_uid = $1";

/// Is this listing still the only live one on its product? Asked directly before
/// a write: the plan it comes from was read minutes earlier.
const ALONE_SQL: &str = r#"
  select listing.status = 'active' and listing.quantity_available > 0
           and not exists (select 1 from public.marketplace_user_listings as sib
                           where sib.seller_uid = listing.seller_uid
                             and sib.source_listing_id = listing.source_listing_id
                             and sib.id <> listing.id and sib.status = 'active') as alone
  from public.marketplace_user_listings as listing
  where listing.id = $1::uuid and listing.seller_uid = $2
"#;

/// What a mismatch does with `--apply`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Pokoin made the product: its condition is sent.
    Repair,
    /// The seller's own product (`import`, `match`, no link row): reported only.
    OwnProduct,
    /// Another live listing sells the same product: never refaceted for one.
    Siblings,
}

/// One listing whose product says another condition on CardTrader.
#[derive(Debug, Clone)]
pub struct Mismatch {
    pub listing_id: String,
    pub product_id: String,
    pub card_name: String,
    pub set_name: String,
    pub collector_number: String,
    pub language: String,
    /// The condition Pokoin would send this listing.
    pub pokoin_condition: String,
    /// The condition the product carries on CardTrader.
    pub ct_condition: String,
    pub origin: String,
    pub action: Action,
}

/// What one seller's listings and its export compare to.
#[derive(Debug, Default)]
pub struct Plan {
    /// Export rows the read could not parse: such an export compares nothing.
    pub unreadable_rows: usize,
    pub compared: usize,
    pub same: usize,
    /// Part of `same`: one condition, another spelling of it. Never written.
    pub same_meaning: usize,
    pub not_in_export: usize,
    pub mismatches: Vec<Mismatch>,
    /// Listings this pass left out, by reason.
    pub skipped: Vec<&'static str>,
}

/// What the seller's CardTrader link allows. An audit runs for any connected
/// seller, so a link that only forbids writing reports instead of stopping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Writes {
    /// No reason: `--apply` may send a correction.
    Send,
    /// A link Pokoin never writes through: report, and `--apply` sends nothing.
    Report(&'static str),
    /// No CardTrader to read: the job stops before the export.
    Stop(&'static str),
}

/// The reasons that leave nothing to compare: the export read itself needs
/// CardTrader to be there.
const STOP_REASONS: &[&str] = &["not_connected", "one_day_ready"];

/// What [`link::edit_skip_reason`] means for this job.
pub fn writes_allowed(reason: Option<&'static str>) -> Writes {
    match reason {
        None => Writes::Send,
        Some(reason) if STOP_REASONS.contains(&reason) => Writes::Stop(reason),
        Some(reason) => Writes::Report(reason),
    }
}

impl Writes {
    /// Why `--apply` must count a repair as skipped instead of sending it;
    /// `None` sends it. A dry run sends nothing, so it never asks.
    pub fn refusal(self, apply: bool) -> Option<&'static str> {
        match self {
            Writes::Report(reason) if apply => Some(reason),
            _ => None,
        }
    }
}

/// The grade a word means: the push's spelling map, then CardTrader's word
/// table, so 'Mint' and 'Near Mint' (or 'Damaged' and 'Poor') are one condition.
fn condition_code(word: &str) -> &'static str {
    sync_core::ct_condition_to_pokoin(&condition_key(word))
}

/// Compare each listing's product condition on CardTrader with the condition
/// Pokoin would send it. Identical copies share one product, so one listing per
/// product is compared and one write follows.
pub fn plan_entries(
    rows: &[Value],
    export: &ProductsExport,
    origins: &HashMap<String, String>,
) -> Plan {
    let mut plan = Plan {
        unreadable_rows: export.unparsed_rows,
        ..Plan::default()
    };
    if plan.unreadable_rows > 0 {
        return plan;
    }
    let carried: HashMap<String, String> = export
        .products
        .iter()
        .map(|product| (product.id.clone(), product.ct_condition.clone()))
        .collect();
    let mut once = HashSet::new();
    for row in rows {
        if push::listing_game(row) != "pokemon" {
            continue;
        }
        let product = sync_core::parse_ct_product_id(&text(row.get("source_listing_id")));
        if product.is_empty() {
            continue;
        }
        if !once.insert(product.clone()) {
            plan.skipped.push("same_product");
            continue;
        }
        let Some(ct_condition) = carried.get(&product) else {
            plan.not_in_export += 1;
            continue;
        };
        if ct_condition.is_empty() {
            plan.skipped.push("no_condition");
            continue;
        }
        let pokoin_condition = push::pokemon_properties(row)
            .get("condition")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        plan.compared += 1;
        // Meanings are compared, not spellings: an equal code is `same`, and one
        // whose words differ only in spelling is `sameMeaning` as well.
        if condition_code(&pokoin_condition) == condition_code(ct_condition) {
            plan.same += 1;
            if pokoin_condition != *ct_condition {
                plan.same_meaning += 1;
            }
            continue;
        }
        let origin = origins
            .get(&product)
            .cloned()
            .unwrap_or_else(|| ORIGIN_NONE.to_string());
        let sibling = row
            .get("has_active_sibling")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        plan.mismatches.push(Mismatch {
            action: if sibling {
                Action::Siblings
            } else if origin == ORIGIN_PUSH {
                Action::Repair
            } else {
                Action::OwnProduct
            },
            listing_id: text(row.get("id")),
            product_id: product,
            card_name: text(row.get("card_name")),
            set_name: text(row.get("set_name")),
            collector_number: text(row.get("collector_number")),
            language: text(row.get("language")),
            pokoin_condition,
            ct_condition: ct_condition.clone(),
            origin,
        });
    }
    plan
}

/// Which mismatches a write pass sends: Pokoin's own products only, and none at
/// all once the link refuses writes (`send`).
pub fn repairs(plan: &Plan, send: bool) -> Vec<&Mismatch> {
    if !send {
        return Vec::new();
    }
    plan.mismatches
        .iter()
        .filter(|entry| entry.action == Action::Repair)
        .collect()
}

fn bump(summary: &mut Value, key: &str) {
    summary[key] = json!(summary[key].as_i64().unwrap_or(0) + 1);
}

/// Count `n` inside a summary map (`mismatchesByOrigin`, `skipped`).
fn add_in(summary: &mut Value, map: &str, key: &str, n: i64) {
    let entry = &mut summary[map][key];
    *entry = json!(entry.as_i64().unwrap_or(0) + n);
}

fn bump_in(summary: &mut Value, map: &str, key: &str) {
    add_in(summary, map, key, 1);
}

fn push_error(summary: &mut Value, entry: &Mismatch, reason: &str) {
    if let Some(errors) = summary["errors"].as_array_mut() {
        if errors.len() < SAMPLE_LIMIT {
            errors.push(json!({"listingId": entry.listing_id, "productId": entry.product_id, "reason": clipped(reason, 500)}));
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

/// The link origins of one seller's products, by CardTrader product id.
async fn link_origins(
    state: &pokoin_external::DomainState,
    seller: &str,
) -> Result<HashMap<String, String>> {
    let rows = state
        .db
        .query("pokemon", LINK_ORIGINS_SQL, &[json!(seller)])
        .await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let product = text(row.get("product_id"));
            (!product.is_empty()).then(|| (product, text(row.get("origin"))))
        })
        .collect())
}

/// The lock the CardTrader reconcile takes around a seller's product writes: one
/// writer of those products at a time.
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
        let owner = format!("condition-audit-{}", std::process::id());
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

/// Send each correction, at most 5 a second, and stop at the first 429. Every
/// write is asked of the database again first, and renews the lock it runs under.
async fn send_repairs(
    state: &pokoin_external::DomainState,
    seller: &str,
    token: &str,
    sending: &[&Mismatch],
    rows: &HashMap<String, &Value>,
    summary: &mut Value,
    lock: &mut Lock,
) -> Result<()> {
    for entry in sending {
        lock.renew().await?;
        let Some(row) = rows.get(&entry.listing_id).copied() else {
            continue;
        };
        let alone = state
            .db
            .query(
                "pokemon",
                ALONE_SQL,
                &[json!(entry.listing_id), json!(seller)],
            )
            .await?;
        if !alone
            .first()
            .and_then(|live| live["alone"].as_bool())
            .unwrap_or(false)
        {
            bump_in(summary, "skipped", "changed");
            continue;
        }
        let started = Instant::now();
        // The condition of this listing and nothing else: the seller's language
        // and printing flags on CardTrader are not this job's to name.
        let body = push::condition_body(row);
        let outcome = EditOutcome::of(
            state
                .cardtrader
                .update_product(token, &entry.product_id, body)
                .await,
        );
        match outcome {
            EditOutcome::Applied => bump(summary, "repaired"),
            EditOutcome::Gone => bump(summary, "gone"),
            EditOutcome::Refused(error) if error.code.as_deref() == Some("cardtrader_http_429") => {
                summary["stoppedBy"] = json!("rate_limited");
                break;
            }
            EditOutcome::Refused(error) => {
                bump(summary, "failed");
                push_error(summary, entry, &error.message);
            }
            EditOutcome::InDoubt(error) => {
                bump(summary, "inDoubt");
                push_error(summary, entry, &error.message);
            }
        }
        let spent = started.elapsed();
        if spent < CT_MIN_INTERVAL {
            tokio::time::sleep(CT_MIN_INTERVAL - spent).await;
        }
    }
    Ok(())
}

pub(super) async fn run(options: &Options) -> Result<()> {
    let seller = options
        .seller
        .clone()
        .context("--seller=<uid> is required")?;
    let state = pokoin_external::DomainState::from_env(2).await?;
    let doc = integration::read_integration_doc(state.firestore.as_ref(), &seller).await?;
    // An audit runs for any connected seller: only a CardTrader that is not
    // there to read stops it, a link Pokoin never writes through is reported.
    let writes = writes_allowed(link::edit_skip_reason(&doc));
    match writes {
        Writes::Send | Writes::Report(_) => {}
        Writes::Stop("one_day_ready") => {
            bail!("1-Day Ready accounts are stocked by CardTrader; nothing to do.")
        }
        Writes::Stop(reason) => {
            bail!("Pokoin cannot read this seller's CardTrader ({reason}); nothing to do.")
        }
    }
    let token = integration::token_from_doc(&doc)?;
    let export = state.cardtrader.fetch_products_export(&token).await?;
    let origins = link_origins(&state, &seller).await?;
    let rows = state
        .db
        .query("pokemon", LISTINGS_SQL, &[json!(seller)])
        .await?;
    let plan = plan_entries(&rows, &export, &origins);
    if plan.unreadable_rows > 0 {
        bail!(
            "the CardTrader export had {} rows it could not read; nothing compared or written",
            plan.unreadable_rows
        );
    }

    let mut summary = json!({
        "seller": seller, "apply": options.apply, "linked": rows.len(),
        "writes": matches!(writes, Writes::Send),
        "exported": export.products.len(), "notInExport": plan.not_in_export,
        "compared": plan.compared, "same": plan.same, "sameMeaning": plan.same_meaning,
        "mismatches": plan.mismatches.len(),
        "mismatchesByOrigin": {}, "mismatchesByPair": {},
        "wouldRepair": 0, "ownProduct": 0, "siblings": 0,
        "repaired": 0, "gone": 0, "inDoubt": 0, "failed": 0,
        "skipped": {}, "stoppedBy": "done", "errors": [], "sample": [],
    });
    if let Writes::Report(reason) = writes {
        summary["writeRefusal"] = json!(reason);
    }
    for reason in &plan.skipped {
        bump_in(&mut summary, "skipped", reason);
    }
    for entry in &plan.mismatches {
        bump_in(&mut summary, "mismatchesByOrigin", &entry.origin);
        bump_in(
            &mut summary,
            "mismatchesByPair",
            &format!("{} -> {}", entry.ct_condition, entry.pokoin_condition),
        );
        match entry.action {
            Action::Repair => bump(&mut summary, "wouldRepair"),
            Action::OwnProduct => bump(&mut summary, "ownProduct"),
            Action::Siblings => bump(&mut summary, "siblings"),
        }
    }
    summary["sample"] = json!(plan
        .mismatches
        .iter()
        .take(SAMPLE_LIMIT)
        .map(|e| json!({
            "cardName": e.card_name, "set": e.set_name, "number": e.collector_number,
            "language": e.language, "pokoinCondition": e.pokoin_condition,
            "ctCondition": e.ct_condition, "origin": e.origin, "productId": e.product_id,
        }))
        .collect::<Vec<_>>());

    if let Some(path) = &options.csv {
        let mut out = String::from(
            "card_name,set_name,collector_number,language,pokoin_condition,ct_condition,origin,product_id\n",
        );
        for entry in &plan.mismatches {
            out.push_str(
                &[
                    csv_cell(&entry.card_name),
                    csv_cell(&entry.set_name),
                    csv_cell(&entry.collector_number),
                    csv_cell(&entry.language),
                    csv_cell(&entry.pokoin_condition),
                    csv_cell(&entry.ct_condition),
                    csv_cell(&entry.origin),
                    csv_cell(&entry.product_id),
                ]
                .join(","),
            );
            out.push('\n');
        }
        std::fs::write(path, out).with_context(|| format!("writing {path}"))?;
        summary["csv"] = json!(path);
    }

    if options.apply {
        // A link Pokoin never writes through counts every correction it would
        // have sent under its reason and sends nothing: no lock, no write.
        let refusal = writes.refusal(true);
        let sending = repairs(&plan, refusal.is_none());
        if let Some(reason) = refusal {
            let blocked = repairs(&plan, true).len();
            add_in(&mut summary, "skipped", reason, blocked as i64);
            summary["stoppedBy"] = json!(reason);
        } else if !sending.is_empty() {
            // One writer at a time of this seller's CardTrader products: the
            // lock is the reconcile's, and a pass that cannot take it is busy.
            match Lock::acquire(&seller).await? {
                None => summary["stoppedBy"] = json!("busy"),
                Some(mut lock) => {
                    let rows_by_id: HashMap<String, &Value> =
                        rows.iter().map(|row| (text(row.get("id")), row)).collect();
                    let pass = send_repairs(
                        &state,
                        &seller,
                        &token,
                        &sending,
                        &rows_by_id,
                        &mut summary,
                        &mut lock,
                    )
                    .await;
                    lock.release().await;
                    if let Err(error) = pass {
                        summary["stoppedBy"] = json!("error");
                        summary["error"] = json!(clipped(&error.to_string(), 300));
                        println!("cardtrader condition audit {summary}");
                        return Err(error);
                    }
                }
            }
        }
    }
    println!("cardtrader condition audit {summary}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{plan_entries, repairs, writes_allowed, Action, ProductsExport, Writes};
    use serde_json::{json, Value};
    use std::collections::HashMap;

    const PRODUCT: &str = "900001";
    const FIRST_ID: &str = "11111111-1111-1111-1111-111111111111";

    fn listing(condition: &str) -> Value {
        json!({
            "id": FIRST_ID,
            "card_name": "Pikachu", "set_name": "Base Set", "collector_number": "58/102",
            "condition": condition, "language": "EN", "source_listing_id": "ct:900001",
            "quantity_available": 1, "game": "pokemon", "graded": false, "signed": false,
            "altered": false, "reverse": false, "first_edition": false,
            "foil_state": "standard", "has_active_sibling": false,
        })
    }

    /// An export of one product carrying `condition` on CardTrader.
    fn export(condition: &str) -> ProductsExport {
        ProductsExport::from_rows(&[json!({
            "id": 900001, "blueprint_id": 110481, "game_id": 5, "quantity": 1,
            "name_en": "Pikachu", "price_cents": 250,
            "properties": { "condition": condition, "pokemon_language": "en" },
        })])
    }

    fn origins(origin: &str) -> HashMap<String, String> {
        [(PRODUCT.to_string(), origin.to_string())]
            .into_iter()
            .collect()
    }

    #[test]
    fn a_link_that_lets_pokoin_write_sends() {
        let writes = writes_allowed(None);
        assert_eq!(writes, Writes::Send);
        assert_eq!(writes.refusal(true), None);
    }

    #[test]
    fn a_link_that_forbids_writing_reports_and_still_compares() {
        let writes = writes_allowed(Some("ct_to_pokoin"));
        assert_eq!(writes, Writes::Report("ct_to_pokoin"));
        assert_eq!(writes.refusal(false), None);
    }

    #[test]
    fn a_link_that_forbids_writing_blocks_apply_with_its_reason() {
        let writes = writes_allowed(Some("ct_to_pokoin"));
        assert_eq!(writes.refusal(true), Some("ct_to_pokoin"));
    }

    #[test]
    fn an_account_that_cannot_be_read_stops_the_job() {
        assert_eq!(
            writes_allowed(Some("not_connected")),
            Writes::Stop("not_connected")
        );
        assert_eq!(
            writes_allowed(Some("one_day_ready")),
            Writes::Stop("one_day_ready")
        );
    }

    #[test]
    fn the_same_condition_is_counted_as_same() {
        let plan = plan_entries(
            &[listing("MP")],
            &export("Moderately Played"),
            &origins("push"),
        );
        assert_eq!((plan.compared, plan.same, plan.mismatches.len()), (1, 1, 0));
        assert_eq!(plan.same_meaning, 0);
    }

    /// Each pair of one condition under two spellings: `same`, counted in
    /// `sameMeaning`, and never a mismatch a write would send.
    #[test]
    fn two_spellings_of_one_condition_compare_as_same_and_send_nothing() {
        // The stored code and the CardTrader word that mean the same condition.
        for (ct_word, stored) in [
            ("Mint", "NM"),
            ("near mint", "NM"),
            ("Lightly Played", "SP"),
            ("Played", "PL"),
            ("Damaged", "PO"),
        ] {
            let plan = plan_entries(&[listing(stored)], &export(ct_word), &origins("push"));
            assert_eq!(
                (plan.compared, plan.same, plan.same_meaning),
                (1, 1, 1),
                "{ct_word} vs {stored}"
            );
            assert!(plan.mismatches.is_empty(), "{ct_word} vs {stored}");
            assert!(repairs(&plan, true).is_empty(), "{ct_word} vs {stored}");
        }
    }

    #[test]
    fn a_pushed_product_is_repaired_to_the_listing() {
        let plan = plan_entries(&[listing("MP")], &export("Near Mint"), &origins("push"));
        assert_eq!(plan.mismatches.len(), 1);
        assert_eq!(plan.mismatches[0].action, Action::Repair);
        assert_eq!(plan.mismatches[0].pokoin_condition, "Moderately Played");
        assert_eq!(plan.mismatches[0].ct_condition, "Near Mint");
        assert_eq!(plan.mismatches[0].product_id, PRODUCT);
        assert_eq!(repairs(&plan, true).len(), 1);
    }

    #[test]
    fn the_seller_own_product_is_reported_and_left_alone() {
        let plan = plan_entries(&[listing("MP")], &export("Near Mint"), &origins("import"));
        assert_eq!(plan.mismatches.len(), 1);
        assert_eq!(plan.mismatches[0].action, Action::OwnProduct);
        assert_eq!(plan.mismatches[0].origin, "import");
        assert!(repairs(&plan, true).is_empty());
    }

    #[test]
    fn a_product_absent_from_the_export_is_not_compared() {
        let plan = plan_entries(
            &[listing("MP")],
            &ProductsExport::default(),
            &origins("push"),
        );
        assert_eq!((plan.compared, plan.not_in_export, plan.same), (0, 1, 0));
    }

    #[test]
    fn an_export_with_unreadable_rows_compares_nothing() {
        let export = ProductsExport::from_rows(&[json!({"id": "not-a-product"})]);
        assert_eq!(export.unparsed_rows, 1);
        let plan = plan_entries(&[listing("MP")], &export, &origins("push"));
        assert_eq!(plan.unreadable_rows, 1);
        assert_eq!((plan.compared, plan.same, plan.mismatches.len()), (0, 0, 0));
    }

    #[test]
    fn a_listing_of_another_game_is_left_out() {
        let mut row = listing("MP");
        row["game"] = json!("magic");
        let plan = plan_entries(&[row], &export("Near Mint"), &origins("push"));
        assert_eq!((plan.compared, plan.mismatches.len()), (0, 0));
    }

    #[test]
    fn every_spelling_of_poor_compares_as_poor() {
        for condition in ["PO", "Poor", "DMG"] {
            let plan = plan_entries(
                &[listing(condition)],
                &export("Near Mint"),
                &origins("push"),
            );
            assert_eq!(plan.mismatches.len(), 1, "{condition}");
            assert_eq!(plan.mismatches[0].pokoin_condition, "Poor", "{condition}");
        }
    }

    #[test]
    fn a_product_with_a_live_sibling_is_never_written() {
        let mut row = listing("MP");
        row["has_active_sibling"] = json!(true);
        let plan = plan_entries(&[row], &export("Near Mint"), &origins("push"));
        assert_eq!(plan.mismatches.len(), 1);
        assert_eq!(plan.mismatches[0].action, Action::Siblings);
        // Not among what `--apply` sends, even though it is a `push` product.
        assert!(repairs(&plan, true).is_empty());
    }

    /// A refused link takes the whole write pass away, not one entry of it.
    #[test]
    fn a_link_that_refuses_writes_sends_nothing() {
        let plan = plan_entries(&[listing("MP")], &export("Near Mint"), &origins("push"));
        assert_eq!(repairs(&plan, true).len(), 1);
        assert!(repairs(&plan, false).is_empty());
    }

    #[test]
    fn an_export_without_a_condition_compares_nothing() {
        let export =
            ProductsExport::from_rows(&[json!({"id": 900001, "game_id": 5, "quantity": 1})]);
        let plan = plan_entries(&[listing("MP")], &export, &origins("push"));
        assert_eq!((plan.compared, plan.mismatches.len()), (0, 0));
        assert_eq!(plan.skipped, ["no_condition"]);
    }

    #[test]
    fn identical_copies_of_one_product_are_compared_once() {
        let mut copy = listing("MP");
        copy["id"] = json!("22222222-2222-2222-2222-222222222222");
        let plan = plan_entries(
            &[listing("MP"), copy],
            &export("Near Mint"),
            &origins("push"),
        );
        assert_eq!(plan.mismatches.len(), 1);
        assert_eq!(plan.skipped, ["same_product"]);
        // Two listings of one product, one entry and one write for it.
        let sending = repairs(&plan, true);
        assert_eq!(sending.len(), 1);
        assert_eq!(sending[0].listing_id, FIRST_ID);
    }
}
